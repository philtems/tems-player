//! SBR header syntax used by mp3PRO (mode 2 / `hdr_present = 1` packets).

use crate::bitstream::{BitBoolReader, BitSink, BitWriter, PackedBits};

/// Parsed SBR header fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SbrHeader {
    /// First 2-bit mp3PRO-specific field (reserved/version, normally 0).
    pub hdr_field0: u8,
    /// `bs_amp_res` (1 bit): envelope amplitude resolution.
    pub amp_res: u8,
    /// `bs_start_freq` (4 bits).
    pub start_freq: u8,
    /// `bs_stop_freq` (4 bits).
    pub stop_freq: u8,
    /// `bs_xover_band` (3 bits).
    pub xover_band: u8,
    /// `hdr_field1` (1 bit): gates the optional 3-bit `D+184` data field.
    pub hdr_field1: u8,
    /// `bs_header_extra_1` flag.
    pub extra_1_present: bool,
    /// `bs_header_extra_2` flag.
    pub extra_2_present: bool,
    /// Reserved 2-bit mono field present when the packet is mono.
    pub mono_reserved: u8,
    /// `bs_freq_scale` (2 bits), present when `extra_1_present`.
    pub freq_scale: u8,
    /// `bs_alter_scale` (1 bit), present when `extra_1_present`.
    pub alter_scale: u8,
    /// `bs_noise_bands` (2 bits), present when `extra_1_present`.
    pub noise_bands: u8,
    /// `bs_limiter_bands` (2 bits), present when `extra_2_present`.
    pub limiter_bands: u8,
    /// `bs_limiter_gains` (2 bits), present when `extra_2_present`.
    pub limiter_gains: u8,
    /// `bs_interpol_freq` (1 bit), present when `extra_2_present`.
    pub interpol_freq: u8,
    /// `bs_smoothing_mode` (1 bit), present when `extra_2_present`.
    pub smoothing_mode: u8,
    /// Trailing ignored bit (present when `extra_2_present`).
    pub ignored_extra_2: u8,
}

impl SbrHeader {
    /// Default header configuration used by the THOMSON encoder for typical
    /// mp3PRO streams (core <= 24 kHz, output 32 / 44.1 / 48 kHz).
    #[must_use]
    pub fn default_mp3pro(core_sample_rate: u32) -> Self {
        let (start_freq, stop_freq) = match core_sample_rate {
            16_000 => (4, 12),
            22_050 => (5, 12),
            24_000 => (5, 12),
            _ => (5, 12),
        };
        Self {
            hdr_field0: 0,
            amp_res: 1,
            start_freq,
            stop_freq,
            xover_band: 0,
            hdr_field1: 0,
            extra_1_present: false,
            extra_2_present: false,
            mono_reserved: 0,
            freq_scale: 2,
            alter_scale: 1,
            noise_bands: 2,
            limiter_bands: 2,
            limiter_gains: 2,
            interpol_freq: 1,
            smoothing_mode: 1,
            ignored_extra_2: 0,
        }
    }

    /// Serialize the SBR header (MSB first) into `writer`.
    pub fn write_bits(&self, writer: &mut BitWriter, mono: bool) {
        self.write_fields(writer, mono);
    }

    pub(crate) fn write_packed(&self, writer: &mut PackedBits, mono: bool) {
        self.write_fields(writer, mono);
    }

    fn write_fields<W: BitSink>(&self, writer: &mut W, mono: bool) {
        writer.write_bits(u32::from(self.hdr_field0), 2);
        writer.write_bits(u32::from(self.amp_res), 1);
        writer.write_bits(u32::from(self.start_freq), 4);
        writer.write_bits(u32::from(self.stop_freq), 4);
        writer.write_bits(u32::from(self.xover_band), 3);
        // Mode-2 reserved 2 bits + hdr_field1.
        writer.write_bits(0, 2);
        writer.write_bits(u32::from(self.hdr_field1), 1);
        writer.write_bit(self.extra_1_present);
        writer.write_bit(self.extra_2_present);
        if mono {
            writer.write_bits(u32::from(self.mono_reserved), 2);
        }
        if self.extra_1_present {
            writer.write_bits(u32::from(self.freq_scale), 2);
            writer.write_bits(u32::from(self.alter_scale), 1);
            writer.write_bits(u32::from(self.noise_bands), 2);
        }
        if self.extra_2_present {
            writer.write_bits(u32::from(self.limiter_bands), 2);
            writer.write_bits(u32::from(self.limiter_gains), 2);
            writer.write_bits(u32::from(self.interpol_freq), 1);
            writer.write_bits(u32::from(self.smoothing_mode), 1);
            writer.write_bits(u32::from(self.ignored_extra_2), 1);
        }
    }

    /// Parse an SBR header from a boolean bit slice.
    pub fn read_bits(reader: &mut BitBoolReader<'_>, mono: bool) -> Option<Self> {
        let hdr_field0 = reader.read_bits(2)? as u8;
        let amp_res = reader.read_bits(1)? as u8;
        let start_freq = reader.read_bits(4)? as u8;
        let stop_freq = reader.read_bits(4)? as u8;
        let xover_band = reader.read_bits(3)? as u8;
        let _reserved = reader.read_bits(2)?;
        let hdr_field1 = reader.read_bits(1)? as u8;
        let extra_1_present = reader.read_bit()?;
        let extra_2_present = reader.read_bit()?;
        let mono_reserved = if mono {
            reader.read_bits(2)? as u8
        } else {
            0
        };
        let (mut freq_scale, mut alter_scale, mut noise_bands) = (2, 1, 2);
        if extra_1_present {
            freq_scale = reader.read_bits(2)? as u8;
            alter_scale = reader.read_bits(1)? as u8;
            noise_bands = reader.read_bits(2)? as u8;
        }
        let (mut limiter_bands, mut limiter_gains, mut interpol_freq, mut smoothing_mode, mut ignored_extra_2) =
            (2, 2, 1, 1, 0);
        if extra_2_present {
            limiter_bands = reader.read_bits(2)? as u8;
            limiter_gains = reader.read_bits(2)? as u8;
            interpol_freq = reader.read_bits(1)? as u8;
            smoothing_mode = reader.read_bits(1)? as u8;
            ignored_extra_2 = reader.read_bits(1)? as u8;
        }
        Some(Self {
            hdr_field0,
            amp_res,
            start_freq,
            stop_freq,
            xover_band,
            hdr_field1,
            extra_1_present,
            extra_2_present,
            mono_reserved,
            freq_scale,
            alter_scale,
            noise_bands,
            limiter_bands,
            limiter_gains,
            interpol_freq,
            smoothing_mode,
            ignored_extra_2,
        })
    }
}
