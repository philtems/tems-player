//! Vinyl / cassette character effect from the `doux` project.
//!
//! The DSP source is `dsp/vinyl.dsp` from <https://github.com/sova-org/doux>
//! (AGPL-3.0-only), compiled with Faust 2.81.2. Only the generated Rust module
//! is vendored here so TeMS-Player does not need to pull the whole synthesizer
//! engine. `vinyl_dsp_gen.rs` is generated code: do not edit it by hand.

#![allow(clippy::all, warnings)]

use faust_types::*;

include!("vinyl_dsp_gen.rs");
