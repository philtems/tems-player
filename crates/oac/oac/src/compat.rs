//! Conversion between the OAC packet layout and the Opus-compatible packet
//! layout used by the vendored codec core.
//!
//! For a single frame of one or two channels, the OAC and Opus framings are
//! byte-identical (both have the same config bits, stereo bit and a zero code
//! field). Multi-frame packets differ: OAC uses the extended ToC `F` field
//! instead of Opus's code 1/2/3 frame-count coding. This module translates
//! between the two representations without touching the coded frames.

use crate::packet::{self, Bandwidth, Format, Mode, Packet, PacketConfig};
use crate::{Error, Result};

/// Reconstruct the OAC configuration from an Opus ToC byte.
pub(crate) fn config_from_opus_toc(toc: u8, channels: u16) -> Result<PacketConfig> {
    let mode = if toc & 0x80 != 0 {
        Mode::CeltOnly
    } else if toc & 0x60 == 0x60 {
        Mode::Hybrid
    } else {
        Mode::SilkOnly
    };
    let bandwidth = if toc & 0x80 != 0 {
        match (toc >> 5) & 0x03 {
            0 => Bandwidth::Narrowband,
            1 => Bandwidth::Wideband,
            2 => Bandwidth::Superwideband,
            _ => Bandwidth::Fullband,
        }
    } else if mode == Mode::Hybrid {
        if toc & 0x10 != 0 {
            Bandwidth::Fullband
        } else {
            Bandwidth::Superwideband
        }
    } else {
        match (toc >> 5) & 0x03 {
            0 => Bandwidth::Narrowband,
            1 => Bandwidth::Mediumband,
            2 => Bandwidth::Wideband,
            _ => Bandwidth::Superwideband,
        }
    };
    let samples = rusty_opus::repacketizer::samples_per_frame(toc, 48_000);
    if samples <= 0 || samples % 120 != 0 {
        return Err(Error::InvalidPacket("invalid Opus frame duration"));
    }
    let duration_units = (samples / 120) as u8;
    if packet::duration_index(duration_units).is_none() {
        return Err(Error::InvalidPacket("unsupported Opus frame duration"));
    }
    Ok(PacketConfig {
        mode,
        bandwidth,
        duration_units,
        channels,
        format: Format::Standard,
    })
}

/// Whether an Opus packet's frames are explicitly sized.
pub(crate) fn opus_packet_is_vbr(toc: u8, packet: &[u8]) -> bool {
    match toc & 0x03 {
        0 | 1 => false,
        2 => true,
        _ => packet.get(1).is_some_and(|b| b & 0x80 != 0),
    }
}

/// Rebuild an equivalent Opus packet from a parsed OAC packet.
pub(crate) fn oac_to_opus_packet(parsed: &Packet<'_>) -> Result<Vec<u8>> {
    if parsed.toc.format != Format::Standard {
        return Err(Error::Unsupported(
            "ambisonics packets need a native multichannel backend",
        ));
    }
    if !matches!(parsed.toc.channels, 1 | 2) {
        return Err(Error::Unsupported(
            "multichannel packets need a native multichannel backend",
        ));
    }
    let count = parsed.frames.len();
    if count == 0 || count > packet::MAX_FRAMES_PER_PACKET {
        return Err(Error::InvalidPacket("invalid frame count"));
    }
    for frame in &parsed.frames {
        if frame.len() > 1275 {
            return Err(Error::Unsupported(
                "frame larger than the Opus 1275-byte limit",
            ));
        }
    }

    let base = parsed.toc.config_bits();
    let stereo = if parsed.toc.channels == 2 { 0x04 } else { 0 };
    let vbr = parsed.toc.vbr;
    let mut out = Vec::with_capacity(2 + parsed.frames.iter().map(|f| f.len() + 2).sum::<usize>());

    if count == 1 {
        out.push(base | stereo);
        out.extend_from_slice(parsed.frames[0]);
    } else if count == 2 && !vbr {
        out.push(base | stereo | 0x01);
        out.extend_from_slice(parsed.frames[0]);
        out.extend_from_slice(parsed.frames[1]);
    } else {
        out.push(base | stereo | 0x03);
        out.push((count as u8) | if vbr { 0x80 } else { 0 });
        if vbr {
            for frame in &parsed.frames[..count - 1] {
                write_opus_size(frame.len(), &mut out);
            }
        }
        for frame in &parsed.frames {
            out.extend_from_slice(frame);
        }
    }
    Ok(out)
}

/// RFC 6716 §3.1 frame-length coding used by Opus code 2/3.
fn write_opus_size(size: usize, out: &mut Vec<u8>) {
    debug_assert!(size <= 1275);
    if size < 252 {
        out.push(size as u8);
    } else {
        let b0 = 252 + (size & 0x03);
        out.push(b0 as u8);
        out.push(((size - b0) >> 2) as u8);
    }
}
