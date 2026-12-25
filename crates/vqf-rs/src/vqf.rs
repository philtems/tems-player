use std::fmt;
#[cfg(feature = "decode")]
use std::io::{self, Read};

#[cfg(feature = "decode")]
use crate::decoder::{mode_size_for, TwinVqConfig, TwinVqDecoder};
#[cfg(feature = "decode")]
use crate::error::{Error, Result};

/// Metadata stored in the VQF header.
///
/// Keys use the same friendly names as FFmpeg where a mapping exists
/// (`NAME` becomes `title`, `AUTH` becomes `author`, and so on).  Unknown
/// four-character tags are kept verbatim.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VqfMetadata {
    entries: Vec<(String, String)>,
}

impl VqfMetadata {
    fn set(&mut self, key: String, value: String) {
        if let Some(entry) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            entry.1 = value;
        } else {
            self.entries.push((key, value));
        }
    }

    /// Adds or replaces a metadata entry.
    ///
    /// Known friendly keys (`title`, `author`, ...) are written back to their
    /// VQF four-character tag by the encoder.  Unknown keys must be exactly
    /// four ASCII characters long.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.set(key.into(), value.into());
    }

    /// Removes all metadata entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Returns the value associated with `key`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// Iterates over `(key, value)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// All metadata entries.
    pub fn as_slice(&self) -> &[(String, String)] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<'a> IntoIterator for &'a VqfMetadata {
    type Item = (&'a str, &'a str);
    type IntoIter = Box<dyn Iterator<Item = (&'a str, &'a str)> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

/// Information parsed from the VQF header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VqfInfo {
    /// Number of audio channels (1 or 2).
    pub channels: u8,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Total bitrate in bits per second.
    pub bit_rate: u32,
    /// Bitrate per channel in kbit/s (the value used to select a TwinVQ mode).
    pub bit_rate_per_channel: u32,
    /// Raw rate flag from the COMM chunk (44, 22, 11, 16, ...).
    pub rate_flag: u32,
    /// Number of bits in one compressed frame.
    pub frame_bits: u64,
    /// Number of PCM samples per channel in one frame.
    pub frame_size: usize,
    /// The 12-byte COMM chunk, also used as TwinVQ extradata by FFmpeg.
    pub extradata: [u8; 12],
}

#[cfg(feature = "decode")]
impl VqfInfo {
    /// Builds the decoder configuration matching this stream.
    pub fn config(&self) -> TwinVqConfig {
        TwinVqConfig::new(self.sample_rate, self.channels, self.bit_rate)
    }
}

/// A decoded VQF file.
#[cfg(feature = "decode")]
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: usize,
    /// Planar PCM, one vector per channel.
    pub planes: Vec<Vec<f32>>,
}

#[cfg(feature = "decode")]
impl DecodedAudio {
    pub fn sample_count(&self) -> usize {
        self.planes.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.sample_count() == 0
    }

    /// Returns the samples interleaved as `L, R, L, R, ...` (or mono).
    pub fn interleaved(&self) -> Vec<f32> {
        let frames = self.sample_count();
        let mut out = Vec::with_capacity(frames * self.channels);
        for i in 0..frames {
            for plane in &self.planes {
                out.push(plane[i]);
            }
        }
        out
    }
}

impl fmt::Display for VqfInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} Hz, {} channel(s), {} kbit/s ({} kbit/s/ch), {} samples/frame",
            self.sample_rate,
            self.channels,
            self.bit_rate / 1000,
            self.bit_rate_per_channel,
            self.frame_size
        )
    }
}

/// Streaming VQF container reader.
///
/// The reader parses the header immediately, then yields one compressed
/// packet at a time through [`VqfReader::read_packet`].  Packets are returned
/// in exactly the framing expected by [`TwinVqDecoder`].
#[cfg(feature = "decode")]
pub struct VqfReader<R: Read> {
    reader: R,
    info: VqfInfo,
    metadata: VqfMetadata,
    remaining_bits: i32,
    last_frame_bits: u8,
    eof: bool,
}

