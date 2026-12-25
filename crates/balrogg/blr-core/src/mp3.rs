// SPDX-License-Identifier: GPL-3.0-only

//! The `.blr` container for MP3 archives (balrogg 1.7).
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! offset  size  field
//! 0       7     "BALROGG"
//! 7       1     format version (0)
//! 8       1     kind flag: 0x01 = MP3
//! 9       1     engine: 0 = stored, 3 = `z`
//! 10      1     codec configuration (40..46 for MP3)
//! 11      8     original file size
//! 19      4     CRC-32C of the original file
//! 23      ...   engine payload
//! ```
//!
//! Unlike Ogg archives, MP3 archives are not chunked: the payload is a single
//! stored or `z`-coded stream that ends at EOF. This mirrors `put_head`,
//! `pack_z` and `unpack_z` from `src/mp3/mp3.c`.

use crate::archive::{FLAG_MP3, MAGIC, VERSION};
use crate::{Error, Result};

/// Fixed MP3 archive header size.
pub const HEADER_LEN: usize = 23;

/// Engine: the original bytes follow the header unchanged.
pub const ENGINE_STORE: u8 = 0;
/// Engine: the balrogg `z` MP3 codec.
pub const ENGINE_Z: u8 = 3;
/// Engine: the forward/inverse transform walker.
pub const ENGINE_WALK: u8 = 4;
/// Engine: the symbolic walker.
pub const ENGINE_SYM: u8 = 5;

/// Decoded MP3 archive header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Compression engine (`ENGINE_*`).
    pub engine: u8,
    /// Codec configuration byte; `40..=46` select an MP3 model.
    pub cfg: u8,
    /// Size of the original file in bytes.
    pub original_size: u64,
    /// CRC-32C of the original file.
    pub crc32c: u32,
}

impl Header {
    /// Parse an MP3 archive header.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_LEN {
            return Err(Error::Malformed("truncated MP3 archive header"));
        }
        if data[..MAGIC.len()] != MAGIC {
            return Err(Error::NotAnArchive);
        }
        if data[7] != VERSION {
            return Err(Error::Malformed("unsupported archive version"));
        }
        if data[8] & FLAG_MP3 == 0 {
            return Err(Error::NotAnArchive);
        }
        Ok(Self {
            engine: data[9],
            cfg: data[10],
            original_size: u64::from_le_bytes(
                data[11..19]
                    .try_into()
                    .expect("fixed-size MP3 header field"),
            ),
            crc32c: u32::from_le_bytes(
                data[19..23]
                    .try_into()
                    .expect("fixed-size MP3 header field"),
            ),
        })
    }

    /// Serialise this header into its fixed-size byte form.
    pub fn to_bytes(self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[..MAGIC.len()].copy_from_slice(&MAGIC);
        h[7] = VERSION;
        h[8] = FLAG_MP3;
        h[9] = self.engine;
        h[10] = self.cfg;
        h[11..19].copy_from_slice(&self.original_size.to_le_bytes());
        h[19..23].copy_from_slice(&self.crc32c.to_le_bytes());
        h
    }

    /// Build a complete archive: header followed by `payload`.
    pub fn frame(self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(&self.to_bytes());
        out.extend_from_slice(payload);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let h = Header {
            engine: ENGINE_Z,
            cfg: 40,
            original_size: 8255,
            crc32c: 0xDEAD_BEEF,
        };
        let bytes = h.to_bytes();
        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(&bytes[..7], b"BALROGG");
        assert_eq!(bytes[7], 0);
        assert_eq!(bytes[8], FLAG_MP3);
        assert_eq!(bytes[9], ENGINE_Z);
        assert_eq!(bytes[10], 40);
        assert_eq!(Header::parse(&bytes).unwrap(), h);
    }

    #[test]
    fn rejects_foreign_headers() {
        assert_eq!(
            Header::parse(&[0; 8]),
            Err(Error::Malformed("truncated MP3 archive header"))
        );
        let mut bytes = [0u8; HEADER_LEN];
        bytes[..7].copy_from_slice(b"BALROGG");
        assert_eq!(Header::parse(&bytes), Err(Error::NotAnArchive));
        bytes[8] = FLAG_MP3;
        bytes[7] = 1;
        assert_eq!(
            Header::parse(&bytes),
            Err(Error::Malformed("unsupported archive version"))
        );
    }
}
