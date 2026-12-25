//! Error handling for the CELT codec.

use core::fmt;

/// Result type used throughout the crate.
pub type Result<T> = core::result::Result<T, Error>;

/// Errors returned by the encoder, the decoder and the Ogg container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An argument is outside of the range accepted by CELT.
    BadArgument(&'static str),
    /// The requested sampling rate is not available in this build.
    UnsupportedSampleRate(u32),
    /// The requested number of channels is not supported (CELT supports 1 or 2).
    UnsupportedChannels(u16),
    /// The requested frame size is not valid for the selected mode.
    UnsupportedFrameSize(usize),
    /// The provided PCM buffer does not contain exactly one frame.
    BadFrameLength {
        /// Number of samples (per channel) required by the current mode.
        expected: usize,
        /// Number of samples (per channel) supplied by the caller.
        actual: usize,
    },
    /// The output buffer is too small to hold a compressed packet.
    BufferTooSmall {
        /// Size of the output buffer.
        size: usize,
        /// Number of bytes requested by the encoder.
        needed: usize,
    },
    /// The compressed packet is corrupted or cannot be decoded by this mode.
    CorruptedData,
    /// An internal codec invariant was violated.
    Internal(&'static str),
    /// Memory allocation failed.
    AllocationFailed,
    /// The Ogg container is malformed.
    Ogg(&'static str),
    /// The Ogg stream uses a codec other than CELT.
    NotCelt,
    /// Two codec states are incompatible (sample rate, channels or frame size).
    IncompatibleStream {
        /// Human-readable description of the mismatch.
        reason: &'static str,
    },
    /// An I/O error occurred while reading or writing a container.
    Io(std::io::ErrorKind),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadArgument(what) => write!(f, "invalid argument: {what}"),
            Error::UnsupportedSampleRate(rate) => {
                write!(f, "unsupported CELT sample rate: {rate} Hz")
            }
            Error::UnsupportedChannels(ch) => {
                write!(f, "unsupported channel count: {ch} (CELT supports 1 or 2)")
            }
            Error::UnsupportedFrameSize(size) => {
                write!(f, "unsupported CELT frame size: {size} samples")
            }
            Error::BadFrameLength { expected, actual } => write!(
                f,
                "bad frame length: expected {expected} samples per channel, got {actual}"
            ),
            Error::BufferTooSmall { size, needed } => {
                write!(f, "output buffer too small: {size} bytes available, {needed} needed")
            }
            Error::CorruptedData => write!(f, "corrupted or undecodable CELT packet"),
            Error::Internal(what) => write!(f, "internal CELT error: {what}"),
            Error::AllocationFailed => write!(f, "memory allocation failed"),
            Error::Ogg(what) => write!(f, "invalid Ogg stream: {what}"),
            Error::NotCelt => write!(f, "the Ogg stream does not contain CELT audio"),
            Error::IncompatibleStream { reason } => write!(f, "incompatible stream: {reason}"),
            Error::Io(kind) => write!(f, "I/O error: {kind:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        None
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Error::Io(value.kind())
    }
}

impl From<crate::sys::CeltError> for Error {
    fn from(value: crate::sys::CeltError) -> Self {
        match value {
            crate::sys::CeltError::BadArgument => Error::BadArgument("CELT rejected the argument"),
            crate::sys::CeltError::BufferTooSmall => Error::BufferTooSmall { size: 0, needed: 0 },
            crate::sys::CeltError::Internal => Error::Internal("reference implementation failure"),
            crate::sys::CeltError::CorruptedData => Error::CorruptedData,
            crate::sys::CeltError::Unimplemented => Error::Internal("unimplemented CELT request"),
            crate::sys::CeltError::InvalidState => Error::Internal("invalid CELT state"),
            crate::sys::CeltError::AllocationFailed => Error::AllocationFailed,
        }
    }
}
