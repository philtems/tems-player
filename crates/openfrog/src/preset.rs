#![forbid(unsafe_code)]
use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Result};

/// Compression preset used by the encoder.
///
/// The names follow OptimFROG's compression-mode identifiers. The encoder
/// uses the corresponding reference algorithm families:
/// - `Fast`, `Normal`, `High`, `Extra`, `Ultra`, `Insane`: filter 1 + reader 2.
/// - `Best`: filter 1 + reader 1.
/// - `ExtraFast`: filter 2 + reader 2.
/// - `HighNew`, `ExtraNew`, `BestNew`, `UltraNew`, `TurboNew`, `FastNew`,
///   `NormalNew`: filter 3 (filter 1 primary plus filter 2 secondary with
///   per-window predictor selection) + reader 2.
///
/// Predictor parameters are tuned in this crate and may differ from the
/// reference command-line encoder's private optimization choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompressionPreset {
    Fast,
    Normal,
    High,
    Extra,
    Best,
    Ultra,
    Insane,
    ExtraFast,
    HighNew,
    ExtraNew,
    BestNew,
    UltraNew,
    TurboNew,
    FastNew,
    NormalNew,
}

/// Predictor profile used by the Rust encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PresetProfile {
    pub(crate) p1: u32,
    pub(crate) p2: u32,
    pub(crate) p3: u32,
    pub(crate) p4: u32,
}

/// Filter-2 parameter profile (the filter used by reference `extrafast` and
/// as the secondary predictor inside filter 3).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Filter2Profile {
    pub(crate) stages: usize,
    pub(crate) base_rate: i32,
    pub(crate) p1: i32,
    pub(crate) p3_shift: u32,
    pub(crate) p4_value: i32,
    pub(crate) orders1: &'static [i32],
    pub(crate) orders2: &'static [i32],
    pub(crate) rates_mono: &'static [i32],
    pub(crate) rates_stereo: &'static [i32],
}

static F2_ORDERS1: [i32; 4] = [512, 256, 128, 64];
static F2_ORDERS2: [i32; 4] = [128, 64, 32, 16];
static F2_RATES_MONO: [i32; 4] = [1, 86, 100, 100];
static F2_RATES_STEREO: [i32; 4] = [1, 161, 100, 100];

impl CompressionPreset {
    /// All presets in a convenient order from faster/simpler to heavier.
    pub const ALL: [Self; 15] = [
        Self::Fast,
        Self::Normal,
        Self::High,
        Self::Extra,
        Self::Best,
        Self::Ultra,
        Self::Insane,
        Self::ExtraFast,
        Self::HighNew,
        Self::ExtraNew,
        Self::BestNew,
        Self::UltraNew,
        Self::TurboNew,
        Self::FastNew,
        Self::NormalNew,
    ];

    /// Canonical lower-case name, as accepted by the reference command line.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Extra => "extra",
            Self::Best => "best",
            Self::Ultra => "ultra",
            Self::Insane => "insane",
            Self::ExtraFast => "extrafast",
            Self::HighNew => "highnew",
            Self::ExtraNew => "extranew",
            Self::BestNew => "bestnew",
            Self::UltraNew => "ultranew",
            Self::TurboNew => "turbonew",
            Self::FastNew => "fastnew",
            Self::NormalNew => "normalnew",
        }
    }

    /// OptimFROG compression-mode code stored in the OFR main block.
    pub const fn mode_code(self) -> u8 {
        match self {
            Self::Fast => 0,
            Self::Normal => 1,
            Self::High => 2,
            Self::Extra => 3,
            Self::Best => 4,
            Self::Ultra => 5,
            Self::Insane => 6,
            Self::HighNew => 7,
            Self::ExtraNew => 8,
            Self::BestNew => 9,
            Self::UltraNew => 10,
            Self::ExtraFast => 11,
            Self::TurboNew => 12,
            Self::FastNew => 13,
            Self::NormalNew => 14,
        }
    }

    /// Byte stored in the main block (`mode << 3 | speedup`).
    /// The encoder uses the same `4x`/speedup-2 encoding as the reference
    /// Linux/x64 encoder.
    pub const fn compression_byte(self) -> u8 {
        (self.mode_code() << 3) | 2
    }

    /// Parse a preset name case-insensitively.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .iter()
            .copied()
            .find(|preset| preset.name().eq_ignore_ascii_case(name))
    }

    /// Reader type field in the COMP block's packed configuration.
    pub(crate) const fn reader_type(self) -> u8 {
        match self {
            Self::Best => 1,
            _ => 2,
        }
    }

    /// Filter type field in the COMP block's packed configuration.
    pub(crate) const fn filter_type(self) -> u8 {
        match self {
            Self::ExtraFast => 2,
            Self::HighNew
            | Self::ExtraNew
            | Self::BestNew
            | Self::UltraNew
            | Self::TurboNew
            | Self::FastNew
            | Self::NormalNew => 3,
            _ => 1,
        }
    }

    pub(crate) const fn filter2_profile(self) -> Filter2Profile {
        Filter2Profile {
            stages: 4,
            base_rate: 992,
            p1: 256,
            p3_shift: 2,
            p4_value: 64,
            orders1: &F2_ORDERS1,
            orders2: &F2_ORDERS2,
            rates_mono: &F2_RATES_MONO,
            rates_stereo: &F2_RATES_STEREO,
        }
    }

    pub(crate) const fn profile(self) -> PresetProfile {
        // Predictor parameters match the reference filter-1 presets where
        // available.  Newer names are mapped to stronger filter-1 profiles
        // because this encoder does not emit filter-2/filter-3 streams.
        match self {
            // p1=645, p2=128, p3=12, p4=4
            Self::Fast | Self::ExtraFast => PresetProfile { p1: 645, p2: 128, p3: 12, p4: 4 },
            // p1=2047, p2=128, p3=24, p4=8
            Self::Normal => PresetProfile { p1: 2047, p2: 128, p3: 24, p4: 8 },
            // p1=638, p2=128, p3=36, p4=12
            Self::High | Self::TurboNew => PresetProfile { p1: 638, p2: 128, p3: 36, p4: 12 },
            // p1=2048, p2=128, p3=48, p4=16
            Self::Extra | Self::FastNew => PresetProfile { p1: 2048, p2: 128, p3: 48, p4: 16 },
            // p1=2048, p2=128, p3=64, p4=20
            Self::Best | Self::HighNew | Self::NormalNew => PresetProfile { p1: 2048, p2: 128, p3: 64, p4: 20 },
            // p1=716, p2=128, p3=96, p4=32
            Self::Ultra | Self::ExtraNew => PresetProfile { p1: 716, p2: 128, p3: 96, p4: 32 },
            // p1=2048, p2=128, p3=128, p4=40
            Self::Insane | Self::BestNew | Self::UltraNew => PresetProfile { p1: 2048, p2: 128, p3: 128, p4: 40 },
        }
    }
}

impl Default for CompressionPreset {
    fn default() -> Self {
        Self::Normal
    }
}

impl fmt::Display for CompressionPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for CompressionPreset {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::from_name(s).ok_or_else(|| {
            Error::InvalidData(format!("unknown compression preset: {s}"))
        })
    }
}
