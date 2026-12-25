//! Ogg container support.
//!
//! The module implements just enough of the Ogg specification to mux and
//! demux CELT streams, without depending on `libogg` or any other C library.
//!
//! * [`OggMuxer`] turns CELT packets into an Ogg physical stream.
//! * [`OggReader`] parses pages and reassembles packets.
//!
//! Pages follow the standard Ogg rules: at most 255 segments of 255 bytes per
//! page, a CRC-32 (polynomial `0x04c11db7`) over the whole page, and granule
//! positions on completed packets.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};

use crate::error::{Error, Result};

/// Ogg capture pattern.
pub const OGG_CAPTURE: [u8; 4] = *b"OggS";

/// Maximum payload of one Ogg page (255 segments of 255 bytes).
pub const OGG_MAX_PAGE_BODY: usize = 255 * 255;

const OGG_CONTINUED: u8 = 0x01;
const OGG_BOS: u8 = 0x02;
const OGG_EOS: u8 = 0x04;

/// CRC-32 lookup table for the Ogg polynomial `0x04c11db7`.
///
/// The table is generated at compile time, which removes the eight-iteration
/// inner loop from the page parser.
const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static OGG_CRC_TABLE: [u32; 256] = make_crc_table();

/// Updates an Ogg CRC-32 with `data`.
///
/// Ogg uses the non-reflected CRC-32 with polynomial `0x04c11db7`, initial
/// value 0 and no final XOR.
pub fn ogg_crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc = (crc << 8) ^ OGG_CRC_TABLE[((crc >> 24) as u8 ^ byte) as usize];
    }
    crc
}

/// Computes the Ogg CRC-32 of `data`.
pub fn ogg_crc32(data: &[u8]) -> u32 {
    ogg_crc32_update(0, data)
}

/// A complete Ogg page, retained for advanced users and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPage {
    /// Page flags (`0x01` continued, `0x02` BOS, `0x04` EOS).
    pub header_type: u8,
    /// Granule position, or `None` for pages without a completed packet.
    pub granule: Option<u64>,
    /// Stream serial number.
    pub serial: u32,
    /// Page sequence number.
    pub sequence: u32,
    /// Lacing values.
    pub segments: Vec<u8>,
    /// Page body.
    pub body: Vec<u8>,
}

impl OggPage {
    /// `true` when this page starts with a continuation of a previous packet.
    pub fn is_continued(&self) -> bool {
        self.header_type & OGG_CONTINUED != 0
    }

    /// `true` for a beginning-of-stream page.
    pub fn is_bos(&self) -> bool {
        self.header_type & OGG_BOS != 0
    }

    /// `true` for an end-of-stream page.
    pub fn is_eos(&self) -> bool {
        self.header_type & OGG_EOS != 0
    }

    /// Serializes the page, including its CRC.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(27 + self.segments.len() + self.body.len());
        out.extend_from_slice(&OGG_CAPTURE);
        out.push(0); // stream structure version
        out.push(self.header_type);
        out.extend_from_slice(
            &self
                .granule
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        out.extend_from_slice(&self.serial.to_le_bytes());
        out.extend_from_slice(&self.sequence.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
        out.push(self.segments.len() as u8);
        out.extend_from_slice(&self.segments);
        out.extend_from_slice(&self.body);
        let crc = ogg_crc32(&out);
        out[22..26].copy_from_slice(&crc.to_le_bytes());
        out
    }
}

/// Streaming Ogg muxer.
///
/// Packets are buffered until a page is full; call [`flush`](Self::flush) to
/// force the current page out and [`finish`](Self::finish) to write the final
/// end-of-stream page.
pub struct OggMuxer<W: Write> {
    writer: W,
    serial: u32,
    sequence: u32,
    segments: Vec<u8>,
    body: Vec<u8>,
    page_granule: u64,
    page_has_packet: bool,
    last_granule: u64,
    continued: bool,
    bos_written: bool,
    finished: bool,
    bytes_written: u64,
}

impl<W: Write> OggMuxer<W> {
    /// Creates a muxer for the given serial number.
    pub fn new(writer: W, serial: u32) -> Self {
        Self {
            writer,
            serial,
            sequence: 0,
            segments: Vec::with_capacity(255),
            body: Vec::with_capacity(OGG_MAX_PAGE_BODY),
            page_granule: 0,
            page_has_packet: false,
            last_granule: 0,
            continued: false,
            bos_written: false,
            finished: false,
            bytes_written: 0,
        }
    }

    /// Creates a muxer with a deterministic serial derived from `seed`.
    pub fn with_seed(writer: W, seed: u64) -> Self {
        let mut serial = seed as u32;
        // Avoid zero and the reserved values used by some players.
        serial = serial.wrapping_mul(0x9e37_79b9).max(1);
        Self::new(writer, serial)
    }

    /// Returns the stream serial number.
    pub fn serial(&self) -> u32 {
        self.serial
    }

