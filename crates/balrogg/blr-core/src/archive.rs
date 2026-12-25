// SPDX-License-Identifier: GPL-3.0-only

//! The `.blr` container for Ogg archives (balrogg 1.7).
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! offset  size  field
//! 0       7     "BALROGG"
//! 7       1     format version (0)
//! 8       1     flags: 0x02 = Ogg gaps, 0x04 = Opus
//! 9       1     codec configuration id
//! 10      8     original file size
//! 18      4     CRC-32C of the original file
//! 22      ...   chunk records
//! ```
//!
//! Each chunk record is `u32 stream_id` (1-based), `u32 chunk_len`, then
//! `chunk_len` bytes. The list ends with a `u32` zero. A stream is split into
//! chunks of [`CHUNK_SIZE`] bytes; only the last chunk of a stream may be
//! shorter. Chunks of different streams may be interleaved.
//!
//! This reproduces `arc_read`, `arc_emit` and `arc_size` from
//! `src/fmt/arc.c`. MP3 archives use a different header and are only
//! *recognised* here, not parsed.

use crate::error::{Error, Result};

/// Archive magic.
pub const MAGIC: [u8; 7] = *b"BALROGG";
/// Archive format version implemented by this crate.
pub const VERSION: u8 = 0;
/// Flag: MP3 archive.
pub const FLAG_MP3: u8 = 0x01;
/// Flag: the Ogg stream chain had gaps.
pub const FLAG_GAPS: u8 = 0x02;
/// Flag: the archive holds an Ogg Opus stream.
pub const FLAG_OPUS: u8 = 0x04;
/// Fixed header size: magic + version + flags + cfg + size + CRC.
pub const HEADER_LEN: usize = 22;
/// Maximum bytes per chunk (`BLR_IO_CHUNK`).
pub const CHUNK_SIZE: usize = 1 << 20;
/// Sanity bound on the number of streams in one archive.
pub const MAX_STREAMS: usize = 1 << 20;

/// Codec kind of a `.blr` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Ogg Vorbis.
    Vorbis,
    /// Ogg Opus.
    Opus,
    /// MP3 (different container layout).
    Mp3,
    /// ProTracker MOD.
    Mod,
    /// Impulse Tracker.
    It,
    /// Scream Tracker 3.
    S3m,
    /// Fast Tracker 2.
    Xm,
}

/// Identify a `.blr` file from its first bytes, without parsing the body.
pub fn sniff(header: &[u8]) -> Option<Kind> {
    if header.len() < 10 || header[..7] != MAGIC || header[7] != VERSION {
        return None;
    }
    let kind = header[8];
    if kind & !(FLAG_GAPS | FLAG_OPUS) == 0 {
        return Some(if kind & FLAG_OPUS != 0 {
            Kind::Opus
        } else {
            Kind::Vorbis
        });
    }
    match kind {
        0x01 => Some(Kind::Mp3),
        0x08 => Some(Kind::Mod),
        0x10 => Some(Kind::It),
        0x20 => Some(Kind::S3m),
        0x40 => Some(Kind::Xm),
        _ => None,
    }
}

/// Decoded fixed header of an Ogg `.blr` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Flags (`FLAG_GAPS`, `FLAG_OPUS`).
    pub flags: u8,
    /// Codec configuration id.
    pub cfg: u8,
    /// Size of the original file, in bytes.
    pub original_size: u64,
    /// CRC-32C of the original file.
    pub crc32c: u32,
}

impl Header {
    /// Whether the archive marks an Opus stream.
    pub fn is_opus(&self) -> bool {
        self.flags & FLAG_OPUS != 0
    }

    /// Whether the source Ogg chain had gaps.
    pub fn has_gaps(&self) -> bool {
        self.flags & FLAG_GAPS != 0
    }

    fn write(&self, out: &mut [u8]) {
        debug_assert_eq!(out.len(), HEADER_LEN);
        out[..7].copy_from_slice(&MAGIC);
        out[7] = VERSION;
        out[8] = self.flags;
        out[9] = self.cfg;
        out[10..18].copy_from_slice(&self.original_size.to_le_bytes());
        out[18..22].copy_from_slice(&self.crc32c.to_le_bytes());
    }
}

/// Read access to a byte range, implemented by slices and archive streams.
pub trait ReadAt {
    /// Total number of bytes.
    fn len(&self) -> u64;

