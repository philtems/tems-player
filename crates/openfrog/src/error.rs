#![forbid(unsafe_code)]
use std::fmt;
use std::io;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    InvalidData(String),
    Unsupported(String),
    Decode(String),
    Encode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::InvalidData(s) => write!(f, "invalid data: {s}"),
            Error::Unsupported(s) => write!(f, "unsupported: {s}"),
            Error::Decode(s) => write!(f, "decode error: {s}"),
            Error::Encode(s) => write!(f, "encode error: {s}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
