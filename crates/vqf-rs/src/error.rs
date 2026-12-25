use std::fmt;
use std::io;

/// Errors produced while reading or decoding a VQF stream.
#[derive(Debug)]
pub enum Error {
    /// An I/O error occurred while reading the container.
    Io(io::Error),
    /// The container or the packet is malformed.
    InvalidData(String),
    /// The stream uses a TwinVQ mode that this crate does not implement.
    UnsupportedMode(String),
    /// The packet was shorter than the decoder's block alignment.
    PacketTooSmall { size: usize, expected: usize },
    /// The caller-provided output buffer is too small.
    OutputBufferTooSmall { size: usize, expected: usize },
    /// The input ended in the middle of a container structure or packet.
    Truncated,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::InvalidData(msg) => write!(f, "invalid VQF data: {msg}"),
            Error::UnsupportedMode(msg) => write!(f, "unsupported VQF mode: {msg}"),
            Error::PacketTooSmall { size, expected } => {
                write!(
                    f,
                    "packet is too small ({size} bytes, expected at least {expected})"
                )
            }
            Error::OutputBufferTooSmall { size, expected } => {
                write!(
                    f,
                    "output buffer is too small ({size} samples, expected at least {expected})"
                )
            }
            Error::Truncated => write!(f, "unexpected end of VQF stream"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Error::Io(value)
    }
}

/// Convenient result type used by this crate.
pub type Result<T> = std::result::Result<T, Error>;
