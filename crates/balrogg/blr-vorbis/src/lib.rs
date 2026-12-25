// SPDX-License-Identifier: GPL-3.0-only

//! Pure-Rust Ogg Vorbis support for balrogg 1.7 archives.
//!
//! This crate ports the C implementation in `src/vorbis`: the adaptive field
//! model and context mixer, the Ogg page and page-header model, the setup,
//! comment and identification codecs, the audio codecs for effort levels 0,
//! 1 and 3, and the `.blr` packer/unpacker for configuration 112.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod audio;
pub mod cm;
pub mod codebook;
pub mod comment;
pub mod comment_codec;
pub mod config;
pub mod dict;
pub mod floor;
pub mod io;
pub mod mapping;
pub mod model;
pub mod ogg;
pub mod pack;
pub mod residue;
pub mod setup;
pub mod setup_codec;
pub mod tier;
pub mod unpack;
