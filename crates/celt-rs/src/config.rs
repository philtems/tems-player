//! Codec configuration.

use crate::error::{Error, Result};

/// Sampling rate of the built-in standard CELT mode.
pub const SUPPORTED_SAMPLE_RATE: u32 = 48_000;

/// Sampling rates accepted by the custom-mode builder.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// Highest sampling rate accepted by the custom-mode builder.
pub const MAX_SAMPLE_RATE: u32 = 96_000;

/// Frame sizes of the built-in standard CELT mode (120, 240, 480 and 960
/// samples per channel).  Custom modes accept other even frame sizes between
/// [`MIN_FRAME_SIZE`] and [`MAX_FRAME_SIZE`].
pub const SUPPORTED_FRAME_SIZES: [usize; 4] = [120, 240, 480, 960];

/// Smallest frame size accepted by the custom-mode builder.
pub const MIN_FRAME_SIZE: usize = 40;

/// Largest frame size accepted by the custom-mode builder.
pub const MAX_FRAME_SIZE: usize = 1024;

/// Maximum compressed packet size accepted by CELT (1275 bytes).
pub const MAX_PACKET_BYTES: usize = 1275;

/// Inter-frame prediction mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Prediction {
    /// Decode every frame independently.
    Independent = 0,
    /// Allow short-term inter-frame prediction.
    ShortTerm = 1,
    /// Allow long-term inter-frame prediction.
    LongTerm = 2,
}

/// Encoder configuration.
///
/// The defaults target a 48 kHz mono stream at 64 kbit/s with 10 ms frames,
/// which is the classical CELT configuration:
///
/// ```
/// use celt::EncoderConfig;
///
/// let config = EncoderConfig::default();
/// assert_eq!(config.sample_rate, 48_000);
/// assert_eq!(config.frame_size, 480);
/// assert_eq!(config.bitrate, 64_000);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Sampling rate of the input PCM, from [`MIN_SAMPLE_RATE`] to
    /// [`MAX_SAMPLE_RATE`].  48 kHz uses the built-in standard mode; other
    /// rates build a custom mode.
    pub sample_rate: u32,
    /// Number of channels (1 or 2).
    pub channels: u16,
    /// Number of samples per channel in one frame.  The standard 48 kHz mode
    /// uses one of [`SUPPORTED_FRAME_SIZES`]; custom modes accept even frame
    /// sizes from [`MIN_FRAME_SIZE`] to [`MAX_FRAME_SIZE`], subject to the CELT
    /// duration limits (at least 1 ms and at most 3.3 ms per short MDCT).
    pub frame_size: usize,
    /// Target bitrate in bits per second.
    pub bitrate: u32,
    /// Enable variable bitrate.
    pub vbr: bool,
    /// Constrain VBR so that the long-term rate follows the target bitrate.
    pub constrained_vbr: bool,
    /// Encoder complexity, from 0 (fastest) to 10 (best quality).
    pub complexity: u8,
    /// Inter-frame prediction mode.
    pub prediction: Prediction,
    /// Expected packet loss percentage (0-100), used for intra decisions.
    pub loss_rate: u8,
    /// Optional hard limit on the compressed packet size.  When `None`, the
    /// encoder uses the CELT maximum of 1275 bytes and lets the bitrate
    /// controller choose the actual size.
    pub max_packet_bytes: Option<usize>,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            sample_rate: SUPPORTED_SAMPLE_RATE,
            channels: 1,
            frame_size: 480,
            bitrate: 64_000,
            vbr: false,
            constrained_vbr: true,
            complexity: 5,
            prediction: Prediction::LongTerm,
            loss_rate: 0,
            max_packet_bytes: None,
        }
    }
}

impl EncoderConfig {
    /// Creates a configuration with the given stream parameters and defaults
    /// for every other option.
    pub fn new(sample_rate: u32, channels: u16, frame_size: usize) -> Self {
        Self {
            sample_rate,
            channels,
            frame_size,
            ..Self::default()
        }
    }

    /// Validates the configuration and returns the effective maximum packet
    /// size.
    pub fn validate(&self) -> Result<usize> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&self.sample_rate) {
            return Err(Error::UnsupportedSampleRate(self.sample_rate));
        }
        if !(1..=2).contains(&self.channels) {
            return Err(Error::UnsupportedChannels(self.channels));
        }
        if self.frame_size < MIN_FRAME_SIZE
            || self.frame_size > MAX_FRAME_SIZE
            || self.frame_size % 2 != 0
        {
            return Err(Error::UnsupportedFrameSize(self.frame_size));
        }
        if (self.frame_size as u64) * 1000 < self.sample_rate as u64 {
            return Err(Error::UnsupportedFrameSize(self.frame_size));
        }
        if self.complexity > 10 {
            return Err(Error::BadArgument("complexity must be between 0 and 10"));
        }
        if self.loss_rate > 100 {
            return Err(Error::BadArgument("loss_rate must be between 0 and 100"));
        }
        if self.bitrate <= 500 {
            return Err(Error::BadArgument("bitrate must be greater than 500 bit/s"));
        }
        let max = self.max_packet_bytes.unwrap_or(MAX_PACKET_BYTES);
        if !(2..=MAX_PACKET_BYTES).contains(&max) {
            return Err(Error::BadArgument(
                "max_packet_bytes must be between 2 and 1275",
            ));
        }
        Ok(max)
    }

    /// Number of samples (across all channels) in one frame.
    pub fn samples_per_frame(&self) -> usize {
        self.frame_size * self.channels as usize
    }

    /// Frame duration in seconds.
    pub fn frame_duration(&self) -> f64 {
        self.frame_size as f64 / self.sample_rate as f64
    }
}

/// Decoder configuration, used when decoding raw (non-Ogg) CELT packets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoderConfig {
    /// Sampling rate of the encoded stream.
    pub sample_rate: u32,
    /// Number of channels (1 or 2).
    pub channels: u16,
    /// Number of samples per channel in one frame.
    pub frame_size: usize,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            sample_rate: SUPPORTED_SAMPLE_RATE,
            channels: 1,
            frame_size: 480,
        }
    }
}

impl DecoderConfig {
    /// Creates a decoder configuration.
    pub fn new(sample_rate: u32, channels: u16, frame_size: usize) -> Self {
        Self {
            sample_rate,
            channels,
            frame_size,
        }
    }

    /// Validates the configuration.
    pub fn validate(&self) -> Result<()> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&self.sample_rate) {
            return Err(Error::UnsupportedSampleRate(self.sample_rate));
        }
        if !(1..=2).contains(&self.channels) {
            return Err(Error::UnsupportedChannels(self.channels));
        }
        if self.frame_size < MIN_FRAME_SIZE
            || self.frame_size > MAX_FRAME_SIZE
            || self.frame_size % 2 != 0
        {
            return Err(Error::UnsupportedFrameSize(self.frame_size));
        }
        if (self.frame_size as u64) * 1000 < self.sample_rate as u64 {
            return Err(Error::UnsupportedFrameSize(self.frame_size));
        }
        Ok(())
    }
}
