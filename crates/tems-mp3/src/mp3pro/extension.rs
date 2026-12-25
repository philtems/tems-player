//! mp3PRO ancillary extension block (`type_hi | len | low_nibble | payload`).

use crate::bitstream::{BitBoolReader, BitReader, PackedBits};
use crate::error::{Error, Result};
use crate::mp3pro::header::SbrHeader;

/// Number of 1-bit CRC guard bits and 7-bit CRC used by mp3PRO SBR.
pub const SBR_CRC_POLY: u16 = 0x45;
const SBR_CRC_INIT: u16 = 0xFFFF;

/// CRC-7 over a bit sequence (MSB first, poly 0x45, init 0xFFFF, mask 0x7F).
#[must_use]
pub fn sbr_crc7(bits: &[bool]) -> u8 {
    let mut reg: u16 = SBR_CRC_INIT;
    for &bit in bits {
        let msb = (reg >> 7) & 1;
        reg = (reg << 1) & 0xFF;
        if msb != u16::from(bit) {
            reg ^= SBR_CRC_POLY;
        }
    }
    (reg & 0x7F) as u8
}

/// Coverage lengths used by the decoder for the SBR CRC.
#[must_use]
pub fn crc_coverage_bits(mono: bool) -> (usize, usize) {
    if mono {
        (92, 60)
    } else {
        (140, 108)
    }
}

/// Parsed mp3PRO ancillary extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp3ProExtension {
    /// `ext_type_hi` (4 bits). Bit 1 = SBR header present, bit 0 = mono.
    pub ext_type_hi: u8,
    /// Whether an SBR header is present in this packet.
    pub header_present: bool,
    /// Mono flag carried in `ext_type_hi` bit 0.
    pub mono: bool,
    /// Declared length of the bytes following the 4-bit low nibble.
    pub ext_len: usize,
    /// `ext_flags_lo`: the first 4 bits of the SBR stream. Bit 3 is the CRC flag.
    pub ext_flags_lo: u8,
    /// Whether the SBR CRC is present (`ext_flags_lo & 0x08 != 0`).
    pub crc_enabled: bool,
    /// CRC value read from the stream when `crc_enabled`.
    pub crc_value: Option<u8>,
    /// Result of CRC verification when `crc_enabled`.
    pub crc_valid: Option<bool>,
    /// SBR stream bits after the optional CRC field (CRC flag + CRC removed).
    pub content_bits: Vec<bool>,
    /// SBR stream bits including the CRC flag/CRC and padding (starts at low nibble).
    pub sbr_stream_bits: Vec<bool>,
    /// Parsed SBR header when `header_present`.
    pub sbr_header: Option<SbrHeader>,
    /// Number of bytes consumed in the physical frame from the block start.
    pub consumed_bytes: usize,
}

impl Mp3ProExtension {
    /// Parse an extension block starting at `data[0]` (byte-aligned).
    ///
    /// `expected_mono` optionally enforces the channel mode from the MP3
    /// frame header.
    pub fn parse(data: &[u8], expected_mono: Option<bool>) -> Result<Self> {
        if data.len() < 3 {
            return Err(Error::Mp3Pro("extension block too short".into()));
        }
        let mut r = BitReader::new(data);
        let ext_type_hi = r
            .read_bits(4)
            .ok_or_else(|| Error::Mp3Pro("truncated ext_type_hi".into()))? as u8;
        if (ext_type_hi & 0x0C) != 0x0C {
            return Err(Error::Mp3Pro(format!(
                "invalid ext_type_hi 0x{ext_type_hi:X} (expected bits 3 and 2 set)"
            )));
        }
        let mono = (ext_type_hi & 1) != 0;
        if let Some(expected) = expected_mono {
            if mono != expected {
                return Err(Error::Mp3Pro(format!(
                    "mono flag mismatch: header says {expected}, extension says {mono}"
                )));
            }
        }
        let mut ext_len = r
            .read_bits(8)
            .ok_or_else(|| Error::Mp3Pro("truncated ext_len".into()))? as usize;
        let len_bytes = if ext_len == 255 {
            let extra = r
                .read_bits(8)
                .ok_or_else(|| Error::Mp3Pro("truncated ext_len escape byte".into()))?
                as usize;
            ext_len += extra;
            2usize
        } else {
            1usize
        };
        let low = r
            .read_bits(4)
            .ok_or_else(|| Error::Mp3Pro("truncated low nibble".into()))? as u8;
        if (low & 0x08) == 0 {
            return Err(Error::Mp3Pro(
                "low nibble bit 3 is clear (no CRC/payload marker)".into(),
            ));
        }
        if r.remaining_bits() < ext_len * 8 {
            return Err(Error::Mp3Pro("extension payload truncated".into()));
        }
        let mut payload = Vec::with_capacity(ext_len);
        for _ in 0..ext_len {
            let b = r
                .read_bits(8)
                .ok_or_else(|| Error::Mp3Pro("truncated extension payload".into()))?
                as u8;
            payload.push(b);
        }
        // Physical length: 4 hi bits + 8/16 len bits + 4 low bits + payload.
        let total_bits = 4 + len_bytes * 8 + 4 + ext_len * 8;
        debug_assert_eq!(total_bits % 8, 0);
        let consumed_bytes = total_bits / 8;

        let mut sbr_stream_bits = Vec::with_capacity(4 + ext_len * 8);
        for shift in (0..4).rev() {
            sbr_stream_bits.push(((low >> shift) & 1) != 0);
        }
        for b in &payload {
            for shift in (0..8).rev() {
                sbr_stream_bits.push(((b >> shift) & 1) != 0);
            }
        }
        let crc_enabled = (low & 0x08) != 0;
        let mut position = 1usize;
        let mut crc_value = None;
        let mut crc_valid = None;
        if crc_enabled {
            if sbr_stream_bits.len() < 8 {
                return Err(Error::Mp3Pro("truncated CRC field".into()));
            }
            let mut v = 0u8;
            for &bit in &sbr_stream_bits[1..8] {
                v = (v << 1) | u8::from(bit);
            }
            crc_value = Some(v & 0x7F);
            let (primary, alt) = crc_coverage_bits(mono);
            let rem = &sbr_stream_bits[8..];
            let n1 = primary.min(rem.len());
            let n2 = alt.min(rem.len());
            let ok = sbr_crc7(&rem[..n1]) == (v & 0x7F)
                || (n2 != n1 && sbr_crc7(&rem[..n2]) == (v & 0x7F));
            crc_valid = Some(ok);
            position = 8;
        }
        let content_bits = sbr_stream_bits[position..].to_vec();
        let header_present = (ext_type_hi & 0x02) != 0;
        let sbr_header = if header_present {
            let mut br = BitBoolReader::from_bits(&content_bits);
            let hdr = SbrHeader::read_bits(&mut br, mono);
            if hdr.is_none() {
                return Err(Error::Mp3Pro("truncated SBR header".into()));
            }
            hdr
        } else {
            None
        };
        Ok(Self {
            ext_type_hi,
            header_present,
            mono,
            ext_len,
            ext_flags_lo: low,
            crc_enabled,
            crc_value,
            crc_valid,
            content_bits,
            sbr_stream_bits,
            sbr_header,
            consumed_bytes,
        })
    }

