//! Pure-Rust port of the OptimFROG decoder and predictor core.
//!
//! `generated` is the mechanical low-level port with thin boundary shims,
//! `safe_ops` holds safe implementations of predictor leaf operations and
//! state initialisers, `fast_ops` contains the checked SSE2/AVX2 hot kernels,
//! `simd` isolates the small union-based vector helpers, and `util` holds safe
//! scalar helpers.

mod fast_ops;
mod generated;
mod safe_ops;
mod simd;
mod util;

pub(crate) use generated::*;
pub(crate) use simd::*;
pub(crate) use util::ofr_cvtsd2si32;
