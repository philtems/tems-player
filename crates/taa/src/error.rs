//! Error types shared by the codec.

use std::fmt;

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors produced while reading, writing or decoding a TAA stream.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    InvalidHeader(&'static str),
    InvalidConfig(&'static str),
    Unsupported(&'static str),
    Corrupt(&'static str),
    Model(crate::entropy::ModelError),
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<crate::entropy::ModelError> for Error {
    fn from(value: crate::entropy::ModelError) -> Self {
        Self::Model(value)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidHeader(m) => write!(f, "invalid header: {m}"),
            Self::InvalidConfig(m) => write!(f, "invalid configuration: {m}"),
            Self::Unsupported(m) => write!(f, "unsupported: {m}"),
            Self::Corrupt(m) => write!(f, "corrupt stream: {m}"),
            Self::Model(e) => write!(f, "model error: {e:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
