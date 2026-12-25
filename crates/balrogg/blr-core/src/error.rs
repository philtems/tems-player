// SPDX-License-Identifier: GPL-3.0-only

//! Error type shared by the crate.

use core::fmt;

/// Errors returned when reading or writing a balrogg archive.
///
/// The variants deliberately avoid allocating: decoder code paths run on
/// untrusted input and should stay cheap. Later codec crates can wrap this
/// type and add context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input does not start with a balrogg archive header.
    NotAnArchive,
    /// The archive is structurally invalid or truncated.
    Malformed(&'static str),
    /// The archive is well-formed but uses something this build does not
    /// implement (newer format, unknown codec, ...).
    Unsupported(&'static str),
    /// The requested codec or feature is planned but not implemented yet.
    NotImplemented(&'static str),
    /// A configured size or resource limit was exceeded.
    Limit(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAnArchive => f.write_str("not a balrogg archive"),
            Error::Malformed(what) => write!(f, "malformed archive: {what}"),
            Error::Unsupported(what) => write!(f, "unsupported archive: {what}"),
            Error::NotImplemented(what) => write!(f, "not implemented: {what}"),
            Error::Limit(what) => write!(f, "limit exceeded: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// Convenience alias used throughout the crate.
pub type Result<T> = core::result::Result<T, Error>;
