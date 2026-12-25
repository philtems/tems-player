//! Public configuration types for the encoder and decoder.

use crate::packet::{Bandwidth, Format, ambisonics_order};
use crate::{Error, Result};

/// Intended use of the encoder (liboac `OAC_APPLICATION_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Application {
    /// Interactive speech: favours intelligibility and SILK/hybrid coding.
    Voip,
    /// General audio and music: favours fidelity.
    Audio,
    /// Lowest possible latency: CELT only.
    RestrictedLowDelay,
    /// Experts only: force SILK coding. Not supported by the current
    /// Opus-compatible core.
    RestrictedSilk,
    /// Experts only: force CELT coding.
    RestrictedCelt,
}

impl Application {
    pub(crate) fn to_opus(self) -> Result<rusty_opus::Application> {
        Ok(match self {
            Self::Voip => rusty_opus::Application::Voip,
            Self::Audio => rusty_opus::Application::Audio,
            Self::RestrictedLowDelay | Self::RestrictedCelt => {
                rusty_opus::Application::RestrictedLowDelay
            }
            Self::RestrictedSilk => {
                return Err(Error::Unsupported(
                    "forced SILK-only application needs a SILK-only backend",
                ));
            }
        })
    }
}

/// Optional signal hint (liboac `OAC_SET_SIGNAL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    /// The input is predominantly speech.
    Voice,
    /// The input is predominantly music.
    Music,
}

impl Signal {
    pub(crate) const fn to_opus(self) -> rusty_opus::SignalType {
        match self {
            Self::Voice => rusty_opus::SignalType::Voice,
            Self::Music => rusty_opus::SignalType::Music,
        }
    }
}

/// Encoder configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    /// PCM sampling rate in Hz. The Opus-compatible core supports
    /// 8/12/16/24/48 kHz; OAC's 96 kHz extension is not wired yet.
    pub sample_rate: u32,
    /// Number of channels. Mono/stereo use the SILK/CELT/hybrid core;
    /// 3–256 channels use native multichannel CELT (standard surround or
    /// ambisonics).
    pub channels: u16,
    /// Intended use.
    pub application: Application,
    /// Target bitrate in bits per second.
    pub bitrate_bps: u32,
    /// Computational complexity, 0 (fastest) to 10 (best quality).
    pub complexity: u8,
    /// Constant bitrate when true, variable bitrate otherwise. The native
    /// multichannel backend currently always emits CBR.
    pub use_cbr: bool,
    /// Embed SILK in-band forward error correction.
    pub use_inband_fec: bool,
    /// Expected packet-loss percentage, 0..=100.
    pub packet_loss_percent: u8,
    /// Optional speech/music hint.
    pub signal: Option<Signal>,
    /// Force a coded bandwidth; `None` lets the encoder choose.
    pub bandwidth: Option<Bandwidth>,
    /// Upper bound on the automatically selected bandwidth.
    pub max_bandwidth: Option<Bandwidth>,
    /// Standard (mono/stereo/surround) or ambisonics.
    pub format: Format,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 1,
            application: Application::Audio,
            bitrate_bps: 64_000,
            complexity: 10,
            use_cbr: false,
            use_inband_fec: false,
            packet_loss_percent: 0,
            signal: None,
            bandwidth: None,
            max_bandwidth: None,
            format: Format::Standard,
        }
    }
}

impl EncoderConfig {
    /// Create a config for `sample_rate`, `channels` and `application`,
    /// with the other fields at their defaults.
    #[must_use]
    pub fn new(sample_rate: u32, channels: u16, application: Application) -> Self {
        Self {
            sample_rate,
            channels,
            application,
            ..Self::default()
        }
    }

    /// Select the OAC audio format.
    #[must_use]
    pub const fn with_format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !matches!(self.sample_rate, 8_000 | 12_000 | 16_000 | 24_000 | 48_000) {
            if self.sample_rate == 96_000 {
                return Err(Error::Unsupported(
                    "96 kHz OAC (QEXT) is not implemented yet",
                ));
            }
            return Err(Error::BadArg("unsupported sampling rate"));
        }
        if self.channels == 0 || self.channels > crate::packet::MAX_CHANNELS as u16 {
            return Err(Error::BadArg("invalid channel count"));
        }
        if self.format == Format::Ambisonics {
            let order = ambisonics_order(self.channels)
                .ok_or(Error::BadArg("ambisonics needs (order+1)^2 channels"))?;
            if order > crate::packet::MAX_AMBISONICS_ORDER {
                return Err(Error::BadArg("ambisonics order too large"));
            }
            if self.application == Application::RestrictedSilk {
                return Err(Error::BadArg("ambisonics is CELT-only"));
            }
        } else if self.channels > 2 && self.application == Application::RestrictedSilk {
            return Err(Error::BadArg("multichannel is CELT-only"));
        }
        if self.complexity > 10 {
            return Err(Error::BadArg("complexity must be in 0..=10"));
        }
        if self.packet_loss_percent > 100 {
            return Err(Error::BadArg("packet loss must be in 0..=100"));
        }
        if self.bitrate_bps == 0 {
            return Err(Error::BadArg("bitrate must be positive"));
        }
        Ok(())
    }
}

/// Decoder configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderConfig {
    /// Output sampling rate in Hz.
    pub sample_rate: u32,
    /// Output channel count.
    pub channels: u16,
    /// Standard (mono/stereo/surround) or ambisonics.
    pub format: Format,
}

impl DecoderConfig {
    /// Create a decoder config.
    #[must_use]
    pub const fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
            format: Format::Standard,
        }
    }

    /// Select the OAC audio format.
    #[must_use]
    pub const fn with_format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !matches!(self.sample_rate, 8_000 | 12_000 | 16_000 | 24_000 | 48_000) {
            if self.sample_rate == 96_000 {
                return Err(Error::Unsupported(
                    "96 kHz OAC (QEXT) is not implemented yet",
                ));
            }
            return Err(Error::BadArg("unsupported sampling rate"));
        }
        if self.channels == 0 || self.channels > crate::packet::MAX_CHANNELS as u16 {
            return Err(Error::BadArg("invalid channel count"));
        }
        if self.format == Format::Ambisonics {
            let order = ambisonics_order(self.channels)
                .ok_or(Error::BadArg("ambisonics needs (order+1)^2 channels"))?;
            if order > crate::packet::MAX_AMBISONICS_ORDER {
                return Err(Error::BadArg("ambisonics order too large"));
            }
        }
        Ok(())
    }
}

pub(crate) fn bandwidth_to_opus(bw: Bandwidth) -> rusty_opus::Bandwidth {
    match bw {
        Bandwidth::Narrowband => rusty_opus::Bandwidth::Narrowband,
        Bandwidth::Mediumband => rusty_opus::Bandwidth::Mediumband,
        Bandwidth::Wideband => rusty_opus::Bandwidth::Wideband,
        Bandwidth::Superwideband => rusty_opus::Bandwidth::Superwideband,
        Bandwidth::Fullband => rusty_opus::Bandwidth::Fullband,
    }
}
