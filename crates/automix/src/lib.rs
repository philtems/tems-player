//! Vendored subset of `automix` 2.0.1.
//!
//! Pure-DSP BPM/key/energy/loudness analysis and smart crossfade point
//! selection.  The `Deck`/`Crossfader` playback engine is intentionally omitted
//! so this crate has no dependency on the native RubberBand library.
//!
//! Source: automix 2.0.1 (GPL-3.0-only).  See LICENSE in this directory.

pub mod dsp;
pub mod music_theory;
pub mod types;

pub mod analyzer;
pub mod matcher;

pub use analyzer::Analyzer;
pub use matcher::TransitionPointFinder;
pub use types::{
    AudioBuffer, CrossfadeParameters, CurveType, Error, RampPoint, Result, SmartCrossfadeAnalysis,
    SmartMixSearchMode, TrackFeatures,
};