#[cfg(feature = "decode")]
impl<R: Read> VqfReader<R> {
    /// Parses the VQF header and leaves the reader positioned at the first
    /// audio byte.
    pub fn new(mut reader: R) -> Result<Self> {
        let mut fixed = [0u8; 16];
        read_exact(&mut reader, &mut fixed[..12])?;
        if &fixed[..4] != b"TWIN" {
            return Err(Error::InvalidData("missing TWIN signature".into()));
        }

        read_exact(&mut reader, &mut fixed[12..16])?;
        let header_size_raw = u32::from_be_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]);
        if header_size_raw > i32::MAX as u32 {
            return Err(Error::InvalidData("VQF header is too large".into()));
        }
        let mut header_size = header_size_raw as i64;
        let mut metadata = VqfMetadata::default();
        let mut comm: Option<[u8; 12]> = None;

        loop {
            if header_size < 0 {
                break;
            }

            let mut tag = [0u8; 4];
            read_exact(&mut reader, &mut tag)?;
            if &tag == b"DATA" {
                break;
            }

            let mut len_buf = [0u8; 4];
            read_exact(&mut reader, &mut len_buf)?;
            let len = u32::from_be_bytes(len_buf);
            if header_size < 8 || len > i32::MAX as u32 / 2 {
                return Err(Error::InvalidData("malformed VQF header".into()));
            }
            header_size -= 8;

            match &tag {
                b"COMM" => {
                    if len < 12 {
                        return Err(Error::InvalidData(
                            "COMM chunk is shorter than 12 bytes".into(),
                        ));
                    }
                    let mut chunk = [0u8; 12];
                    read_exact(&mut reader, &mut chunk)?;
                    comm = Some(chunk);
                    skip_bytes(&mut reader, (len - 12) as u64)?;
                }
                b"DSIZ" => {
                    let mut value = [0u8; 4];
                    let n = (len as usize).min(4);
                    read_exact(&mut reader, &mut value[..n])?;
                    if len > 4 {
                        skip_bytes(&mut reader, (len - 4) as u64)?;
                    }
                    if n == 4 {
                        metadata.set("size".into(), u32::from_be_bytes(value).to_string());
                    }
                }
                b"YEAR" | b"ENCD" | b"EXTR" | b"_YMH" | b"_NTT" | b"_ID3" => {
                    skip_bytes(&mut reader, len as u64)?;
                }
                _ => {
                    // FFmpeg clamps the value to the remaining header size.
                    let n = (len as i64).min(header_size).max(0) as usize;
                    let mut value = vec![0u8; n];
                    read_exact(&mut reader, &mut value)?;
                    if len as usize > n {
                        skip_bytes(&mut reader, (len as usize - n) as u64)?;
                    }
                    let key = tag_to_key(&tag);
                    let value = lossy_c_string(&value);
                    metadata.set(key, value);
                }
            }

            header_size -= len as i64;
        }

        let comm = comm.ok_or_else(|| Error::InvalidData("COMM chunk not found".into()))?;
        let channels_raw = u32::from_be_bytes([comm[0], comm[1], comm[2], comm[3]]);
        let channels = channels_raw
            .checked_add(1)
            .ok_or_else(|| Error::InvalidData("invalid channel count".into()))?;
        if channels == 0 || channels > 2 {
            return Err(Error::InvalidData(format!(
                "invalid number of channels: {channels}"
            )));
        }

        // The COMM field is the total bitrate in kbit/s.  TwinVQ modes are
        // selected from the per-channel value, exactly like FFmpeg does.
        let comm_bit_rate = u32::from_be_bytes([comm[4], comm[5], comm[6], comm[7]]);
        let bit_rate_per_channel = comm_bit_rate / channels;
        let rate_flag = u32::from_be_bytes([comm[8], comm[9], comm[10], comm[11]]);
        let sample_rate = match rate_flag {
            44 => 44_100,
            22 => 22_050,
            11 => 11_025,
            8..=44 => rate_flag * 1000,
            _ => {
                return Err(Error::InvalidData(format!(
                    "invalid sample rate flag {rate_flag}"
                )))
            }
        };

        if bit_rate_per_channel == 0 {
            return Err(Error::InvalidData("bitrate per channel is zero".into()));
        }

        // Mode selection is the single source of truth.  Besides the nine
        // standard VQF modes this also accepts the crate's non-standard
        // 44.1 kHz / 64 and 80 kbit/s/channel extensions.
        let isampf = sample_rate / 1000;
        let frame_size = mode_size_for(isampf, bit_rate_per_channel).ok_or_else(|| {
            Error::UnsupportedMode(format!(
                "{isampf} kHz - {bit_rate_per_channel} kbit/s/ch is not supported"
            ))
        })?;

        let bit_rate = comm_bit_rate
            .checked_mul(1000)
            .ok_or_else(|| Error::InvalidData("bitrate is out of range".into()))?;
        let frame_bits = bit_rate as u64 * frame_size as u64 / sample_rate as u64;

        let info = VqfInfo {
            channels: channels as u8,
            sample_rate,
            bit_rate,
            bit_rate_per_channel,
            rate_flag,
            frame_bits,
            frame_size,
            extradata: comm,
        };

        Ok(Self {
            reader,
            info,
            metadata,
            remaining_bits: 0,
            last_frame_bits: 0,
            eof: false,
        })
    }

    pub fn info(&self) -> &VqfInfo {
        &self.info
    }

    pub fn metadata(&self) -> &VqfMetadata {
        &self.metadata
    }

    /// Returns a decoder configured for this stream.
    pub fn decoder(&self) -> Result<TwinVqDecoder> {
        TwinVqDecoder::new(self.info.config())
    }

    /// Reads the next packet into `packet`.
    ///
    /// Returns `Ok(false)` at a clean end of stream.  The packet contains the
    /// same two-byte prefix and payload as FFmpeg's VQF demuxer.
    pub fn read_packet(&mut self, packet: &mut Vec<u8>) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }

        let remaining = self.remaining_bits as i64;
        let size = ((self.info.frame_bits as i64 - remaining + 7) >> 3) as usize;
        if size == 0 {
            self.eof = true;
            return Ok(false);
        }

        let previous_last_frame_bits = self.last_frame_bits;
        let mut data = vec![0u8; size];
        loop {
            match self.reader.read(&mut data[..1]) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
        read_exact(&mut self.reader, &mut data[1..])?;

        packet.clear();
        packet.reserve(size + 2);
        packet.push((8 - remaining) as u8);
        packet.push(previous_last_frame_bits);
        packet.extend_from_slice(&data);

        self.last_frame_bits = data[size - 1];
        self.remaining_bits = (size as i64 * 8 - self.info.frame_bits as i64 + remaining) as i32;

        Ok(true)
    }

    /// Decodes the rest of the stream into planar PCM.
    pub fn decode_all(&mut self) -> Result<DecodedAudio> {
        let mut decoder = self.decoder()?;
        let channels = self.info.channels as usize;
        let mut planes: Vec<Vec<f32>> = (0..channels).map(|_| Vec::new()).collect();
        let mut packet = Vec::new();

        while self.read_packet(&mut packet)? {
            if let Some(frame) = decoder.decode_packet(&packet)? {
                for (ch, plane) in planes.iter_mut().enumerate() {
                    let start = ch * frame.samples;
                    plane.extend_from_slice(&frame.data[start..start + frame.samples]);
                }
            }
        }

        Ok(DecodedAudio {
            sample_rate: self.info.sample_rate,
            channels,
            planes,
        })
    }
}

