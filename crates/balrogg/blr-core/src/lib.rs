// SPDX-License-Identifier: GPL-3.0-only
//
// Copyright (C) 2026 Kamila Szewczyk and the balrogg authors.
//
// This file is part of a pure-Rust reimplementation of the balrogg
// recompressor. It is distributed under the GNU General Public License,
// version 3. See the COPYING file at the root of the repository.

//! Foundation crate for a pure-Rust balrogg implementation.
//!
//! balrogg recompresses already-encoded audio streams (Ogg Opus, Ogg Vorbis,
//! MP3) into a smaller lossless archive (`.blr`). This crate hosts the pieces
//! that are shared by every codec:
//!
//! * the range coder and its adaptive bit models ([`rc`]);
//! * the `.blr` container for Ogg archives ([`archive`]);
//! * the `.blr` container for MP3 archives ([`mp3`]);
//! * the two checksums used by the format ([`crc32c`], [`ogg_crc`]).
//!
//! The target is the archive format produced by balrogg **1.7**. The format
//! carries no forward/backward compatibility guarantee, so this crate pins
//! both the tables and the semantics of that release (see `rust/README.md`).
//!
//! The shared layer is complete; the codec crates build on it. Nothing here
//! is wired to the filesystem; the API works on byte slices.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod archive;
pub mod crc32c;
pub mod error;
pub mod mp3;
pub mod ogg_crc;
pub mod rc;

pub use archive::ReadAt;
pub use error::{Error, Result};
