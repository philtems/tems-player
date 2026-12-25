#![forbid(unsafe_code)]
use crate::error::{Error, Result};

/// Sample container formats defined by the OptimFROG specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SampleType {
    Uint8 = 0,
    Sint8 = 1,
    Uint16 = 2,
    Sint16 = 3,
    Uint24 = 4,
    Sint24 = 5,
    Uint32 = 6,
    Sint32 = 7,
    Float32_1 = 8,
    Float32_16 = 9,
    Float32_24 = 10,
}

impl SampleType {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Uint8,
            1 => Self::Sint8,
            2 => Self::Uint16,
            3 => Self::Sint16,
            4 => Self::Uint24,
            5 => Self::Sint24,
            6 => Self::Uint32,
            7 => Self::Sint32,
            8 => Self::Float32_1,
            9 => Self::Float32_16,
            10 => Self::Float32_24,
            _ => return None,
        })
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "UINT8" => Self::Uint8,
            "SINT8" => Self::Sint8,
            "UINT16" => Self::Uint16,
            "SINT16" => Self::Sint16,
            "UINT24" => Self::Uint24,
            "SINT24" => Self::Sint24,
            "UINT32" => Self::Uint32,
            "SINT32" => Self::Sint32,
            "FLOAT32_1" | "FLOAT32_0" => Self::Float32_1,
            "FLOAT32_16" => Self::Float32_16,
            "FLOAT32_24" => Self::Float32_24,
            _ => return None,
        })
    }

    pub const fn bits_per_sample(self) -> u32 {
        match self {
            Self::Uint8 | Self::Sint8 => 8,
            Self::Uint16 | Self::Sint16 => 16,
            Self::Uint24 | Self::Sint24 => 24,
            Self::Uint32 | Self::Sint32 | Self::Float32_1 | Self::Float32_16 | Self::Float32_24 => 32,
        }
    }

    pub const fn bytes_per_sample(self) -> usize {
        (self.bits_per_sample() / 8) as usize
    }

    pub const fn is_unsigned(self) -> bool {
        matches!(self, Self::Uint8 | Self::Uint16 | Self::Uint24 | Self::Uint32)
    }

    pub const fn is_signed(self) -> bool {
        matches!(self, Self::Sint8 | Self::Sint16 | Self::Sint24 | Self::Sint32)
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::Float32_1 | Self::Float32_16 | Self::Float32_24)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Uint8 => "UINT8",
            Self::Sint8 => "SINT8",
            Self::Uint16 => "UINT16",
            Self::Sint16 => "SINT16",
            Self::Uint24 => "UINT24",
            Self::Sint24 => "SINT24",
            Self::Uint32 => "UINT32",
            Self::Sint32 => "SINT32",
            Self::Float32_1 => "FLOAT32_1",
            Self::Float32_16 => "FLOAT32_16",
            Self::Float32_24 => "FLOAT32_24",
        }
    }
}

/// Channel layout identifiers from the specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChannelConfig {
    Mono = 0,
    StereoLr = 1,
}

impl ChannelConfig {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn channels(self) -> u32 {
        match self {
            Self::Mono => 1,
            Self::StereoLr => 2,
        }
    }

    pub fn from_channels(channels: u32) -> Result<Self> {
        match channels {
            1 => Ok(Self::Mono),
            2 => Ok(Self::StereoLr),
            _ => Err(Error::Unsupported(format!(
                "OptimFROG supports 1 or 2 channels, got {channels}"
            ))),
        }
    }
}

/// Description of the PCM stream to encode/decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub channels: u32,
    pub sample_rate: u32,
    pub sample_type: SampleType,
}

impl AudioFormat {
    pub fn new(channels: u32, sample_rate: u32, sample_type: SampleType) -> Result<Self> {
        if channels != 1 && channels != 2 {
            return Err(Error::Unsupported(format!(
                "OptimFROG supports 1 or 2 channels, got {channels}"
            )));
        }
        if sample_type.is_float() {
            return Err(Error::Unsupported(
                "encoding IEEE float OptimFROG streams is not supported by this encoder".into(),
            ));
        }
        if sample_rate == 0 {
            return Err(Error::InvalidData("sample rate must be non-zero".into()));
        }
        Ok(Self {
            channels,
            sample_rate,
            sample_type,
        })
    }

    pub const fn bits_per_sample(&self) -> u32 {
        self.sample_type.bits_per_sample()
    }

    pub const fn bytes_per_sample(&self) -> usize {
        self.sample_type.bytes_per_sample()
    }

    pub const fn channel_config(&self) -> ChannelConfig {
        if self.channels == 1 {
            ChannelConfig::Mono
        } else {
            ChannelConfig::StereoLr
        }
    }

    pub const fn frame_bytes(&self) -> usize {
        self.bytes_per_sample() * self.channels as usize
    }
}

/// Information about a decoded OptimFROG file.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamInfo {
    pub channels: u32,
    pub sample_rate: u32,
    pub bits_per_sample: u32,
    pub bitrate: u32,
    pub version: u32,
    pub encoder_version: String,
    pub method: String,
    pub speedup: String,
    pub no_points: u64,
    pub original_size: u64,
    pub compressed_size: u64,
    pub length_ms: u64,
    pub sample_type: String,
    pub channel_config: String,
}

impl StreamInfo {
    /// Length in seconds.
    pub fn duration_seconds(&self) -> f64 {
        self.length_ms as f64 / 1000.0
    }

    pub fn sample_type_enum(&self) -> Option<SampleType> {
        SampleType::from_name(&self.sample_type)
    }

    pub fn frame_bytes(&self) -> usize {
        (self.bits_per_sample as usize / 8) * self.channels as usize
    }
}
