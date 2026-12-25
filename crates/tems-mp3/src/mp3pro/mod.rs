//! mp3PRO extension layer: ancillary block, SBR header and frame location.
//!
//! The crate uses `oxideav-mp3` for the MPEG Layer III core and implements
//! the mp3PRO 4+8(+8)+4-bit ancillary extension around it. The extension
//! format follows the THOMSON mp3PRO player specification captured in
//! `docs/spec_mp3pro.md` (CRC-8/CRC-7 poly `0x45`, SBR header syntax,
//! `type_hi` marker bits).

pub mod extension;
pub mod header;

pub use extension::{Mp3ProExtension, crc_coverage_bits, sbr_crc7};
pub use header::SbrHeader;

use crate::mp3core::demuxer::side_info_len;
use crate::mp3core::frame::{Layer, parse_header};
use crate::mp3core::side_info::parse_side_info;

/// Extension located inside one complete MPEG audio frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedExtension {
    /// Byte offset of the extension block inside the frame slice passed in.
    pub offset_in_frame: usize,
    /// Parsed extension.
    pub extension: Mp3ProExtension,
    /// True when the block was found at the exact ancillary position computed
    /// from the side-information bit lengths.
    pub at_ancillary_position: bool,
}

/// Minimal SBR data template used by the crate's mp3PRO encoder payload.
///
/// It encodes a mode-2 data preamble (sync 1, mode bit 0), a FIXFIX grid with
/// one envelope and high frequency resolution, delta flags off, one inversion
/// mode, the reserved two-bit `D+180` field (value 2) and a small zero envelope
/// payload. The decoder layer in this crate reads the SBR header; third-party
/// full SBR decoders can parse the grid preamble and reject/ignore the trimmed
/// envelope body as appropriate.
#[must_use]
pub fn minimal_sbr_data_bits() -> Vec<bool> {
    let mut w = crate::bitstream::BitWriter::new();
    // Data preamble (sub_4139F0): persistent sync = 1, mode bit = 0.
    w.write_bits(1, 1);
    w.write_bits(0, 1);
    // FIXFIX grid: class 00, num_env=1 (n=0 -> 00), freq_res=1.
    w.write_bits(0, 2);
    w.write_bits(0, 2);
    w.write_bits(1, 1);
    // bs_df_env[0] = 0, bs_df_noise[0] = 0.
    w.write_bits(0, 1);
    w.write_bits(0, 1);
    // One inversion mode (mode 2 has D+44 = 1), value 2.
    w.write_bits(2, 2);
    // D+180 reserved 2-bit field (encoder default 2).
    w.write_bits(2, 2);
    w.into_bits()
}

/// Parse the side information of an already parsed MP3 frame and return
/// `(main_data_start, used_main_data_bits, main_data_begin, is_mono)`.
fn frame_main_data_layout(frame: &[u8]) -> Option<(usize, usize, u16, bool)> {
    let header = parse_header(frame).ok()?;
    if header.layer != Layer::LayerIII {
        return None;
    }
    let crc_bytes = usize::from(header.crc_protected) * 2;
    let si_start = 4 + crc_bytes;
    let si_len = side_info_len(header.version, header.channel_count());
    if frame.len() < si_start + si_len {
        return None;
    }
    let si = parse_side_info(&header, &frame[si_start..]).ok()?;
    let mut used_bits = 0usize;
    for gr in 0..usize::from(si.granule_count) {
        for ch in 0..usize::from(si.channels) {
            used_bits = used_bits.saturating_add(usize::from(si.granules[gr][ch].part2_3_length));
        }
    }
    Some((
        si_start + si_len,
        used_bits,
        si.main_data_begin,
        header.channel_count() == 1,
    ))
}

/// Locate and parse an mp3PRO extension in a complete MPEG audio frame.
///
/// The fast path uses the exact ancillary position after the Layer III main
/// data bits (`side_info_end + ceil(part2_3_bits / 8)`) when
/// `main_data_begin == 0`. If that position does not contain a valid block, a
/// bounded byte-aligned scan of the frame payload is performed (requiring a
/// valid CRC or header and zero trailing padding).
#[must_use]
pub fn find_extension_in_frame(frame: &[u8]) -> Option<LocatedExtension> {
    let header = parse_header(frame).ok()?;
    if header.layer != Layer::LayerIII {
        return None;
    }
    let expected_mono = header.channel_count() == 1;
    if let Some((main_start, used_bits, main_data_begin, _)) = frame_main_data_layout(frame) {
        if main_data_begin == 0 {
            let off = main_start + used_bits.div_ceil(8);
            if off + 3 <= frame.len() {
                if let Ok(ext) = Mp3ProExtension::parse(&frame[off..], Some(expected_mono)) {
                    if off + ext.consumed_bytes <= frame.len()
                        && (!ext.crc_enabled || ext.crc_valid == Some(true))
                        && (!ext.header_present || ext.sbr_header.is_some())
                    {
                        return Some(LocatedExtension {
                            offset_in_frame: off,
                            extension: ext,
                            at_ancillary_position: true,
                        });
                    }
                }
            }
        }
    }

    // Fallback: scan byte offsets inside the payload. Only accept strong
    // candidates (CRC verified, or header present with zero trailing bytes).
    let crc_bytes = usize::from(header.crc_protected) * 2;
    let si_start = 4 + crc_bytes;
    let si_len = side_info_len(header.version, header.channel_count());
    let main_start = si_start + si_len;
    if main_start + 3 > frame.len() {
        return None;
    }
    for off in main_start..=frame.len() - 3 {
        let Ok(ext) = Mp3ProExtension::parse(&frame[off..], Some(expected_mono)) else {
            continue;
        };
        let end = off + ext.consumed_bytes;
        if end > frame.len() {
            continue;
        }
        if ext.crc_enabled && ext.crc_valid != Some(true) {
            continue;
        }
        if !ext.header_present && !ext.crc_enabled {
            continue;
        }
        if ext.header_present && ext.sbr_header.is_none() {
            continue;
        }
        if end < frame.len() && !frame[end..].iter().all(|&b| b == 0) {
            continue;
        }
        return Some(LocatedExtension {
            offset_in_frame: off,
            extension: ext,
            at_ancillary_position: false,
        });
    }
    None
}
