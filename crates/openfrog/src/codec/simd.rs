//! Small SIMD/union helpers used by the ported predictor core.
//!
//! The reference code uses 128-bit unions for scalar double/float vectors.
//! These helpers are safe Rust functions; the only unsafe operations are
//! bit-preserving reads from the initialized union fields below.

#[derive(Copy, Clone)]
#[repr(C)]
pub union __m128 {
    pub m128d_f64: [f64; 2],
    pub m128_f32: [f32; 4],
    pub m128_u64: [u64; 2],
    pub m128_u32: [u32; 4],
    pub m128_i32: [i32; 4],
    pub m128_u8: [u8; 16],
    pub ull: u64,
    pub ul: u64,
    pub ui: u32,
    pub i: i32,
    pub u64_0: u64,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub union __m128d {
    pub m128d_f64: [f64; 2],
    pub m128_u64: [u64; 2],
    pub m128_u32: [u32; 4],
    pub m128_i32: [i32; 4],
    pub ull: u64,
    pub ul: u64,
    pub ui: u32,
    pub i: i32,
    pub u64_0: u64,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub union __m128i {
    pub m128i_u64: [u64; 2],
}

#[inline]
fn f64x2(v: __m128d) -> [f64; 2] {
    // SAFETY: the active field of an initialized `__m128d` has the same size
    // and bit pattern as `m128d_f64`; callers only pass initialized values.
    unsafe { v.m128d_f64 }
}

#[inline]
fn u64x2(v: __m128d) -> [u64; 2] {
    // SAFETY: bit-preserving view of an initialized `__m128d`.
    unsafe { v.m128_u64 }
}

#[inline]
pub fn _mm_add_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    __m128d { m128d_f64: [a[0] + b[0], a[1] + b[1]] }
}

#[inline]
pub fn _mm_mul_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    __m128d { m128d_f64: [a[0] * b[0], a[1] * b[1]] }
}

#[inline]
pub fn _mm_unpacklo_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    __m128d { m128d_f64: [a[0], b[0]] }
}

#[inline]
pub fn _mm_unpackhi_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    __m128d { m128d_f64: [a[1], b[1]] }
}

#[inline]
pub fn _mm_and_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = u64x2(a);
    let b = u64x2(b);
    __m128d { m128_u64: [a[0] & b[0], a[1] & b[1]] }
}

#[inline]
pub fn _mm_andn_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = u64x2(a);
    let b = u64x2(b);
    __m128d { m128_u64: [(!a[0]) & b[0], (!a[1]) & b[1]] }
}

#[inline]
pub fn _mm_or_pd(a: __m128d, b: __m128d) -> __m128d {
    let a = u64x2(a);
    let b = u64x2(b);
    __m128d { m128_u64: [a[0] | b[0], a[1] | b[1]] }
}

#[inline]
pub fn _mm_cmpgt_sd(a: __m128d, b: __m128d) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    let mask = if a[0] > b[0] { !0u64 } else { 0 };
    __m128d {
        m128d_f64: [
            f64::from_bits(mask),
            a[1],
        ],
    }
}

#[inline]
pub fn _mm_shuffle_pd(a: __m128d, b: __m128d, imm: i32) -> __m128d {
    let a = f64x2(a);
    let b = f64x2(b);
    let lo = if (imm & 1) != 0 { a[1] } else { a[0] };
    let hi = if (imm & 2) != 0 { b[1] } else { b[0] };
    __m128d { m128d_f64: [lo, hi] }
}

#[inline]
pub fn _mm_setcsr(_x: u32) {}
