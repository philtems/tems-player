//! CELT mode handling.

use crate::config::{EncoderConfig, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use crate::error::{Error, Result};
use crate::sys;

/// Public description of a CELT mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeInfo {
    /// Sampling rate of the mode.
    pub sample_rate: u32,
    /// Number of overlapping samples per frame.
    pub overlap: usize,
    /// Maximum frame size supported by the mode.
    pub max_frame_size: usize,
    /// Number of samples in the shortest MDCT window.
    pub short_mdct_size: usize,
    /// Number of defined frequency bands.
    pub band_count: usize,
}

pub(crate) struct Mode {
    inner: sys::modes::CELTMode,
    info: ModeInfo,
}

impl Mode {
    pub(crate) fn new(sample_rate: u32, frame_size: usize) -> Result<Self> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(Error::UnsupportedSampleRate(sample_rate));
        }
        let mode = sys::modes::celt_mode_create(sample_rate as i32, frame_size as i32)
            .ok_or(Error::UnsupportedFrameSize(frame_size))?;
        let info = ModeInfo {
            sample_rate: mode.Fs as u32,
            overlap: mode.overlap as usize,
            max_frame_size: (mode.shortMdctSize << mode.maxLM) as usize,
            short_mdct_size: mode.shortMdctSize as usize,
            band_count: mode.nbEBands as usize,
        };
        Ok(Self { inner: mode, info })
    }

    pub(crate) fn as_ref(&self) -> &sys::modes::CELTMode {
        &self.inner
    }

    pub(crate) fn info(&self) -> ModeInfo {
        self.info
    }
}

/// Returns information about the CELT mode for the given configuration.
pub fn mode_info(config: &EncoderConfig) -> Result<ModeInfo> {
    config.validate()?;
    Ok(Mode::new(config.sample_rate, config.frame_size)?.info())
}
