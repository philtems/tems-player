use std::fmt;

/// Errors returned by this crate.
#[derive(Debug)]
pub enum Error {
    /// An underlying I/O error.
    Io(std::io::Error),
    /// The input does not look like a Bonk stream or its header is invalid.
    InvalidHeader(&'static str),
    /// The stream uses a version this decoder does not understand.
    UnsupportedVersion(u8),
    /// The compressed data is truncated or malformed.
    Corrupt(&'static str),
    /// The encoder/decoder options are invalid.
    InvalidConfig(&'static str),
    /// `finish` was called before all declared samples were supplied.
    NotEnoughSamples { expected: u64, got: u64 },
    /// More samples were supplied than declared in the header.
    TooManySamples,
    /// The input ended in the middle of a value.
    UnexpectedEof,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::InvalidHeader(msg) => write!(f, "invalid Bonk header: {msg}"),
            Error::UnsupportedVersion(v) => {
                write!(
                    f,
                    "unsupported Bonk format version {v} (only version 0 is supported)"
                )
            }
            Error::Corrupt(msg) => write!(f, "corrupt Bonk stream: {msg}"),
            Error::InvalidConfig(msg) => write!(f, "invalid configuration: {msg}"),
            Error::NotEnoughSamples { expected, got } => write!(
                f,
                "not enough samples: header declares {expected}, only {got} were supplied"
            ),
            Error::TooManySamples => write!(
                f,
                "too many samples supplied (the total is fixed by the stream header)"
            ),
            Error::UnexpectedEof => write!(f, "unexpected end of input"),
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

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            Error::UnexpectedEof
        } else {
            Error::Io(e)
        }
    }
}

/// Convenient result type used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;
