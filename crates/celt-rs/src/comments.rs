//! Minimal Vorbis-comment packet support for the CELT Ogg mapping.
//!
//! CELT uses the same comment packet layout as Vorbis:
//!
//! ```text
//! u32 vendor_length
//! bytes[vendor_length] vendor
//! u32 comment_count
//! repeated comment_count times:
//!     u32 comment_length
//!     bytes[comment_length] "KEY=value"
//! ```

use crate::error::{Error, Result};

/// A Vorbis-style comment packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VorbisComments {
    /// Vendor string (for example `"celt-rs 2026.2.0"`).
    pub vendor: String,
    /// User comments, each in `KEY=value` form.
    pub comments: Vec<String>,
}

impl VorbisComments {
    /// Creates an empty comment packet for the given vendor.
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            comments: Vec::new(),
        }
    }

    /// Appends a `KEY=value` comment.
    pub fn push(&mut self, key: &str, value: &str) {
        self.comments.push(format!("{key}={value}"));
    }

    /// Serializes the packet.
    pub fn to_bytes(&self) -> Vec<u8> {
        let vendor = self.vendor.as_bytes();
        let mut out = Vec::with_capacity(8 + vendor.len() + self.comments.len() * 16);
        out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(vendor);
        out.extend_from_slice(&(self.comments.len() as u32).to_le_bytes());
        for comment in &self.comments {
            let bytes = comment.as_bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    /// Parses a comment packet.
    pub fn from_bytes(packet: &[u8]) -> Result<Self> {
        let mut cursor = 0usize;
        let read_u32 = |cursor: &mut usize| -> Result<u32> {
            if packet.len() < *cursor + 4 {
                return Err(Error::Ogg("truncated Vorbis comment packet"));
            }
            let value = u32::from_le_bytes([
                packet[*cursor],
                packet[*cursor + 1],
                packet[*cursor + 2],
                packet[*cursor + 3],
            ]);
            *cursor += 4;
            Ok(value)
        };
        let vendor_len = read_u32(&mut cursor)? as usize;
        if packet.len() < cursor + vendor_len {
            return Err(Error::Ogg("truncated Vorbis comment vendor string"));
        }
        let vendor = String::from_utf8_lossy(&packet[cursor..cursor + vendor_len]).into_owned();
        cursor += vendor_len;
        let count = read_u32(&mut cursor)? as usize;
        let mut comments = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let len = read_u32(&mut cursor)? as usize;
            if packet.len() < cursor + len {
                return Err(Error::Ogg("truncated Vorbis comment entry"));
            }
            comments.push(String::from_utf8_lossy(&packet[cursor..cursor + len]).into_owned());
            cursor += len;
        }
        Ok(Self { vendor, comments })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_roundtrip() {
        let mut comments = VorbisComments::new("celt-rs test");
        comments.push("TITLE", "hello");
        comments.push("ARTIST", "someone");
        let bytes = comments.to_bytes();
        let parsed = VorbisComments::from_bytes(&bytes).unwrap();
        assert_eq!(parsed, comments);
    }
}
