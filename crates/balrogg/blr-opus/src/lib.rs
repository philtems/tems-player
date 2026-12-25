// SPDX-License-Identifier: GPL-3.0-only

//! Pure-Rust Opus support for balrogg 1.7 archives.
//!
//! The libopus entropy coder (`ec_dec` / `ec_enc`), the Laplace model, the
//! hook/trace layer, and the CELT, SILK and hybrid decoders are ported and
//! validated byte-for-byte against the C implementation. Every configuration
//! in the balrogg 1.7 table is modelled; archives recompress byte-identically
//! and the unpacker expands the C archives.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod celt;
pub mod ec;
pub mod hooks;
pub mod laplace;
pub mod model;
pub mod opus;
pub mod silk;
pub mod trace;