    /// Whether the range is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fill `buf` with bytes starting at `off`.
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()>;
}

impl ReadAt for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        read_slice(self, off, buf)
    }
}

impl ReadAt for &[u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        read_slice(self, off, buf)
    }
}

impl ReadAt for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        read_slice(self.as_slice(), off, buf)
    }
}

fn read_slice(data: &[u8], off: u64, buf: &mut [u8]) -> Result<()> {
    let len = data.len() as u64;
    let end = off
        .checked_add(buf.len() as u64)
        .ok_or(Error::Malformed("read range overflow"))?;
    if end > len {
        return Err(Error::Malformed("read past end of buffer"));
    }
    let start = off as usize;
    buf.copy_from_slice(&data[start..start + buf.len()]);
    Ok(())
}

/// One archive stream, stored as a list of chunk slices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkedStream<'a> {
    chunks: Vec<&'a [u8]>,
    len: u64,
}

impl<'a> ChunkedStream<'a> {
    /// The underlying chunks, in order.
    pub fn chunks(&self) -> &[&'a [u8]] {
        &self.chunks
    }

    /// Copy the whole stream out.
    pub fn to_vec(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.len as usize];
        self.read_at(0, &mut out)
            .expect("bounds checked against stream length");
        out
    }
}

impl ReadAt for ChunkedStream<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        let end = off
            .checked_add(buf.len() as u64)
            .ok_or(Error::Malformed("read range overflow"))?;
        if end > self.len {
            return Err(Error::Malformed("read past end of stream"));
        }
        let mut done = 0usize;
        while done < buf.len() {
            let at = off + done as u64;
            let idx = (at / CHUNK_SIZE as u64) as usize;
            let within = (at % CHUNK_SIZE as u64) as usize;
            let chunk = self.chunks[idx];
            let n = (buf.len() - done).min(chunk.len() - within);
            buf[done..done + n].copy_from_slice(&chunk[within..within + n]);
            done += n;
        }
        Ok(())
    }
}

/// A parsed Ogg `.blr` archive borrowing its input.
#[derive(Debug)]
pub struct Archive<'a> {
    /// Fixed header fields.
    pub header: Header,
    /// Streams, in id order (`streams[0]` is stream 1).
    pub streams: Vec<ChunkedStream<'a>>,
}

impl<'a> Archive<'a> {
    /// Parse an Ogg archive.
    ///
    /// Rejects MP3/MOD archives (different layout) with
    /// [`Error::Unsupported`], and malformed or truncated input with
    /// [`Error::Malformed`].
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() < 10 || data[..7] != MAGIC {
            return Err(Error::NotAnArchive);
        }
        if data[7] != VERSION {
            return Err(Error::Unsupported("archive version"));
        }
        let flags = data[8];
        if flags & !(FLAG_GAPS | FLAG_OPUS) != 0 {
            return Err(Error::Unsupported("not an Ogg archive"));
        }
        if data.len() < HEADER_LEN {
            return Err(Error::Malformed("truncated header"));
        }
        let original_size = u64::from_le_bytes(data[10..18].try_into().unwrap());
        let crc32c = u32::from_le_bytes(data[18..22].try_into().unwrap());
        let header = Header {
            flags,
            cfg: data[9],
            original_size,
            crc32c,
        };

        let mut streams: Vec<ChunkedStream<'a>> = Vec::new();
        let mut pos = HEADER_LEN;
        loop {
            if data.len() - pos < 4 {
                return Err(Error::Malformed("truncated chunk list"));
            }
            let id = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            pos += 4;
            if id == 0 {
                if pos != data.len() {
                    return Err(Error::Malformed("trailing archive bytes"));
                }
                break;
            }
            if id as usize > MAX_STREAMS {
                return Err(Error::Limit("too many archive streams"));
            }
            // A chunk record needs at least 8 bytes of header and one byte
            // of payload, so an id beyond len/9 cannot be backed by the file.
            if id as usize > data.len() / 9 {
                return Err(Error::Malformed("invalid chunk stream"));
            }
            if data.len() - pos < 4 {
                return Err(Error::Malformed("truncated chunk header"));
            }
            let len = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            if len == 0 || len > CHUNK_SIZE {
                return Err(Error::Malformed("invalid chunk length"));
            }
            if len > data.len() - pos {
                return Err(Error::Malformed("truncated chunk"));
            }
            let id = id as usize;
            while streams.len() < id {
                streams.push(ChunkedStream {
                    chunks: Vec::new(),
                    len: 0,
                });
            }
            let stream = &mut streams[id - 1];
            if stream.len % CHUNK_SIZE as u64 != 0 {
                return Err(Error::Malformed("chunk follows a partial chunk"));
            }
            stream.chunks.push(&data[pos..pos + len]);
            stream.len += len as u64;
            pos += len;
        }

