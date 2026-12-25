//! Small pure-Rust utility routines used by the ported codec core.

#![forbid(unsafe_code)]

/// Round a `double` to signed 32-bit using x86 `cvtsd2si` semantics:
/// round-to-nearest-even and `INT32_MIN` (the x86 indefinite value) for NaN,
/// infinity, or out-of-range inputs.
#[inline]
pub(crate) fn ofr_cvtsd2si32(x: f64) -> i32 {
    if !x.is_finite() {
        return i32::MIN;
    }
    let rounded = x.round_ties_even();
    if rounded < i32::MIN as f64 || rounded > i32::MAX as f64 {
        i32::MIN
    } else {
        rounded as i32
    }
}