    /// Build a complete byte-aligned mp3PRO extension block.
    ///
    /// `content_bits` contains the SBR header/data bits after the optional
    /// 8-bit CRC field. When `crc_enabled` is true, a valid 1+7-bit CRC
    /// field is prepended.
    pub fn build(
        header_present: bool,
        mono: bool,
        content_bits: &[bool],
        crc_enabled: bool,
    ) -> Result<Vec<u8>> {
        let packed = PackedBits::from_bools(content_bits);
        Self::build_packed(header_present, mono, &packed, crc_enabled)
    }

    /// Build an extension block directly from the packed encoder bit buffer.
    pub(crate) fn build_packed(
        header_present: bool,
        mono: bool,
        content_bits: &PackedBits,
        crc_enabled: bool,
    ) -> Result<Vec<u8>> {
        let mut logical = PackedBits::with_capacity(content_bits.bit_len() + 8);
        if crc_enabled {
            logical.write_bit(true);
            logical.write_bits(0, 7); // placeholder CRC field
        } else {
            logical.write_bit(false);
        }
        logical.append_packed(content_bits);
        // Pad so that after the 4-bit low nibble, the payload is whole bytes.
        while logical.bit_len() < 4 || (logical.bit_len() - 4) % 8 != 0 {
            logical.write_bit(false);
        }
        if crc_enabled {
            let (primary, _alt) = crc_coverage_bits(mono);
            let rem_len = logical.bit_len() - 8;
            let n = primary.min(rem_len);
            let mut reg = SBR_CRC_INIT;
            for i in 0..n {
                let bit = logical.bit(8 + i);
                let msb = (reg >> 7) & 1;
                reg = (reg << 1) & 0xFF;
                if msb != u16::from(bit) {
                    reg ^= SBR_CRC_POLY;
                }
            }
            let crc = (reg & 0x7F) as u8;
            for i in 0..7 {
                logical.set_bit(1 + i, ((crc >> (6 - i)) & 1) != 0);
            }
        }
        let len = (logical.bit_len() - 4) / 8;
        let type_hi = 0x0C | (u16::from(header_present) << 1) | u16::from(mono);
        let mut w = PackedBits::with_capacity(4 + 16 + logical.bit_len());
        w.write_bits(u32::from(type_hi) & 0xF, 4);
        if len < 255 {
            w.write_bits(len as u32, 8);
        } else {
            if len > 255 + 255 {
                return Err(Error::Mp3Pro(format!(
                    "extension length {len} exceeds encodable maximum 510"
                )));
            }
            w.write_bits(0xFF, 8);
            w.write_bits((len - 255) as u32, 8);
        }
        w.append_packed(&logical);
        Ok(w.into_bytes())
    }

    /// Build an extension whose content begins with `header` (if present).
    pub fn build_with_header(
        mono: bool,
        header: Option<&SbrHeader>,
        data_bits: &[bool],
        crc_enabled: bool,
    ) -> Result<Vec<u8>> {
        let mut content = PackedBits::with_capacity(data_bits.len() + 64);
        if let Some(h) = header {
            h.write_packed(&mut content, mono);
        }
        content.append_packed(&PackedBits::from_bools(data_bits));
        Self::build_packed(header.is_some(), mono, &content, crc_enabled)
    }
}
