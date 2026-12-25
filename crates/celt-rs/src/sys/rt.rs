//! Small math shims used by the translated CELT code.
//!
//! The original C sources call `sqrt`, `cos`, etc. from libm.  These helpers
//! route those operations to Rust `f64`/`i32` methods.

use core::ffi::c_int;

#[inline]
pub fn abs(value: c_int) -> c_int {
    value.wrapping_abs()
}

#[inline]
pub fn sqrt(value: f64) -> f64 {
    value.sqrt()
}

#[inline]
pub fn floor(value: f64) -> f64 {
    value.floor()
}

#[inline]
pub fn cos(value: f64) -> f64 {
    value.cos()
}

#[inline]
pub fn sin(value: f64) -> f64 {
    value.sin()
}

#[inline]
pub fn exp(value: f64) -> f64 {
    value.exp()
}

#[inline]
pub fn log(value: f64) -> f64 {
    value.ln()
}

#[inline]
pub fn atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}