        if streams.is_empty() {
            return Err(Error::Malformed("archive has no streams"));
        }
        if streams.iter().any(|s| s.len == 0) {
            return Err(Error::Malformed("missing archive stream"));
        }
        Ok(Archive { header, streams })
    }

    /// Get a stream by 0-based index.
    pub fn stream(&self, index: usize) -> Option<&ChunkedStream<'a>> {
        self.streams.get(index)
    }
}

/// Serialise an Ogg archive, mirroring `arc_emit`.
///
/// Streams must be non-empty and are numbered from 1 in the given order.
/// The caller supplies the original file's size and CRC-32C.
pub fn encode(header: Header, streams: &[&[u8]]) -> Result<Vec<u8>> {
    let order: Vec<usize> = (0..streams.len()).collect();
    encode_ordered(header, streams, &order)
}

/// Serialise an Ogg archive with an explicit chunk-record order.
///
/// Stream ids are still their position plus one, but chunks are emitted in
/// `order`. The streaming C writer flushes some streams before others, so the
/// record order is observable in byte comparisons.
pub fn encode_ordered(header: Header, streams: &[&[u8]], order: &[usize]) -> Result<Vec<u8>> {
    if header.flags & !(FLAG_GAPS | FLAG_OPUS) != 0 {
        return Err(Error::Unsupported("not an Ogg archive"));
    }
    if streams.is_empty() {
        return Err(Error::Malformed("archive has no streams"));
    }
    if order.len() != streams.len() {
        return Err(Error::Malformed("archive stream order"));
    }

    let mut total = HEADER_LEN as u64 + 4;
    for stream in streams {
        if stream.is_empty() {
            return Err(Error::Malformed("empty archive stream"));
        }
        let len = stream.len();
        let chunks = len.div_ceil(CHUNK_SIZE as u64);
        total = total
            .checked_add(len)
            .and_then(|n| n.checked_add(8 * chunks))
            .ok_or(Error::Limit("archive is too large"))?;
    }
    let total = usize::try_from(total).map_err(|_| Error::Limit("archive is too large"))?;

    let mut out = vec![0u8; total];
    header.write(&mut out[..HEADER_LEN]);
    let mut at = HEADER_LEN;
    let mut seen = vec![false; streams.len()];
    for &index in order {
        if index >= streams.len() || seen[index] {
            return Err(Error::Malformed("archive stream order"));
        }
        seen[index] = true;
        let stream = streams[index];
        let id = (index + 1) as u32;
        for chunk in stream.chunks(CHUNK_SIZE) {
            out[at..at + 4].copy_from_slice(&id.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&(chunk.len() as u32).to_le_bytes());
            at += 8;
            out[at..at + chunk.len()].copy_from_slice(chunk);
            at += chunk.len();
        }
    }
    out[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    at += 4;
    debug_assert_eq!(at, total);
    Ok(out)
}

/// Serialise an Ogg archive from explicit chunk records.
///
/// The streaming C writer emits chunk records as each 1 MiB buffer fills, so
/// record order is not simply stream order.  `records` are written verbatim,
/// with `header` in front and the zero terminator behind.
pub fn encode_records(header: Header, records: &[(u32, &[u8])]) -> Result<Vec<u8>> {
    if header.flags & !(FLAG_GAPS | FLAG_OPUS) != 0 {
        return Err(Error::Unsupported("not an Ogg archive"));
    }
    if records.is_empty() {
        return Err(Error::Malformed("archive has no streams"));
    }
    let mut total = HEADER_LEN as u64 + 4;
    let mut seen = std::collections::BTreeSet::new();
    for &(id, data) in records {
        if id == 0 {
            return Err(Error::Malformed("invalid archive stream id"));
        }
        if data.is_empty() || data.len() > CHUNK_SIZE {
            return Err(Error::Malformed("invalid archive chunk length"));
        }
        seen.insert(id);
        total = total
            .checked_add(8)
            .and_then(|n| n.checked_add(data.len() as u64))
            .ok_or(Error::Limit("archive is too large"))?;
    }
    let total = usize::try_from(total).map_err(|_| Error::Limit("archive is too large"))?;
    let mut out = vec![0u8; total];
    header.write(&mut out[..HEADER_LEN]);
    let mut at = HEADER_LEN;
    for &(id, data) in records {
        out[at..at + 4].copy_from_slice(&id.to_le_bytes());
        out[at + 4..at + 8].copy_from_slice(&(data.len() as u32).to_le_bytes());
        at += 8;
        out[at..at + data.len()].copy_from_slice(data);
        at += data.len();
    }
    out[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    at += 4;
    debug_assert_eq!(at, total);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            flags: 0,
            cfg: 7,
            original_size: 123_456,
            crc32c: 0xDEAD_BEEF,
        }
    }

    #[test]
    fn roundtrip_back_to_back() {
        let a = vec![0xAAu8; 4096];
        let b: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let archive = encode(header(), &[&a, &b]).unwrap();
        let parsed = Archive::parse(&archive).unwrap();
        assert_eq!(parsed.header, header());
        assert_eq!(parsed.streams.len(), 2);
        assert_eq!(parsed.streams[0].to_vec(), a);
        assert_eq!(parsed.streams[1].to_vec(), b);
    }

    #[test]
    fn roundtrip_multi_chunk() {
        let big: Vec<u8> = (0..(CHUNK_SIZE * 2 + 123))
            .map(|i| (i * 31) as u8)
            .collect();
        let small = b"tail".to_vec();
        let archive = encode(header(), &[&big, &small]).unwrap();
        let parsed = Archive::parse(&archive).unwrap();
        assert_eq!(parsed.streams[0].chunks().len(), 3);
        assert_eq!(parsed.streams[0].to_vec(), big);
        assert_eq!(parsed.streams[1].to_vec(), small);

        let mut buf = [0u8; 17];
        parsed.streams[0]
            .read_at(CHUNK_SIZE as u64 - 3, &mut buf)
            .unwrap();
        assert_eq!(buf, big[CHUNK_SIZE - 3..CHUNK_SIZE + 14]);
    }

    #[test]
    fn accepts_interleaved_chunks() {
        let s1 = vec![1u8; 5];
        let s2 = vec![2u8; 7];
        let mut archive = Vec::new();
        archive.extend_from_slice(&MAGIC);
        archive.push(VERSION);
        archive.push(0);
        archive.push(0);
        archive.extend_from_slice(&0u64.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        // Stream 2 first, then stream 1.
        for (id, data) in [(2u32, &s2), (1u32, &s1)] {
            archive.extend_from_slice(&id.to_le_bytes());
            archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
            archive.extend_from_slice(data);
        }
        archive.extend_from_slice(&0u32.to_le_bytes());
        let parsed = Archive::parse(&archive).unwrap();
        assert_eq!(parsed.streams[0].to_vec(), s1);
        assert_eq!(parsed.streams[1].to_vec(), s2);
    }

    #[test]
    fn rejects_bad_input() {
        let good = encode(header(), &[b"x"]).unwrap();
        assert_eq!(Archive::parse(&good[..5]).unwrap_err(), Error::NotAnArchive);

        let mut bad = good.clone();
        bad[7] = 1;
        assert!(matches!(Archive::parse(&bad), Err(Error::Unsupported(_))));

        let mut bad = good.clone();
        bad[8] = 0x18;
        assert!(matches!(Archive::parse(&bad), Err(Error::Unsupported(_))));

        let mut bad = good.clone();
        bad.pop();
        assert!(matches!(Archive::parse(&bad), Err(Error::Malformed(_))));

        let mut bad = good;
        bad.push(0);
        assert!(matches!(Archive::parse(&bad), Err(Error::Malformed(_))));
    }

    #[test]
    fn rejects_partial_then_more() {
        let mut archive = Vec::new();
        archive.extend_from_slice(&MAGIC);
        archive.extend_from_slice(&[VERSION, 0, 0]);
        archive.extend_from_slice(&0u64.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..2 {
            archive.extend_from_slice(&1u32.to_le_bytes());
            archive.extend_from_slice(&4u32.to_le_bytes());
            archive.extend_from_slice(b"abcd");
        }
        archive.extend_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            Archive::parse(&archive),
            Err(Error::Malformed("chunk follows a partial chunk"))
        ));
    }
}
