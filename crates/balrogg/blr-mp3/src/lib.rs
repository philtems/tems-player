// SPDX-License-Identifier: GPL-3.0-only

//! Pure-Rust MP3 support for balrogg 1.7 archives.
//!
//! MPEG audio frame headers, the tables needed to size Layer III frames,
//! stream scanning, the complete balrogg `z` fallback codec, and the direct
//! and symbolic walker engines are implemented.  Walker and `.z` streams
//! reproduce the C codec's output exactly for the bundled corpus, including
//! tagged streams and their ancillary/resync tails.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod header;
pub mod scan;
pub mod walk;
pub mod z;

pub use header::Header;
pub use scan::{
    run_cut, run_fwd, run_inv, scan_run, segments, sniff, FrameRun, MAX_FREE, MIN_RUN, SEG_RAW,
    SEG_RUN, SEG_STORED,
};
