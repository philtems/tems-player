//! Safe Rust CELT reference implementation.
//!
//! This module is a faithful Rust translation of the original C sources from
//! `libcelt/` (CELT 0.11.4, Xiph.Org).  It is kept private: the public API
//! lives in the parent modules.  The code started from a `c2rust` translation
//! and has been converted to safe Rust using slices, `Vec`, references and
//! C-style names for fidelity with the reference implementation.

#![allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unused_assignments,
    unused_mut,
    unused_variables,
    unused_imports,
    unreachable_patterns,
    unused_parens,
    improper_ctypes,
    clippy::all
)]

pub mod bands;
pub mod celt;
pub mod cwrs;
pub mod entcode;
pub mod entdec;
pub mod entenc;
pub mod header;
pub mod kiss_fft;
pub mod laplace;
pub mod mathops;
pub mod mdct;
pub mod modes;
pub mod pitch;
pub mod rt;
pub mod plc;
pub mod quant_bands;
pub mod rate;
pub mod types;
pub mod vq;

/// Error codes and request constants mirroring `celt.h`.
pub use celt::{
    CELT_ALLOC_FAIL, CELT_BAD_ARG, CELT_BUFFER_TOO_SMALL, CELT_CORRUPTED_DATA,
    CELT_INTERNAL_ERROR, CELT_OK, CELT_UNIMPLEMENTED,
};

/// Invalid or already-freed codec state (not emitted by the translation,
/// because no translated function returns it, but part of the public C API).
pub const CELT_INVALID_STATE: i32 = -6;

/// Typed view of the negative CELT error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeltError {
    /// Invalid argument.
    BadArgument,
    /// Output buffer too small.
    BufferTooSmall,
    /// Internal codec error.
    Internal,
    /// Corrupted compressed data.
    CorruptedData,
    /// Unimplemented request.
    Unimplemented,
    /// Invalid codec state.
    InvalidState,
    /// Allocation failure.
    AllocationFailed,
}

/// Converts a raw CELT return code to a [`CeltError`], or `None` on success.
pub fn celt_error(code: i32) -> Option<CeltError> {
    match code {
        CELT_OK => None,
        CELT_BAD_ARG => Some(CeltError::BadArgument),
        CELT_BUFFER_TOO_SMALL => Some(CeltError::BufferTooSmall),
        CELT_INTERNAL_ERROR => Some(CeltError::Internal),
        CELT_CORRUPTED_DATA => Some(CeltError::CorruptedData),
        CELT_UNIMPLEMENTED => Some(CeltError::Unimplemented),
        CELT_INVALID_STATE => Some(CeltError::InvalidState),
        CELT_ALLOC_FAIL => Some(CeltError::AllocationFailed),
        _ => Some(CeltError::Internal),
    }
}
