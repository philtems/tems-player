//! Constants shared by the encoder and the decoder.
//!
//! These values are taken verbatim from Bonk 0.6 (`original/bonk.cc`).

/// Fixed point precision of the lattice predictor.
pub(crate) const LATTICE_SHIFT: u32 = 10;

/// Fixed point precision used between the predictor and the packed stream.
pub(crate) const SAMPLE_SHIFT: u32 = 4;

/// Fixed point one for lattice coefficients.
pub(crate) const LATTICE_FACTOR: i32 = 1 << LATTICE_SHIFT;

/// Fixed point one for audio samples.
pub(crate) const SAMPLE_FACTOR: i32 = 1 << SAMPLE_SHIFT;

/// Maximum predictor order supported by the format.
pub const MAX_TAP: usize = 2048;

/// Default lossy quantization level.
pub(crate) const BASE_QUANT: f64 = 0.6;

/// Bitrate variation factor used when the residual is Gaussian-like.
pub(crate) const RATE_VARIATION: f64 = 3.0;

const fn integer_sqrt(n: usize) -> i32 {
    let mut r = 0usize;
    while (r + 1) * (r + 1) <= n {
        r += 1;
    }
    r as i32
}

/// Per-tap quantization factors, `int(sqrt(i + 1))`.
pub(crate) const TAP_QUANT: [i32; MAX_TAP] = {
    let mut table = [0i32; MAX_TAP];
    let mut i = 0usize;
    while i < MAX_TAP {
        table[i] = integer_sqrt(i + 1);
        i += 1;
    }
    table
};

#[inline]
pub(crate) fn tap_quant(i: usize) -> i32 {
    TAP_QUANT[i]
}

/// Number of bits required to store `i` (`0` for `i == 0`).
#[inline]
pub(crate) fn bits_to_store(i: u32) -> u32 {
    if i == 0 {
        0
    } else {
        32 - i.leading_zeros()
    }
}

/// Arithmetic shift with the rounding convention used by Bonk.
#[inline]
pub(crate) fn shift_down(a: i32, b: u32) -> i32 {
    (a >> b) + i32::from(a < 0)
}

/// Rounded shift used by the middle/side transform.
#[inline]
pub(crate) fn shift(a: i32, b: u32) -> i32 {
    if b == 0 {
        a
    } else {
        (a.wrapping_add(1 << (b - 1))) >> b
    }
}

/// Divide with rounding half away from zero.
#[inline]
pub(crate) fn divide(a: i32, b: i32) -> i32 {
    debug_assert!(b > 0);
    if a < 0 {
        -(((-a).wrapping_add(b / 2)) / b)
    } else {
        (a.wrapping_add(b / 2)) / b
    }
}