/// Decodes a complete VQF stream.
#[cfg(feature = "decode")]
pub fn decode_vqf<R: Read>(reader: R) -> Result<DecodedAudio> {
    VqfReader::new(reader)?.decode_all()
}

#[cfg(feature = "decode")]
fn read_exact<R: Read>(reader: &mut R, mut buf: &mut [u8]) -> Result<()> {
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => return Err(Error::Truncated),
            Ok(n) => {
                let rest = buf;
                buf = &mut rest[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(())
}

#[cfg(feature = "decode")]
fn skip_bytes<R: Read>(reader: &mut R, mut count: u64) -> Result<()> {
    let mut scratch = [0u8; 4096];
    while count > 0 {
        let n = count.min(scratch.len() as u64) as usize;
        read_exact(reader, &mut scratch[..n])?;
        count -= n as u64;
    }
    Ok(())
}

#[cfg(feature = "decode")]
fn lossy_c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

#[cfg(feature = "decode")]
fn tag_to_key(tag: &[u8; 4]) -> String {
    let raw: String = tag
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '?'
            }
        })
        .collect();
    let mapped = match &raw[..] {
        "(c) " => "copyright",
        "ARNG" => "arranger",
        "AUTH" => "author",
        "BAND" => "band",
        "CDCT" => "conductor",
        "COMT" => "comment",
        "FILE" => "filename",
        "GENR" => "genre",
        "LABL" => "publisher",
        "MUSC" => "composer",
        "NAME" => "title",
        "NOTE" => "note",
        "PROD" => "producer",
        "PRSN" => "personnel",
        "REMX" => "remixer",
        "SING" => "singer",
        "TRCK" => "track",
        "WORD" => "words",
        _ => return raw,
    };
    mapped.to_string()
}