    /// Number of bytes written to the underlying writer.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Adds a packet to the stream.
    ///
    /// `granule` is the end granule position of the packet.  Header packets
    /// use 0; audio packets use the number of samples decoded so far.
    pub fn write_packet(&mut self, packet: &[u8], granule: u64) -> Result<()> {
        if self.finished {
            return Err(Error::Ogg("cannot write a packet after finish()"));
        }
        // Number of lacing values for this packet.  A packet whose length is
        // a multiple of 255 is terminated by a zero lacing value, hence the
        // `+ 1`.
        let full_segments = packet.len() / 255;
        let remainder = (packet.len() % 255) as u8;
        let lacing_count = full_segments + 1;
        let mut lacing_index = 0usize;
        let mut offset = 0usize;

        while lacing_index < lacing_count {
            if self.segments.len() == 255 {
                self.emit_page(false)?;
            }
            let room = 255 - self.segments.len();
            let take = room.min(lacing_count - lacing_index);
            for k in 0..take {
                let index = lacing_index + k;
                let value = if index < full_segments {
                    255u8
                } else {
                    remainder
                };
                self.segments.push(value);
                let len = value as usize;
                if len > 0 {
                    let end = offset + len;
                    if end > packet.len() {
                        return Err(Error::Internal("Ogg lacing exceeds packet length"));
                    }
                    self.body.extend_from_slice(&packet[offset..end]);
                    offset = end;
                }
            }
            lacing_index += take;
            if lacing_index == lacing_count {
                self.page_granule = granule;
                self.page_has_packet = true;
                self.last_granule = granule;
            } else {
                self.emit_page(false)?;
            }
        }
        Ok(())
    }

    /// Flushes the pending page without ending the stream.
    pub fn flush(&mut self) -> Result<()> {
        if !self.segments.is_empty() || !self.body.is_empty() {
            self.emit_page(false)?;
        }
        Ok(())
    }

    /// Flushes pending data and writes the end-of-stream page.
    pub fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.emit_page(true)?;
        self.finished = true;
        Ok(())
    }

    /// Returns the underlying writer, after flushing the stream.
    pub fn into_inner(mut self) -> Result<W> {
        self.finish()?;
        Ok(self.writer)
    }

    fn emit_page(&mut self, eos: bool) -> Result<()> {
        let has_data = !self.segments.is_empty() || !self.body.is_empty();
        if !has_data && !eos {
            return Ok(());
        }
        if !has_data && eos && !self.bos_written {
            // Completely empty stream: emit a single BOS+EOS page.
        }
        let mut header_type = 0u8;
        if !self.bos_written {
            header_type |= OGG_BOS;
        }
        if self.continued {
            header_type |= OGG_CONTINUED;
        }
        if eos {
            header_type |= OGG_EOS;
        }
        let granule = if self.page_has_packet {
            Some(self.page_granule)
        } else if eos {
            Some(self.last_granule)
        } else {
            None
        };
        let page = OggPage {
            header_type,
            granule,
            serial: self.serial,
            sequence: self.sequence,
            segments: std::mem::take(&mut self.segments),
            body: std::mem::take(&mut self.body),
        };
        let bytes = page.to_bytes();
        self.writer.write_all(&bytes)?;
        self.bytes_written += bytes.len() as u64;
        self.sequence = self.sequence.wrapping_add(1);
        self.bos_written = true;
        self.continued = page.segments.last() == Some(&255);
        self.page_has_packet = false;
        Ok(())
    }
}

/// A packet read from an Ogg stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPacket {
    /// Stream serial number.
    pub serial: u32,
    /// Page sequence number on which the packet ended.
    pub sequence: u32,
    /// Packet payload.
    pub data: Vec<u8>,
    /// Granule position if this packet was the last one completed on its page.
    pub granule: Option<u64>,
    /// `true` if this is the last packet before end-of-stream.
    pub eos: bool,
    /// `true` if this packet starts a logical stream.
    pub bos: bool,
}

/// Streaming Ogg demuxer.
pub struct OggReader<R: Read> {
    reader: R,
    buffers: HashMap<u32, Vec<u8>>,
    queue: VecDeque<OggPacket>,
    last_granule: Option<u64>,
    pages_read: u64,
    finished: bool,
}

