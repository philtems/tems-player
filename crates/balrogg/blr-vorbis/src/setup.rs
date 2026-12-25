// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis setup/header structures and the identification header.

use crate::io::{BitIo, BitOut};

/// Identification-header fields (`vb_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Channel count.
    pub channels: u8,
    /// Sample rate.
    pub rate: u32,
    /// Nominal bitrate.
    pub bitrate_nominal: u32,
    /// Short block size.
    pub block0: u32,
    /// Long block size.
    pub block1: u32,
}

/// Parse a raw Vorbis identification packet.
pub fn parse_ident(packet: &[u8]) -> Option<Info> {
    let mut io = BitIo::new(packet);
    if io.get(8)? != 1 {
        return None;
    }
    for c in b"vorbis" {
        if io.get(8)? != u32::from(*c) {
            return None;
        }
    }
    if io.get(32)? != 0 {
        return None;
    }
    let channels = io.get(8)? as u8;
    let rate = io.get(32)?;
    let _bitrate_max = io.get(32)?;
    let bitrate_nominal = io.get(32)?;
    let _bitrate_min = io.get(32)?;
    let bs = io.get(8)?;
    let framing = io.get(8)?;
    if channels < 1 || rate == 0 || framing & 1 == 0 {
        return None;
    }
    let block0 = 1u32 << (bs & 15);
    let block1 = 1u32 << (bs >> 4);
    if block0 < 64 || block1 < block0 || block1 > 8192 {
        return None;
    }
    Some(Info {
        channels,
        rate,
        bitrate_nominal,
        block0,
        block1,
    })
}

/// Serialise a raw Vorbis identification packet.
pub fn encode_ident(info: Info) -> Vec<u8> {
    let mut io = BitOut::new();
    io.put(8, 1);
    for c in b"vorbis" {
        io.put(8, u32::from(*c));
    }
    io.put(32, 0);
    io.put(8, u32::from(info.channels));
    io.put(32, info.rate);
    io.put(32, 0);
    io.put(32, info.bitrate_nominal);
    io.put(32, 0);
    io.put(
        8,
        info.block0.trailing_zeros() | (info.block1.trailing_zeros() << 4),
    );
    io.put(8, 1);
    io.into_bytes()
}
