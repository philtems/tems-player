// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis comment header parsing and serialisation.

/// Parsed Vorbis comment packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// Vendor string.
    pub vendor: Vec<u8>,
    /// User comments (`KEY=value`).
    pub comments: Vec<Vec<u8>>,
}

fn rd32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Parse a raw `\x03vorbis` comment packet.
pub fn parse(packet: &[u8]) -> Option<Comment> {
    if packet.len() < 7 || &packet[..7] != b"\x03vorbis" {
        return None;
    }
    let mut at = 7usize;
    let n = rd32(packet, at)? as usize;
    at += 4;
    let vendor = packet.get(at..at + n)?.to_vec();
    at += n;
    let count = rd32(packet, at)? as usize;
    at += 4;
    if count > (packet.len() - at) / 4 {
        return None;
    }
    let mut comments = Vec::with_capacity(count);
    for _ in 0..count {
        let n = rd32(packet, at)? as usize;
        at += 4;
        comments.push(packet.get(at..at + n)?.to_vec());
        at += n;
    }
    if at >= packet.len() || packet[at] & 1 == 0 {
        return None;
    }
    Some(Comment { vendor, comments })
}

/// Serialise a raw `\x03vorbis` comment packet.
pub fn encode(c: &Comment) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x03vorbis");
    out.extend_from_slice(&(c.vendor.len() as u32).to_le_bytes());
    out.extend_from_slice(&c.vendor);
    out.extend_from_slice(&(c.comments.len() as u32).to_le_bytes());
    for v in &c.comments {
        out.extend_from_slice(&(v.len() as u32).to_le_bytes());
        out.extend_from_slice(v);
    }
    out.push(1);
    out
}