impl<R: Read> OggReader<R> {
    /// Creates a demuxer around a reader.
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buffers: HashMap::new(),
            queue: VecDeque::new(),
            last_granule: None,
            pages_read: 0,
            finished: false,
        }
    }

    /// Granule position of the last page read, when available.
    pub fn last_granule(&self) -> Option<u64> {
        self.last_granule
    }

    /// Number of Ogg pages parsed so far.
    pub fn pages_read(&self) -> u64 {
        self.pages_read
    }

    /// Reads the next packet from the stream.
    pub fn next_packet(&mut self) -> Result<Option<OggPacket>> {
        loop {
            if let Some(packet) = self.queue.pop_front() {
                return Ok(Some(packet));
            }
            if self.finished {
                return Ok(None);
            }
            self.read_page()?;
        }
    }

    /// Returns the underlying reader once the stream is exhausted.
    pub fn into_inner(self) -> R {
        self.reader
    }

    fn read_page(&mut self) -> Result<()> {
        let mut header = [0u8; 27];
        match read_exact_or_eof(&mut self.reader, &mut header)? {
            false => {
                self.finished = true;
                return Ok(());
            }
            true => {}
        }
        if header[..4] != OGG_CAPTURE {
            return Err(Error::Ogg("bad capture pattern"));
        }
        if header[4] != 0 {
            return Err(Error::Ogg("unsupported Ogg stream version"));
        }
        let header_type = header[5];
        let granule_raw = u64::from_le_bytes([
            header[6], header[7], header[8], header[9], header[10], header[11], header[12],
            header[13],
        ]);
        let serial = u32::from_le_bytes([header[14], header[15], header[16], header[17]]);
        let sequence = u32::from_le_bytes([header[18], header[19], header[20], header[21]]);
        let crc_expected = u32::from_le_bytes([header[22], header[23], header[24], header[25]]);
        let segment_count = header[26] as usize;
        let mut segments = vec![0u8; segment_count];
        self.reader.read_exact(&mut segments)?;
        let body_len: usize = segments.iter().map(|&s| s as usize).sum();
        let mut body = vec![0u8; body_len];
        self.reader.read_exact(&mut body)?;

        // Verify the CRC by rebuilding the header with the CRC field zeroed.
        let mut check = Vec::with_capacity(27 + segment_count + body_len);
        check.extend_from_slice(&header);
        check[22..26].copy_from_slice(&[0, 0, 0, 0]);
        check.extend_from_slice(&segments);
        check.extend_from_slice(&body);
        if ogg_crc32(&check) != crc_expected {
            return Err(Error::Ogg("page CRC mismatch"));
        }

        self.pages_read += 1;
        let granule = if granule_raw == u64::MAX {
            None
        } else {
            self.last_granule = Some(granule_raw);
            Some(granule_raw)
        };

        let is_continued = header_type & OGG_CONTINUED != 0;
        let is_bos = header_type & OGG_BOS != 0;
        let is_eos = header_type & OGG_EOS != 0;
        let buffer = self.buffers.entry(serial).or_default();
        if is_continued && buffer.is_empty() {
            return Err(Error::Ogg("continued page without a previous packet"));
        }
        if !is_continued && !buffer.is_empty() {
            return Err(Error::Ogg("packet continued without the continued flag"));
        }

        let mut completed: Vec<Vec<u8>> = Vec::new();
        let mut offset = 0usize;
        for &lacing in &segments {
            let len = lacing as usize;
            buffer.extend_from_slice(&body[offset..offset + len]);
            offset += len;
            if lacing < 255 {
                completed.push(std::mem::take(buffer));
            }
        }
        let completed_count = completed.len();
        for (index, data) in completed.into_iter().enumerate() {
            let last = index + 1 == completed_count;
            self.queue.push_back(OggPacket {
                serial,
                sequence,
                data,
                granule: if last { granule } else { None },
                eos: is_eos && last,
                bos: is_bos && index == 0,
            });
        }
        if completed_count == 0 && is_eos {
            // Empty EOS page; nothing to deliver, but mark the stream done.
            self.finished = true;
        }
        Ok(())
    }
}

/// Reads exactly `buf.len()` bytes, returning `false` on a clean EOF before
/// any byte is read.
fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(Error::Ogg("truncated Ogg page header"));
            }
            Ok(n) => filled += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Error::Io(error.kind())),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_known_value() {
        // "OggS" page CRC is verified indirectly by the roundtrip below; this
        // constant also protects against accidental changes to the algorithm.
        assert_eq!(ogg_crc32(b"123456789"), 0x89a1_897f);
    }

    #[test]
    fn mux_demux_roundtrip() {
        let mut muxer = OggMuxer::new(Vec::<u8>::new(), 0x1234_5678);
        muxer.write_packet(b"hello", 0).unwrap();
        muxer.write_packet(&vec![0x55; 600], 960).unwrap();
        muxer.write_packet(b"world", 1920).unwrap();
        muxer.finish().unwrap();
        let bytes = muxer.into_inner().unwrap();

        let mut reader = OggReader::new(std::io::Cursor::new(bytes));
        let first = reader.next_packet().unwrap().unwrap();
        assert_eq!(first.data, b"hello");
        assert!(first.bos);
        let second = reader.next_packet().unwrap().unwrap();
        assert_eq!(second.data, vec![0x55; 600]);
        let third = reader.next_packet().unwrap().unwrap();
        assert_eq!(third.data, b"world");
        // Only the last packet of a page carries the page granule.
        assert_eq!(third.granule, Some(1920));
        assert!(third.eos);
        assert!(reader.next_packet().unwrap().is_none());
    }
}
