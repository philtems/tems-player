//! CELT identification header, as used at the beginning of an Ogg stream.
//!
//! The layout is the 56-byte structure produced by `celt_header_to_packet()`
//! in the reference implementation:
//!
//! ```text
//! offset  size  field
//!      0     8  codec id ("CELT    ")
//!      8    20  codec version string, NUL padded
//!     28     4  version id (little endian, 0x80001000)
//!     32     4  header size (56)
//!     36     4  sample rate
//!     40     4  number of channels
//!     44     4  frame size (samples per channel)
//!     48     4  overlap
//!     52     4  bytes per packet, or -1 when unknown
//!     56     4  number of extra headers
//! ```

use crate::error::{Error, Result};

/// Size of the CELT identification header packet, in bytes.
///
/// Note that the `header_size` field stored inside the header remains 56 for
/// compatibility with the reference implementation; the actual structure is
/// 60 bytes because of the trailing `extra_headers` field.
pub const CELT_HEADER_SIZE: usize = 60;

/// Value stored in the `header_size` field by the reference implementation.
pub const CELT_HEADER_SIZE_FIELD: i32 = 56;

/// Codec identifier at the start of a CELT header packet.
pub const CELT_CODEC_ID: [u8; 8] = *b"CELT    ";

/// Bitstream version written by the reference CELT 0.11.4 encoder.
pub const CELT_VERSION_ID: u32 = 0x8000_1000;

/// Version string stored in the header.
pub const CELT_CODEC_VERSION: &str = "experimental        ";

/// Parsed CELT identification header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CeltHeader {
    /// Human-readable codec version (at most 20 bytes).
    pub codec_version: String,
    /// Bitstream version identifier.
    pub version_id: u32,
    /// Size of this header in bytes (normally 56).
    pub header_size: i32,
    /// Sampling rate of the original audio.
    pub sample_rate: u32,
    /// Number of audio channels.
    pub channels: u16,
    /// Samples per channel in one frame.
    pub frame_size: usize,
    /// Number of overlapping samples per channel.
    pub overlap: usize,
    /// Number of bytes per compressed packet, or `None` when unknown (VBR).
    pub bytes_per_packet: Option<i32>,
    /// Number of additional header packets following this one.
    pub extra_headers: u32,
}

impl CeltHeader {
    /// Builds a header for a standard CELT stream.
    pub fn new(sample_rate: u32, channels: u16, frame_size: usize, overlap: usize) -> Self {
        Self {
            codec_version: CELT_CODEC_VERSION.to_string(),
            version_id: CELT_VERSION_ID,
            header_size: CELT_HEADER_SIZE_FIELD,
            sample_rate,
            channels,
            frame_size,
            overlap,
            bytes_per_packet: None,
            extra_headers: 0,
        }
    }

    /// Returns `true` when `packet` starts with the CELT codec identifier.
    pub fn is_celt_packet(packet: &[u8]) -> bool {
        packet.len() >= CELT_CODEC_ID.len() && packet[..8] == CELT_CODEC_ID
    }

    /// Serializes the header to its 56-byte packet representation.
    pub fn to_bytes(&self) -> [u8; CELT_HEADER_SIZE] {
        let mut out = [0u8; CELT_HEADER_SIZE];
        out[..8].copy_from_slice(&CELT_CODEC_ID);
        let version = self.codec_version.as_bytes();
        let n = version.len().min(20);
        out[8..8 + n].copy_from_slice(&version[..n]);
        let mut put = |offset: usize, value: u32| {
            out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(28, self.version_id);
        put(32, self.header_size as u32);
        put(36, self.sample_rate);
        put(40, self.channels as u32);
        put(44, self.frame_size as u32);
        put(48, self.overlap as u32);
        put(52, self.bytes_per_packet.unwrap_or(-1) as u32);
        put(56, self.extra_headers);
        out
    }

    /// Parses a 56-byte header packet.
    pub fn from_bytes(packet: &[u8]) -> Result<Self> {
        if packet.len() < CELT_HEADER_SIZE {
            return Err(Error::Ogg("CELT header is shorter than 56 bytes"));
        }
        if packet[..8] != CELT_CODEC_ID {
            return Err(Error::NotCelt);
        }
        let version_raw = &packet[8..28];
        let version_len = version_raw
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(version_raw.len());
        let codec_version = String::from_utf8_lossy(&version_raw[..version_len]).into_owned();
        let get = |offset: usize| {
            u32::from_le_bytes([
                packet[offset],
                packet[offset + 1],
                packet[offset + 2],
                packet[offset + 3],
            ])
        };
        let bytes_per_packet = get(52) as i32;
        let header = Self {
            codec_version,
            version_id: get(28),
            header_size: get(32) as i32,
            sample_rate: get(36),
            channels: get(40) as u16,
            frame_size: get(44) as usize,
            overlap: get(48) as usize,
            bytes_per_packet: if bytes_per_packet < 0 {
                None
            } else {
                Some(bytes_per_packet)
            },
            extra_headers: get(56),
        };
        if header.sample_rate == 0 || header.frame_size == 0 {
            return Err(Error::Ogg("CELT header contains invalid stream parameters"));
        }
        if header.channels == 0 || header.channels > 2 {
            return Err(Error::UnsupportedChannels(header.channels));
        }
        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let header = CeltHeader::new(48_000, 2, 480, 120);
        let bytes = header.to_bytes();
        assert_eq!(&bytes[..8], b"CELT    ");
        assert_eq!(bytes.len(), 60);
        let parsed = CeltHeader::from_bytes(&bytes).unwrap();
        assert_eq!(parsed, header);
        assert_eq!(parsed.bytes_per_packet, None);
        assert_eq!(parsed.extra_headers, 0);
    }

    #[test]
    fn rejects_foreign_packet() {
        assert!(matches!(
            CeltHeader::from_bytes(&[0u8; 60]),
            Err(Error::NotCelt)
        ));
    }
}
