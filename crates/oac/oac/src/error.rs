//! Error type shared by the OAC framing and codec layers.

use core::fmt;

/// Result alias used throughout the crate.
pub type Result<T> = core::result::Result<T, Error>;

/// Errors returned by OAC parsing, encoding and decoding.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A caller-supplied argument is outside its valid range.
    BadArg(&'static str),
    /// The output buffer is too small. The contained value is the required
    /// size in bytes.
    BufferTooSmall(usize),
    /// The compressed packet is malformed or violates the OAC framing rules.
    InvalidPacket(&'static str),
    /// A valid OAC feature is not implemented by this build yet.
    Unsupported(&'static str),
    /// An internal codec stage failed.
    Internal(&'static str),
    /// An I/O error.
    Io(std::io::Error),
    /// An Ogg container error.
    Ogg(String),
    /// The underlying Opus-compatible codec core failed.
    Codec(rusty_opus::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadArg(msg) => write!(f, "invalid argument: {msg}"),
            Self::BufferTooSmall(need) => {
                write!(f, "output buffer too small (need {need} bytes)")
            }
            Self::InvalidPacket(msg) => write!(f, "invalid OAC packet: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported OAC feature: {msg}"),
            Self::Internal(msg) => write!(f, "internal codec error: {msg}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Ogg(msg) => write!(f, "Ogg error: {msg}"),
            Self::Codec(err) => write!(f, "codec error: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Codec(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<ogg::OggReadError> for Error {
    fn from(value: ogg::OggReadError) -> Self {
        Self::Ogg(value.to_string())
    }
}

impl From<rusty_opus::Error> for Error {
    fn from(value: rusty_opus::Error) -> Self {
        Self::Codec(value)
    }
}
