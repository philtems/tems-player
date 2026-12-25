//! Error types for the `tems-mp3` crate.

use std::fmt;
use std::io;

/// Convenient result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by decoding, encoding, detection and mp3PRO bitstream
/// operations.
#[derive(Debug)]
pub enum Error {
    /// Underlying `oxideav_mp3` stream encoder failure.
    CoreEncode(crate::mp3core::StreamEncodeError),
    /// Underlying `oxideav_core` error returned by `oxideav-mp3`.
    Core(crate::core::Error),
    /// Underlying `oxideav_mp3` placeholder error.
    CoreMp3(crate::mp3core::Error),
    /// Underlying I/O error.
    Io(io::Error),
    /// Invalid caller configuration.
    InvalidOptions(String),
    /// Malformed or unsupported input bitstream.
    InvalidBitstream(String),
    /// mp3PRO extension parsing/building failure.
    Mp3Pro(String),
    /// Encoder could not reserve enough ancillary space for mp3PRO data.
    AncillarySpace {
        frame: usize,
        needed: usize,
        available: usize,
    },
    /// The requested feature is not supported.
    Unsupported(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CoreEncode(e) => write!(f, "MP3 core encoder error: {e}"),
            Self::Core(e) => write!(f, "MP3 core codec error: {e}"),
            Self::CoreMp3(e) => write!(f, "MP3 core codec error: {e}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidOptions(msg) => write!(f, "invalid encoder/decoder options: {msg}"),
            Self::InvalidBitstream(msg) => write!(f, "invalid MP3 bitstream: {msg}"),
            Self::Mp3Pro(msg) => write!(f, "mp3PRO error: {msg}"),
            Self::AncillarySpace {
                frame,
                needed,
                available,
            } => write!(
                f,
                "not enough ancillary space in MP3 frame {frame} for mp3PRO SBR extension \
                 (needed {needed} bytes, available {available}); lower the core bitrate"
            ),
            Self::Unsupported(msg) => write!(f, "unsupported operation: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<crate::core::Error> for Error {
    fn from(value: crate::core::Error) -> Self {
        Self::Core(value)
    }
}

impl From<crate::mp3core::StreamEncodeError> for Error {
    fn from(value: crate::mp3core::StreamEncodeError) -> Self {
        Self::CoreEncode(value)
    }
}

impl From<crate::mp3core::Error> for Error {
    fn from(value: crate::mp3core::Error) -> Self {
        Self::CoreMp3(value)
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
