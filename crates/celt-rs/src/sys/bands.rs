// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::entcode::{ec_tell_frac};
use crate::sys::entenc::{ec_encode, ec_enc_bit_logp, ec_enc_uint, ec_enc_bits};
use crate::sys::entdec::{ec_decode, ec_dec_update, ec_dec_bit_logp, ec_dec_uint, ec_dec_bits};
use crate::sys::vq::{alg_quant, alg_unquant, renormalise_vector, stereo_itheta};
use crate::sys::mathops::{isqrt32};
pub use crate::sys::types::{CELTMode, PulseCache, mdct_lookup, kiss_fft_state, kiss_twiddle_cpx, ec_ctx};
pub type __int16_t = i16;
pub type __int32_t = i32;
pub type __uint32_t = u32;
pub type int16_t = __int16_t;
pub type int32_t = __int32_t;
pub type uint32_t = __uint32_t;
pub type celt_int16 = int16_t;
pub type celt_int32 = int32_t;
pub type celt_uint32 = uint32_t;
pub type celt_word16 = ::core::ffi::c_float;
pub type celt_word32 = ::core::ffi::c_float;
pub type celt_sig = ::core::ffi::c_float;
pub type celt_norm = ::core::ffi::c_float;
pub type celt_ener = ::core::ffi::c_float;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
pub const Q15ONE: ::core::ffi::c_float = 1.0f32;
pub const NORM_SCALING: ::core::ffi::c_float = 1.0f32;
pub const EPSILON: ::core::ffi::c_float = 1e-15f32;
pub const BITRES: ::core::ffi::c_int = 3 as ::core::ffi::c_int;
pub const LOG_MAX_PSEUDO: ::core::ffi::c_int = 6 as ::core::ffi::c_int;
pub const QTHETA_OFFSET: ::core::ffi::c_int = 4 as ::core::ffi::c_int;
pub const QTHETA_OFFSET_TWOPHASE: ::core::ffi::c_int = 16 as ::core::ffi::c_int;
#[inline]
fn get_pulses(mut i: ::core::ffi::c_int) -> ::core::ffi::c_int {
    return if i < 8 as ::core::ffi::c_int {
        i
    } else {
        8 as ::core::ffi::c_int + (i & 7 as ::core::ffi::c_int)
            << (i >> 3 as ::core::ffi::c_int) - 1 as ::core::ffi::c_int
    };
}
#[inline]
fn bits2pulses(
    m: &CELTMode,
    band: ::core::ffi::c_int,
    mut LM: ::core::ffi::c_int,
    mut bits: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut lo: ::core::ffi::c_int = 0;
    let mut hi: ::core::ffi::c_int = 0;
    LM += 1;
    let cache_start = m.cache.index[(LM * m.nbEBands + band) as usize] as ::core::ffi::c_int
        as usize;
    let cache: &[u8] = &m.cache.bits[cache_start..];
    lo = 0 as ::core::ffi::c_int;
    hi = cache[0 as ::core::ffi::c_int as usize] as ::core::ffi::c_int;
    bits -= 1;
    i = 0 as ::core::ffi::c_int;
    while i < LOG_MAX_PSEUDO {
        let mut mid: ::core::ffi::c_int = lo + hi + 1 as ::core::ffi::c_int
            >> 1 as ::core::ffi::c_int;
        if cache[mid as usize] as ::core::ffi::c_int >= bits {
            hi = mid;
        } else {
            lo = mid;
        }
        i += 1;
    }
    if bits
        - (if lo == 0 as ::core::ffi::c_int {
            -(1 as ::core::ffi::c_int)
        } else {
            cache[lo as usize] as ::core::ffi::c_int
        }) <= cache[hi as usize] as ::core::ffi::c_int - bits
    {
        return lo
    } else {
        return hi
    };
}
#[inline]
fn pulses2bits(
    m: &CELTMode,
    band: ::core::ffi::c_int,
    mut LM: ::core::ffi::c_int,
    pulses: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    LM += 1;
    let cache_start = m.cache.index[(LM * m.nbEBands + band) as usize] as ::core::ffi::c_int
        as usize;
    let cache: &[u8] = &m.cache.bits[cache_start..];
    return if pulses == 0 as ::core::ffi::c_int {
        0 as ::core::ffi::c_int
    } else {
        cache[pulses as usize] as ::core::ffi::c_int + 1 as ::core::ffi::c_int
    };
}
pub fn lcg_rand(mut seed: celt_uint32) -> celt_uint32 {
    return (1664525 as celt_uint32)
        .wrapping_mul(seed)
        .wrapping_add(1013904223 as celt_uint32);
}
fn bitexact_cos(mut x: celt_int16) -> celt_int16 {
    let mut tmp: celt_int32 = 0;
    let mut x2: celt_int16 = 0;
    tmp = 4096 as celt_int32 + x as celt_int32 * x as celt_int32
        >> 13 as ::core::ffi::c_int;
    if tmp > 32767 as celt_int32 {
        tmp = 32767 as ::core::ffi::c_int as celt_int32;
    }
    x2 = tmp as celt_int16;
    x2 = (32767 as celt_int32 - x2 as celt_int32
        + (16384 as celt_int32
            + x2 as celt_int32
                * (-(7651 as celt_int32)
                    + (16384 as celt_int32
                        + x2 as celt_int32
                            * (8277 as celt_int32
                                + (16384 as celt_int32
                                    + -(626 as ::core::ffi::c_int) as celt_int16 as celt_int32
                                        * x2 as celt_int32 >> 15 as ::core::ffi::c_int))
                                as celt_int16 as celt_int32 >> 15 as ::core::ffi::c_int))
                    as celt_int16 as celt_int32 >> 15 as ::core::ffi::c_int))
        as celt_int16;
    if x2 as ::core::ffi::c_int > 32766 as ::core::ffi::c_int {
        x2 = 32766 as celt_int16;
    }
    return (1 as ::core::ffi::c_int + x2 as ::core::ffi::c_int) as celt_int16;
}
fn bitexact_log2tan(
    mut isin: ::core::ffi::c_int,
    mut icos: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut lc: ::core::ffi::c_int = 0;
    let mut ls: ::core::ffi::c_int = 0;
    lc = EC_CLZ0 - (icos as ::core::ffi::c_uint).leading_zeros() as i32;
    ls = EC_CLZ0 - (isin as ::core::ffi::c_uint).leading_zeros() as i32;
    icos <<= 15 as ::core::ffi::c_int - lc;
    isin <<= 15 as ::core::ffi::c_int - ls;
    return (ls - lc << 11 as ::core::ffi::c_int)
        + (16384 as ::core::ffi::c_int
            + isin as celt_int16 as ::core::ffi::c_int
                * ((16384 as celt_int32
                    + isin as celt_int16 as celt_int32
                        * -(2597 as ::core::ffi::c_int) as celt_int16 as celt_int32
                    >> 15 as ::core::ffi::c_int) + 7932 as celt_int32) as celt_int16
                    as ::core::ffi::c_int >> 15 as ::core::ffi::c_int)
        - (16384 as ::core::ffi::c_int
            + icos as celt_int16 as ::core::ffi::c_int
                * ((16384 as celt_int32
                    + icos as celt_int16 as celt_int32
                        * -(2597 as ::core::ffi::c_int) as celt_int16 as celt_int32
                    >> 15 as ::core::ffi::c_int) + 7932 as celt_int32) as celt_int16
                    as ::core::ffi::c_int >> 15 as ::core::ffi::c_int);
}
pub fn compute_band_energies(
    m: &CELTMode,
    X: &[f32],
    bands: &mut [f32],
    end: ::core::ffi::c_int,
    _C: ::core::ffi::c_int,
    M: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    let eBands = &m.eBands;
    let C: ::core::ffi::c_int = _C;
    N = M * m.shortMdctSize;
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < end {
            let mut j: ::core::ffi::c_int = 0;
            let mut sum: celt_word32 = 1e-27f32;
            j = M * eBands[i as usize] as ::core::ffi::c_int;
            while j
                < M
                    * eBands[(i + 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_int
            {
                sum
                    += (X[(j + c * N) as usize]
                        * X[(j + c * N) as usize]) as ::core::ffi::c_float;
                j += 1;
            }
            bands[(i + c * m.nbEBands) as usize] = crate::sys::rt::sqrt(
                sum as ::core::ffi::c_double,
            ) as ::core::ffi::c_float as celt_ener;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
pub fn normalise_bands(
    m: &CELTMode,
    freq: &[f32],
    X: &mut [f32],
    bands: &[f32],
    end: ::core::ffi::c_int,
    _C: ::core::ffi::c_int,
    M: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    let eBands = &m.eBands;
    let C: ::core::ffi::c_int = _C;
    N = M * m.shortMdctSize;
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < end {
            let mut j: ::core::ffi::c_int = 0;
            let mut g: celt_word16 = 1.0f32
                / (1e-27f32
                    + bands[(i + c * m.nbEBands) as usize] as celt_word16);
            j = M * eBands[i as usize] as ::core::ffi::c_int;
            while j
                < M
                    * eBands[(i + 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_int
            {
                X[(j + c * N) as usize] = (freq[(j + c * N) as usize]
                    as celt_word16 * g) as celt_norm;
                j += 1;
            }
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
pub fn denormalise_bands(
    m: &CELTMode,
    X: &[f32],
    freq: &mut [f32],
    bands: &[f32],
    end: ::core::ffi::c_int,
    _C: ::core::ffi::c_int,
    M: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    let eBands = &m.eBands;
    let C: ::core::ffi::c_int = _C;
    N = M * m.shortMdctSize;
    c = 0 as ::core::ffi::c_int;
    loop {
        let base = (c * N) as usize;
        i = 0 as ::core::ffi::c_int;
        while i < end {
            let mut j: ::core::ffi::c_int = 0;
            let mut band_end: ::core::ffi::c_int = 0;
            let mut g: celt_word32 = bands[(i + c * m.nbEBands) as usize]
                as celt_word32;
            j = M * eBands[i as usize] as ::core::ffi::c_int;
            band_end = M
                * eBands[(i + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int;
            loop {
                freq[(base + j as usize) as usize] = (X[(base + j as usize) as usize] * g)
                    as celt_sig;
                j += 1;
                if !(j < band_end) {
                    break;
                }
            }
            i += 1;
        }
        i = M * eBands[end as usize] as ::core::ffi::c_int;
        while i < N {
            freq[(base + i as usize) as usize] = 0 as ::core::ffi::c_int as celt_sig;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
pub fn anti_collapse(
    m: &CELTMode,
    _X: &mut [f32],
    collapse_masks: &[u8],
    LM: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
    CC: ::core::ffi::c_int,
    size: ::core::ffi::c_int,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    logE: &mut [f32],
    prev1logE: &[f32],
    prev2logE: &[f32],
    pulses: &[i32],
    mut seed: celt_uint32,
) {
    let mut c: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut k: ::core::ffi::c_int = 0;
    i = start;
    while i < end {
        let mut N0: ::core::ffi::c_int = 0;
        let mut thresh: celt_word16 = 0.;
        let mut sqrt_1: celt_word16 = 0.;
        let mut depth: ::core::ffi::c_int = 0;
        N0 = m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int
            - m.eBands[i as usize] as ::core::ffi::c_int;
        depth = (1 as ::core::ffi::c_int + pulses[i as usize])
            / ((m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int
                - m.eBands[i as usize] as ::core::ffi::c_int) << LM);
        thresh = (0.5f32
            * crate::sys::rt::exp(
                0.6931471805599453094f64
                    * (-0.125f32 * depth as ::core::ffi::c_float)
                        as ::core::ffi::c_double,
            ) as ::core::ffi::c_float) as celt_word16;
        sqrt_1 = (1.0f32
            / crate::sys::rt::sqrt((N0 << LM) as ::core::ffi::c_double) as ::core::ffi::c_float)
            as celt_word16;
        c = 0 as ::core::ffi::c_int;
        loop {
            let mut prev1: celt_word16 = 0.;
            let mut prev2: celt_word16 = 0.;
            let mut Ediff: celt_word16 = 0.;
            let mut r: celt_word16 = 0.;
            let mut renormalize: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
            prev1 = prev1logE[(c * m.nbEBands + i) as usize];
            prev2 = prev2logE[(c * m.nbEBands + i) as usize];
            if C < CC {
                prev1 = if prev1 > prev1logE[(m.nbEBands + i) as usize] {
                    prev1
                } else {
                    prev1logE[(m.nbEBands + i) as usize]
                };
                prev2 = if prev2 > prev2logE[(m.nbEBands + i) as usize] {
                    prev2
                } else {
                    prev2logE[(m.nbEBands + i) as usize]
                };
            }
            Ediff = logE[(c * m.nbEBands + i) as usize]
                - (if prev1 < prev2 { prev1 } else { prev2 });
            Ediff = if 0 as ::core::ffi::c_int as celt_word16 > Ediff {
                0 as ::core::ffi::c_int as celt_word16
            } else {
                Ediff
            };
            r = (2.0f32
                * crate::sys::rt::exp(0.6931471805599453094f64 * -Ediff as ::core::ffi::c_double)
                    as ::core::ffi::c_float) as celt_word16;
            if LM == 3 as ::core::ffi::c_int {
                r *= 1.41421356f32;
            }
            r = if thresh < r { thresh } else { r };
            r = r * sqrt_1;
            let x_start = (c * size
                + ((m.eBands[i as usize] as ::core::ffi::c_int) << LM)) as usize;
            k = 0 as ::core::ffi::c_int;
            while k < (1 as ::core::ffi::c_int) << LM {
                if collapse_masks[(i * C + c) as usize] as ::core::ffi::c_int
                    & (1 as ::core::ffi::c_int) << k == 0
                {
                    j = 0 as ::core::ffi::c_int;
                    while j < N0 {
                        seed = lcg_rand(seed);
                        _X[x_start + ((j << LM) + k) as usize] = (if seed
                            & 0x8000 as celt_uint32 != 0
                        {
                            r
                        } else {
                            -r
                        }) as celt_norm;
                        j += 1;
                    }
                    renormalize = 1 as ::core::ffi::c_int;
                }
                k += 1;
            }
            if renormalize != 0 {
                let x_len = (N0 << LM) as usize;
                renormalise_vector(&mut _X[x_start..x_start + x_len], N0 << LM, Q15ONE);
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
        i += 1;
    }
}
fn intensity_stereo(
    m: &CELTMode,
    X: &mut [f32],
    Y: &[f32],
    bank: &[f32],
    bandID: ::core::ffi::c_int,
    N: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = bandID;
    let mut j: ::core::ffi::c_int = 0;
    let mut a1: celt_word16 = 0.;
    let mut a2: celt_word16 = 0.;
    let mut left: celt_word16 = 0.;
    let mut right: celt_word16 = 0.;
    let mut norm: celt_word16 = 0.;
    left = bank[i as usize] as celt_word16;
    right = bank[(i + m.nbEBands) as usize] as celt_word16;
    norm = (EPSILON
        + crate::sys::rt::sqrt((1e-15f32 + left * left + right * right) as ::core::ffi::c_double)
            as ::core::ffi::c_float) as celt_word16;
    a1 = left / norm;
    a2 = right / norm;
    j = 0 as ::core::ffi::c_int;
    while j < N {
        let mut r: celt_norm = 0.;
        let mut l: celt_norm = 0.;
        l = X[j as usize];
        r = Y[j as usize];
        X[j as usize] = a1 as celt_norm * l + a2 as celt_norm * r;
        j += 1;
    }
}
fn stereo_split(
    X: &mut [f32],
    Y: &mut [f32],
    N: ::core::ffi::c_int,
) {
    let mut j: ::core::ffi::c_int = 0;
    j = 0 as ::core::ffi::c_int;
    while j < N {
        let mut r: celt_norm = 0.;
        let mut l: celt_norm = 0.;
        l = 0.70710678f32 * X[j as usize];
        r = 0.70710678f32 * Y[j as usize];
        X[j as usize] = l + r;
        Y[j as usize] = r - l;
        j += 1;
    }
}
fn stereo_merge(
    X: &mut [f32],
    Y: &mut [f32],
    mid: celt_word16,
    N: ::core::ffi::c_int,
) {
    let mut j: ::core::ffi::c_int = 0;
    let mut xp: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    let mut side: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    let mut El: celt_word32 = 0.;
    let mut Er: celt_word32 = 0.;
    let mut mid2: celt_word16 = 0.;
    let mut t: celt_word32 = 0.;
    let mut lgain: celt_word32 = 0.;
    let mut rgain: celt_word32 = 0.;
    j = 0 as ::core::ffi::c_int;
    while j < N {
        xp = xp + X[j as usize] * Y[j as usize];
        side = side + Y[j as usize] * Y[j as usize];
        j += 1;
    }
    xp = mid as celt_word32 * xp;
    mid2 = mid;
    El = mid2 * mid2 + side - 2 as ::core::ffi::c_int as celt_word32 * xp;
    Er = mid2 * mid2 + side + 2 as ::core::ffi::c_int as celt_word32 * xp;
    if Er < 6e-4f32 || El < 6e-4f32 {
        j = 0 as ::core::ffi::c_int;
        while j < N {
            Y[j as usize] = X[j as usize];
            j += 1;
        }
        return;
    }
    t = El;
    lgain = (1.0f32 / crate::sys::rt::sqrt(t as ::core::ffi::c_double) as ::core::ffi::c_float)
        as celt_word32;
    t = Er;
    rgain = (1.0f32 / crate::sys::rt::sqrt(t as ::core::ffi::c_double) as ::core::ffi::c_float)
        as celt_word32;
    j = 0 as ::core::ffi::c_int;
    while j < N {
        let mut r: celt_norm = 0.;
        let mut l: celt_norm = 0.;
        l = mid as celt_norm * X[j as usize];
        r = Y[j as usize];
        X[j as usize] = (lgain * (l - r)) as celt_norm;
        Y[j as usize] = (rgain * (l + r)) as celt_norm;
        j += 1;
    }
}
pub fn spreading_decision(
    m: &CELTMode,
    X: &mut [f32],
    average: &mut ::core::ffi::c_int,
    last_decision: ::core::ffi::c_int,
    hf_average: &mut ::core::ffi::c_int,
    tapset_decision: &mut ::core::ffi::c_int,
    update_hf: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    _C: ::core::ffi::c_int,
    M: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut N0: ::core::ffi::c_int = 0;
    let mut sum: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut nbBands: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let C: ::core::ffi::c_int = _C;
    let eBands = &m.eBands;
    let mut decision: ::core::ffi::c_int = 0;
    let mut hf_sum: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    N0 = M * m.shortMdctSize;
    if M
        * (eBands[end as usize] as ::core::ffi::c_int
            - eBands[(end - 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int) <= 8 as ::core::ffi::c_int
    {
        return SPREAD_NONE;
    }
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < end {
            let mut j: ::core::ffi::c_int = 0;
            let mut N: ::core::ffi::c_int = 0;
            let mut tmp: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
            let mut tcount: [::core::ffi::c_int; 3] = [0 as ::core::ffi::c_int; 3];
            let x_base = (M * eBands[i as usize] as ::core::ffi::c_int + c * N0) as usize;
            N = M
                * (eBands[(i + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int
                    - eBands[i as usize] as ::core::ffi::c_int);
            if !(N <= 8 as ::core::ffi::c_int) {
                j = 0 as ::core::ffi::c_int;
                while j < N {
                    let mut x2N: celt_word32 = 0.;
                    x2N = X[(x_base + j as usize) as usize]
                        * X[(x_base + j as usize) as usize]
                        * N as celt_word32;
                    if x2N < 0.25f32 {
                        tcount[0 as ::core::ffi::c_int as usize] += 1;
                    }
                    if x2N < 0.0625f32 {
                        tcount[1 as ::core::ffi::c_int as usize] += 1;
                    }
                    if x2N < 0.015625f32 {
                        tcount[2 as ::core::ffi::c_int as usize] += 1;
                    }
                    j += 1;
                }
                if i > m.nbEBands - 4 as ::core::ffi::c_int {
                    hf_sum
                        += 32 as ::core::ffi::c_int
                            * (tcount[1 as ::core::ffi::c_int as usize]
                                + tcount[0 as ::core::ffi::c_int as usize]) / N;
                }
                tmp = (2 as ::core::ffi::c_int * tcount[2 as ::core::ffi::c_int as usize]
                    >= N) as ::core::ffi::c_int
                    + (2 as ::core::ffi::c_int * tcount[1 as ::core::ffi::c_int as usize]
                        >= N) as ::core::ffi::c_int
                    + (2 as ::core::ffi::c_int * tcount[0 as ::core::ffi::c_int as usize]
                        >= N) as ::core::ffi::c_int;
                sum += tmp * 256 as ::core::ffi::c_int;
                nbBands += 1;
            }
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    if update_hf != 0 {
        if hf_sum != 0 {
            hf_sum /= C * (4 as ::core::ffi::c_int - m.nbEBands + end);
        }
        *hf_average = *hf_average + hf_sum >> 1 as ::core::ffi::c_int;
        hf_sum = *hf_average;
        if *tapset_decision == 2 as ::core::ffi::c_int {
            hf_sum += 4 as ::core::ffi::c_int;
        } else if *tapset_decision == 0 as ::core::ffi::c_int {
            hf_sum -= 4 as ::core::ffi::c_int;
        }
        if hf_sum > 22 as ::core::ffi::c_int {
            *tapset_decision = 2 as ::core::ffi::c_int;
        } else if hf_sum > 18 as ::core::ffi::c_int {
            *tapset_decision = 1 as ::core::ffi::c_int;
        } else {
            *tapset_decision = 0 as ::core::ffi::c_int;
        }
    }
    sum /= nbBands;
    sum = sum + *average >> 1 as ::core::ffi::c_int;
    *average = sum;
    sum = 3 as ::core::ffi::c_int * sum
        + ((3 as ::core::ffi::c_int - last_decision << 7 as ::core::ffi::c_int)
            + 64 as ::core::ffi::c_int) + 2 as ::core::ffi::c_int
        >> 2 as ::core::ffi::c_int;
    if sum < 80 as ::core::ffi::c_int {
        decision = SPREAD_AGGRESSIVE;
    } else if sum < 256 as ::core::ffi::c_int {
        decision = SPREAD_NORMAL;
    } else if sum < 384 as ::core::ffi::c_int {
        decision = SPREAD_LIGHT;
    } else {
        decision = SPREAD_NONE;
    }
    return decision;
}
static ordery_table: [::core::ffi::c_int; 30] = [
    1 as ::core::ffi::c_int,
    0 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    0 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    1 as ::core::ffi::c_int,
    7 as ::core::ffi::c_int,
    0 as ::core::ffi::c_int,
    4 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    6 as ::core::ffi::c_int,
    1 as ::core::ffi::c_int,
    5 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    15 as ::core::ffi::c_int,
    0 as ::core::ffi::c_int,
    8 as ::core::ffi::c_int,
    7 as ::core::ffi::c_int,
    12 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    11 as ::core::ffi::c_int,
    4 as ::core::ffi::c_int,
    14 as ::core::ffi::c_int,
    1 as ::core::ffi::c_int,
    9 as ::core::ffi::c_int,
    6 as ::core::ffi::c_int,
    13 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    10 as ::core::ffi::c_int,
    5 as ::core::ffi::c_int,
];
fn deinterleave_hadamard(
    X: &mut [f32],
    N0: ::core::ffi::c_int,
    stride: ::core::ffi::c_int,
    hadamard: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    N = N0 * stride;
    let mut tmp: Vec<celt_norm> = vec![0.; N as usize];
    if hadamard != 0 {
        i = 0 as ::core::ffi::c_int;
        while i < stride {
            j = 0 as ::core::ffi::c_int;
            while j < N0 {
                let ord = ordery_table[(stride - 2 + i) as usize];
                tmp[(ord * N0 + j) as usize] = X[(j * stride + i) as usize];
                j += 1;
            }
            i += 1;
        }
    } else {
        i = 0 as ::core::ffi::c_int;
        while i < stride {
            j = 0 as ::core::ffi::c_int;
            while j < N0 {
                tmp[(i * N0 + j) as usize] = X[(j * stride + i) as usize];
                j += 1;
            }
            i += 1;
        }
    }
    j = 0 as ::core::ffi::c_int;
    while j < N {
        X[j as usize] = tmp[j as usize];
        j += 1;
    }
}
fn interleave_hadamard(
    X: &mut [f32],
    N0: ::core::ffi::c_int,
    stride: ::core::ffi::c_int,
    hadamard: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    N = N0 * stride;
    let mut tmp: Vec<celt_norm> = vec![0.; N as usize];
    if hadamard != 0 {
        i = 0 as ::core::ffi::c_int;
        while i < stride {
            j = 0 as ::core::ffi::c_int;
            while j < N0 {
                let ord = ordery_table[(stride - 2 + i) as usize];
                tmp[(j * stride + i) as usize] = X[(ord * N0 + j) as usize];
                j += 1;
            }
            i += 1;
        }
    } else {
        i = 0 as ::core::ffi::c_int;
        while i < stride {
            j = 0 as ::core::ffi::c_int;
            while j < N0 {
                tmp[(j * stride + i) as usize] = X[(i * N0 + j) as usize];
                j += 1;
            }
            i += 1;
        }
    }
    j = 0 as ::core::ffi::c_int;
    while j < N {
        X[j as usize] = tmp[j as usize];
        j += 1;
    }
}
pub fn haar1(
    X: &mut [f32],
    mut N0: ::core::ffi::c_int,
    stride: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    N0 >>= 1 as ::core::ffi::c_int;
    i = 0 as ::core::ffi::c_int;
    while i < stride {
        j = 0 as ::core::ffi::c_int;
        while j < N0 {
            let mut tmp1: celt_norm = 0.;
            let mut tmp2: celt_norm = 0.;
            tmp1 = 0.70710678f32
                * X[(stride * 2 as ::core::ffi::c_int * j + i) as usize];
            tmp2 = 0.70710678f32
                * X[(stride * (2 as ::core::ffi::c_int * j + 1 as ::core::ffi::c_int)
                    + i) as usize];
            X[(stride * 2 as ::core::ffi::c_int * j + i) as usize] = tmp1 + tmp2;
            X[(stride * (2 as ::core::ffi::c_int * j + 1 as ::core::ffi::c_int)
                + i) as usize] = tmp1 - tmp2;
            j += 1;
        }
        i += 1;
    }
}
fn compute_qn(
    mut N: ::core::ffi::c_int,
    mut b: ::core::ffi::c_int,
    mut offset: ::core::ffi::c_int,
    mut pulse_cap: ::core::ffi::c_int,
    mut stereo: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    static exp2_table8: [celt_int16; 8] = [
        16384 as ::core::ffi::c_int as celt_int16,
        17866 as ::core::ffi::c_int as celt_int16,
        19483 as ::core::ffi::c_int as celt_int16,
        21247 as ::core::ffi::c_int as celt_int16,
        23170 as ::core::ffi::c_int as celt_int16,
        25267 as ::core::ffi::c_int as celt_int16,
        27554 as ::core::ffi::c_int as celt_int16,
        30048 as ::core::ffi::c_int as celt_int16,
    ];
    let mut qn: ::core::ffi::c_int = 0;
    let mut qb: ::core::ffi::c_int = 0;
    let mut N2: ::core::ffi::c_int = 2 as ::core::ffi::c_int * N
        - 1 as ::core::ffi::c_int;
    if stereo != 0 && N == 2 as ::core::ffi::c_int {
        N2 -= 1;
    }
    qb = if b - pulse_cap - ((4 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int)
        < (b + N2 * offset) / N2
    {
        b - pulse_cap - ((4 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int)
    } else {
        (b + N2 * offset) / N2
    };
    qb = if ((8 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int) < qb {
        (8 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int
    } else {
        qb
    };
    if qb < (1 as ::core::ffi::c_int) << BITRES >> 1 as ::core::ffi::c_int {
        qn = 1 as ::core::ffi::c_int;
    } else {
        qn = exp2_table8[(qb & 0x7 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
            >> 14 as ::core::ffi::c_int - (qb >> BITRES);
        qn = (qn + 1 as ::core::ffi::c_int >> 1 as ::core::ffi::c_int)
            << 1 as ::core::ffi::c_int;
    }
    return qn;
}
fn quant_band(
    encode: ::core::ffi::c_int,
    m: &CELTMode,
    i: ::core::ffi::c_int,
    X: &mut [f32],
    mut Y: Option<&mut [f32]>,
    mut N: ::core::ffi::c_int,
    mut b: ::core::ffi::c_int,
    spread: ::core::ffi::c_int,
    mut B: ::core::ffi::c_int,
    intensity: ::core::ffi::c_int,
    mut tf_change: ::core::ffi::c_int,
    lowband: Option<&[f32]>,
    resynth: ::core::ffi::c_int,
    ec: &mut ec_ctx,
    remaining_bits: &mut celt_int32,
    mut LM: ::core::ffi::c_int,
    mut lowband_out: Option<&mut [f32]>,
    bandE: Option<&[f32]>,
    mut level: ::core::ffi::c_int,
    seed: &mut celt_uint32,
    gain: celt_word16,
    mut fill: ::core::ffi::c_int,
) -> ::core::ffi::c_uint {
    let mut q: ::core::ffi::c_int = 0;
    let mut curr_bits: ::core::ffi::c_int = 0;
    let mut stereo: ::core::ffi::c_int = 0;
    let mut split: ::core::ffi::c_int = 0;
    let mut imid: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut iside: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut N0: ::core::ffi::c_int = N;
    let mut N_B: ::core::ffi::c_int = N;
    let mut N_B0: ::core::ffi::c_int = 0;
    let mut B0: ::core::ffi::c_int = B;
    let mut time_divide: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut recombine: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut inv: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut mid: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
    let mut side: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
    let mut longBlocks: ::core::ffi::c_int = 0;
    let mut cm: ::core::ffi::c_uint = 0 as ::core::ffi::c_uint;
    longBlocks = (B0 == 1 as ::core::ffi::c_int) as ::core::ffi::c_int;
    N_B /= B;
    N_B0 = N_B;
    stereo = (Y.is_some()) as ::core::ffi::c_int;
    split = stereo;
    if N == 1 as ::core::ffi::c_int {
        let mut c: ::core::ffi::c_int = 0;
        c = 0 as ::core::ffi::c_int;
        loop {
            let mut sign: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
            if *remaining_bits >= (1 as celt_int32) << BITRES {
                if encode != 0 {
                    let x0 = if c == 0 {
                        X[0]
                    } else {
                        Y.as_deref().unwrap()[0]
                    };
                    sign = (x0 < 0 as ::core::ffi::c_int as celt_norm) as ::core::ffi::c_int;
                    ec_enc_bits(ec, sign as celt_uint32, 1 as ::core::ffi::c_uint);
                } else {
                    sign = ec_dec_bits(ec, 1 as ::core::ffi::c_uint) as ::core::ffi::c_int;
                }
                *remaining_bits = (*remaining_bits as ::core::ffi::c_int
                    - ((1 as ::core::ffi::c_int) << BITRES)) as celt_int32;
                b -= (1 as ::core::ffi::c_int) << BITRES;
            }
            if resynth != 0 {
                let v = (if sign != 0 {
                    -NORM_SCALING
                } else {
                    NORM_SCALING
                }) as celt_norm;
                if c == 0 {
                    X[0] = v;
                } else {
                    Y.as_deref_mut().unwrap()[0] = v;
                }
            }
            c += 1;
            if !(c < 1 as ::core::ffi::c_int + stereo) {
                break;
            }
        }
        if let Some(lo) = lowband_out.as_deref_mut() {
            lo[0] = X[0];
        }
        return 1 as ::core::ffi::c_uint;
    }
    let mut lowband_scratch: Option<Vec<f32>> = None;
    if stereo == 0 && level == 0 as ::core::ffi::c_int {
        let mut k: ::core::ffi::c_int = 0;
        if tf_change > 0 as ::core::ffi::c_int {
            recombine = tf_change;
        }
        if lowband.is_some()
            && (recombine != 0
                || N_B & 1 as ::core::ffi::c_int == 0 as ::core::ffi::c_int
                    && tf_change < 0 as ::core::ffi::c_int
                || B0 > 1 as ::core::ffi::c_int)
        {
            let lb = lowband.unwrap();
            let mut tmp: Vec<f32> = vec![0.; N as usize];
            let mut j: ::core::ffi::c_int = 0;
            j = 0 as ::core::ffi::c_int;
            while j < N {
                tmp[j as usize] = lb[j as usize];
                j += 1;
            }
            lowband_scratch = Some(tmp);
        }
        static bit_interleave_table: [::core::ffi::c_uchar; 16] = [
            0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            1 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            1 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            1 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ];
        k = 0 as ::core::ffi::c_int;
        while k < recombine {
            if encode != 0 {
                haar1(X, N >> k, (1 as ::core::ffi::c_int) << k);
            }
            if let Some(s) = lowband_scratch.as_mut() {
                haar1(s, N >> k, (1 as ::core::ffi::c_int) << k);
            }
            fill = bit_interleave_table[(fill & 0xf as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int
                | (bit_interleave_table[(fill >> 4 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int) << 2 as ::core::ffi::c_int;
            k += 1;
        }
        B >>= recombine;
        N_B <<= recombine;
        while N_B & 1 as ::core::ffi::c_int == 0 as ::core::ffi::c_int
            && tf_change < 0 as ::core::ffi::c_int
        {
            if encode != 0 {
                haar1(X, N_B, B);
            }
            if let Some(s) = lowband_scratch.as_mut() {
                haar1(s, N_B, B);
            }
            fill |= fill << B;
            B <<= 1 as ::core::ffi::c_int;
            N_B >>= 1 as ::core::ffi::c_int;
            time_divide += 1;
            tf_change += 1;
        }
        B0 = B;
        N_B0 = N_B;
        if B0 > 1 as ::core::ffi::c_int {
            if encode != 0 {
                deinterleave_hadamard(X, N_B >> recombine, B0 << recombine, longBlocks);
            }
            if let Some(s) = lowband_scratch.as_mut() {
                deinterleave_hadamard(
                    s,
                    N_B >> recombine,
                    B0 << recombine,
                    longBlocks,
                );
            }
        }
    }
    let lowband: Option<&[f32]> = match lowband_scratch.as_deref() {
        Some(s) => Some(s),
        None => lowband,
    };
    let cache_start = m.cache.index[((LM + 1 as ::core::ffi::c_int) * m.nbEBands + i) as usize]
        as ::core::ffi::c_int as usize;
    let cache: &[u8] = &m.cache.bits[cache_start..];
    let mut split_from_x: bool = false;
    if stereo == 0 && LM != -(1 as ::core::ffi::c_int)
        && b > cache[cache[0 as ::core::ffi::c_int as usize] as usize] as ::core::ffi::c_int
            + 12 as ::core::ffi::c_int
        && N > 2 as ::core::ffi::c_int
    {
        if LM > 0 as ::core::ffi::c_int
            || N & 1 as ::core::ffi::c_int == 0 as ::core::ffi::c_int
        {
            N >>= 1 as ::core::ffi::c_int;
            split = 1 as ::core::ffi::c_int;
            LM -= 1 as ::core::ffi::c_int;
            if B == 1 as ::core::ffi::c_int {
                fill = fill & 1 as ::core::ffi::c_int | fill << 1 as ::core::ffi::c_int;
            }
            B = B + 1 as ::core::ffi::c_int >> 1 as ::core::ffi::c_int;
            split_from_x = true;
        }
    }
    if split != 0 {
        let (new_cm, new_mid, new_inv) = if split_from_x {
            let (x_half, y_half) = X.split_at_mut(N as usize);
            quant_band_split(
                encode,
                m,
                i,
                x_half,
                y_half,
                N,
                b,
                spread,
                B,
                B0,
                intensity,
                tf_change,
                lowband,
                resynth,
                ec,
                remaining_bits,
                LM,
                lowband_out.as_deref_mut(),
                bandE,
                level,
                seed,
                gain,
                fill,
                stereo,
            )
        } else {
            let y_slice = Y.as_deref_mut().unwrap();
            quant_band_split(
                encode,
                m,
                i,
                &mut *X,
                y_slice,
                N,
                b,
                spread,
                B,
                B0,
                intensity,
                tf_change,
                lowband,
                resynth,
                ec,
                remaining_bits,
                LM,
                lowband_out.as_deref_mut(),
                bandE,
                level,
                seed,
                gain,
                fill,
                stereo,
            )
        };
        cm = new_cm;
        mid = new_mid;
        inv = new_inv;
    } else {
        q = bits2pulses(m, i, LM, b);
        curr_bits = pulses2bits(m, i, LM, q);
        *remaining_bits = (*remaining_bits as ::core::ffi::c_int - curr_bits)
            as celt_int32;
        while *remaining_bits < 0 as celt_int32 && q > 0 as ::core::ffi::c_int {
            *remaining_bits = (*remaining_bits as ::core::ffi::c_int + curr_bits)
                as celt_int32;
            q -= 1;
            curr_bits = pulses2bits(m, i, LM, q);
            *remaining_bits = (*remaining_bits as ::core::ffi::c_int - curr_bits)
                as celt_int32;
        }
        if q != 0 as ::core::ffi::c_int {
            let mut K: ::core::ffi::c_int = get_pulses(q);
            if encode != 0 {
                cm = alg_quant(X, N, K, spread, B, resynth, ec, gain);
            } else {
                cm = alg_unquant(X, N, K, spread, B, ec, gain);
            }
        } else {
            let mut j_1: ::core::ffi::c_int = 0;
            if resynth != 0 {
                let mut cm_mask: ::core::ffi::c_uint = 0;
                cm_mask = (((1 as ::core::ffi::c_ulong) << B) as ::core::ffi::c_uint)
                    .wrapping_sub(1 as ::core::ffi::c_uint);
                fill = (fill as ::core::ffi::c_uint & cm_mask) as ::core::ffi::c_int;
                if fill == 0 {
                    j_1 = 0 as ::core::ffi::c_int;
                    while j_1 < N {
                        X[j_1 as usize] = 0 as ::core::ffi::c_int as celt_norm;
                        j_1 += 1;
                    }
                } else {
                    if lowband.is_none() {
                        j_1 = 0 as ::core::ffi::c_int;
                        while j_1 < N {
                            *seed = lcg_rand(*seed);
                            X[j_1 as usize] = (*seed as celt_int32
                                >> 20 as ::core::ffi::c_int) as celt_norm;
                            j_1 += 1;
                        }
                        cm = cm_mask;
                    } else {
                        let lb = lowband.unwrap();
                        j_1 = 0 as ::core::ffi::c_int;
                        while j_1 < N {
                            let mut tmp_0: celt_word16 = 0.;
                            *seed = lcg_rand(*seed);
                            tmp_0 = (1.0f32
                                / 256 as ::core::ffi::c_int as ::core::ffi::c_float)
                                as celt_word16;
                            tmp_0 = if *seed & 0x8000 as celt_uint32 != 0 {
                                tmp_0
                            } else {
                                -tmp_0
                            };
                            X[j_1 as usize] = (lb[j_1 as usize]
                                as celt_word16 + tmp_0) as celt_norm;
                            j_1 += 1;
                        }
                        cm = fill as ::core::ffi::c_uint;
                    }
                    renormalise_vector(X, N, gain);
                }
            }
        }
    }
    if resynth != 0 {
        if stereo != 0 {
            {
                let y = Y.as_deref_mut().unwrap();
                if N != 2 as ::core::ffi::c_int {
                    stereo_merge(X, y, mid, N);
                }
                if inv != 0 {
                    let mut j_2: ::core::ffi::c_int = 0;
                    j_2 = 0 as ::core::ffi::c_int;
                    while j_2 < N {
                        y[j_2 as usize] = -y[j_2 as usize];
                        j_2 += 1;
                    }
                }
            }
        } else if level == 0 as ::core::ffi::c_int {
            let mut k_0: ::core::ffi::c_int = 0;
            if B0 > 1 as ::core::ffi::c_int {
                interleave_hadamard(X, N_B >> recombine, B0 << recombine, longBlocks);
            }
            N_B = N_B0;
            B = B0;
            k_0 = 0 as ::core::ffi::c_int;
            while k_0 < time_divide {
                B >>= 1 as ::core::ffi::c_int;
                N_B <<= 1 as ::core::ffi::c_int;
                cm |= cm >> B;
                haar1(X, N_B, B);
                k_0 += 1;
            }
            static bit_deinterleave_table: [::core::ffi::c_uchar; 16] = [
                0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0x3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xc as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xf as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0x30 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0x33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0x3c as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0x3f as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xc0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xc3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xcc as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xcf as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xf0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xf3 as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xfc as ::core::ffi::c_int as ::core::ffi::c_uchar,
                0xff as ::core::ffi::c_int as ::core::ffi::c_uchar,
            ];
            k_0 = 0 as ::core::ffi::c_int;
            while k_0 < recombine {
                cm = bit_deinterleave_table[cm as usize] as ::core::ffi::c_uint;
                haar1(X, N0 >> k_0, (1 as ::core::ffi::c_int) << k_0);
                k_0 += 1;
            }
            B <<= recombine;
            if let Some(lo) = lowband_out.as_deref_mut() {
                let mut j_3: ::core::ffi::c_int = 0;
                let mut n: celt_word16 = 0.;
                n = crate::sys::rt::sqrt(N0 as ::core::ffi::c_double) as ::core::ffi::c_float
                    as celt_word16;
                j_3 = 0 as ::core::ffi::c_int;
                while j_3 < N0 {
                    lo[j_3 as usize] = n as celt_norm * X[j_3 as usize];
                    j_3 += 1;
                }
            }
            cm
                &= (((1 as ::core::ffi::c_int) << B) - 1 as ::core::ffi::c_int)
                    as ::core::ffi::c_uint;
        }
    }
    return cm;
}
fn quant_band_split(
    encode: ::core::ffi::c_int,
    m: &CELTMode,
    i: ::core::ffi::c_int,
    X: &mut [f32],
    Y: &mut [f32],
    N: ::core::ffi::c_int,
    mut b: ::core::ffi::c_int,
    spread: ::core::ffi::c_int,
    B: ::core::ffi::c_int,
    B0: ::core::ffi::c_int,
    intensity: ::core::ffi::c_int,
    tf_change: ::core::ffi::c_int,
    lowband: Option<&[f32]>,
    resynth: ::core::ffi::c_int,
    ec: &mut ec_ctx,
    remaining_bits: &mut celt_int32,
    LM: ::core::ffi::c_int,
    mut lowband_out: Option<&mut [f32]>,
    bandE: Option<&[f32]>,
    level: ::core::ffi::c_int,
    seed: &mut celt_uint32,
    gain: celt_word16,
    mut fill: ::core::ffi::c_int,
    stereo: ::core::ffi::c_int,
) -> (::core::ffi::c_uint, celt_word16, ::core::ffi::c_int) {
    let mut qn: ::core::ffi::c_int = 0;
    let mut itheta: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut mbits: ::core::ffi::c_int = 0;
    let mut sbits: ::core::ffi::c_int = 0;
    let mut delta: ::core::ffi::c_int = 0;
    let mut qalloc: ::core::ffi::c_int = 0;
    let mut pulse_cap: ::core::ffi::c_int = 0;
    let mut offset: ::core::ffi::c_int = 0;
    let mut orig_fill: ::core::ffi::c_int = 0;
    let mut tell: celt_int32 = 0;
    let mut inv: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut mid: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
    let mut side: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
    let mut cm: ::core::ffi::c_uint = 0 as ::core::ffi::c_uint;
    let mut imid: ::core::ffi::c_int = 0;
    let mut iside: ::core::ffi::c_int = 0;
    pulse_cap = m.logN[i as usize] as ::core::ffi::c_int + (LM << BITRES);
    offset = (pulse_cap >> 1 as ::core::ffi::c_int)
        - (if stereo != 0 && N == 2 as ::core::ffi::c_int {
            QTHETA_OFFSET_TWOPHASE
        } else {
            QTHETA_OFFSET
        });
    qn = compute_qn(N, b, offset, pulse_cap, stereo);
    if stereo != 0 && i >= intensity {
        qn = 1 as ::core::ffi::c_int;
    }
    if encode != 0 {
        itheta = stereo_itheta(X, Y, stereo, N);
    }
    tell = ec_tell_frac(ec) as celt_int32;
    if qn != 1 as ::core::ffi::c_int {
        if encode != 0 {
            itheta = itheta * qn + 8192 as ::core::ffi::c_int
                >> 14 as ::core::ffi::c_int;
        }
        if stereo != 0 && N > 2 as ::core::ffi::c_int {
            let mut p0: ::core::ffi::c_int = 3 as ::core::ffi::c_int;
            let mut x_0: ::core::ffi::c_int = itheta;
            let mut x0: ::core::ffi::c_int = qn / 2 as ::core::ffi::c_int;
            let mut ft: ::core::ffi::c_int = p0 * (x0 + 1 as ::core::ffi::c_int)
                + x0;
            if encode != 0 {
                ec_encode(
                    ec,
                    (if x_0 <= x0 {
                        p0 * x_0
                    } else {
                        x_0 - 1 as ::core::ffi::c_int - x0
                            + (x0 + 1 as ::core::ffi::c_int) * p0
                    }) as ::core::ffi::c_uint,
                    (if x_0 <= x0 {
                        p0 * (x_0 + 1 as ::core::ffi::c_int)
                    } else {
                        x_0 - x0 + (x0 + 1 as ::core::ffi::c_int) * p0
                    }) as ::core::ffi::c_uint,
                    ft as ::core::ffi::c_uint,
                );
            } else {
                let mut fs: ::core::ffi::c_int = 0;
                fs = ec_decode(ec, ft as ::core::ffi::c_uint)
                    as ::core::ffi::c_int;
                if fs < (x0 + 1 as ::core::ffi::c_int) * p0 {
                    x_0 = fs / p0;
                } else {
                    x_0 = x0 + 1 as ::core::ffi::c_int
                        + (fs - (x0 + 1 as ::core::ffi::c_int) * p0);
                }
                ec_dec_update(
                    ec,
                    (if x_0 <= x0 {
                        p0 * x_0
                    } else {
                        x_0 - 1 as ::core::ffi::c_int - x0
                            + (x0 + 1 as ::core::ffi::c_int) * p0
                    }) as ::core::ffi::c_uint,
                    (if x_0 <= x0 {
                        p0 * (x_0 + 1 as ::core::ffi::c_int)
                    } else {
                        x_0 - x0 + (x0 + 1 as ::core::ffi::c_int) * p0
                    }) as ::core::ffi::c_uint,
                    ft as ::core::ffi::c_uint,
                );
                itheta = x_0;
            }
        } else if B0 > 1 as ::core::ffi::c_int || stereo != 0 {
            if encode != 0 {
                ec_enc_uint(
                    ec,
                    itheta as celt_uint32,
                    (qn + 1 as ::core::ffi::c_int) as celt_uint32,
                );
            } else {
                itheta = ec_dec_uint(
                    ec,
                    (qn + 1 as ::core::ffi::c_int) as celt_uint32,
                ) as ::core::ffi::c_int;
            }
        } else {
            let mut fs_0: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
            let mut ft_0: ::core::ffi::c_int = 0;
            ft_0 = ((qn >> 1 as ::core::ffi::c_int) + 1 as ::core::ffi::c_int)
                * ((qn >> 1 as ::core::ffi::c_int) + 1 as ::core::ffi::c_int);
            if encode != 0 {
                let mut fl: ::core::ffi::c_int = 0;
                fs_0 = if itheta <= qn >> 1 as ::core::ffi::c_int {
                    itheta + 1 as ::core::ffi::c_int
                } else {
                    qn + 1 as ::core::ffi::c_int - itheta
                };
                fl = if itheta <= qn >> 1 as ::core::ffi::c_int {
                    itheta * (itheta + 1 as ::core::ffi::c_int)
                        >> 1 as ::core::ffi::c_int
                } else {
                    ft_0
                        - ((qn + 1 as ::core::ffi::c_int - itheta)
                            * (qn + 2 as ::core::ffi::c_int - itheta)
                            >> 1 as ::core::ffi::c_int)
                };
                ec_encode(
                    ec,
                    fl as ::core::ffi::c_uint,
                    (fl + fs_0) as ::core::ffi::c_uint,
                    ft_0 as ::core::ffi::c_uint,
                );
            } else {
                let mut fl_0: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
                let mut fm: ::core::ffi::c_int = 0;
                fm = ec_decode(ec, ft_0 as ::core::ffi::c_uint)
                    as ::core::ffi::c_int;
                if fm
                    < (qn >> 1 as ::core::ffi::c_int)
                        * ((qn >> 1 as ::core::ffi::c_int) + 1 as ::core::ffi::c_int)
                        >> 1 as ::core::ffi::c_int
                {
                    itheta = (isqrt32(
                            (8 as celt_uint32)
                                .wrapping_mul(fm as celt_uint32)
                                .wrapping_add(1 as celt_uint32),
                        )
                        .wrapping_sub(1 as ::core::ffi::c_uint)
                        >> 1 as ::core::ffi::c_int) as ::core::ffi::c_int;
                    fs_0 = itheta + 1 as ::core::ffi::c_int;
                    fl_0 = itheta * (itheta + 1 as ::core::ffi::c_int)
                        >> 1 as ::core::ffi::c_int;
                } else {
                    itheta = (((2 as ::core::ffi::c_int
                        * (qn + 1 as ::core::ffi::c_int)) as ::core::ffi::c_uint)
                        .wrapping_sub(
                            isqrt32(
                                (8 as celt_uint32)
                                    .wrapping_mul(
                                        (ft_0 - fm - 1 as ::core::ffi::c_int) as celt_uint32,
                                    )
                                    .wrapping_add(1 as celt_uint32),
                            ),
                        ) >> 1 as ::core::ffi::c_int) as ::core::ffi::c_int;
                    fs_0 = qn + 1 as ::core::ffi::c_int - itheta;
                    fl_0 = ft_0
                        - ((qn + 1 as ::core::ffi::c_int - itheta)
                            * (qn + 2 as ::core::ffi::c_int - itheta)
                            >> 1 as ::core::ffi::c_int);
                }
                ec_dec_update(
                    ec,
                    fl_0 as ::core::ffi::c_uint,
                    (fl_0 + fs_0) as ::core::ffi::c_uint,
                    ft_0 as ::core::ffi::c_uint,
                );
            }
        }
        itheta = (itheta as celt_int32 * 16384 as celt_int32 / qn as celt_int32)
            as ::core::ffi::c_int;
        if encode != 0 && stereo != 0 {
            if itheta == 0 as ::core::ffi::c_int {
                intensity_stereo(m, X, Y, bandE.unwrap(), i, N);
            } else {
                stereo_split(X, Y, N);
            }
        }
    } else if stereo != 0 {
        if encode != 0 {
            inv = (itheta > 8192 as ::core::ffi::c_int) as ::core::ffi::c_int;
            if inv != 0 {
                let mut j_0: ::core::ffi::c_int = 0;
                j_0 = 0 as ::core::ffi::c_int;
                while j_0 < N {
                    Y[j_0 as usize] = -Y[j_0 as usize];
                    j_0 += 1;
                }
            }
            intensity_stereo(m, X, Y, bandE.unwrap(), i, N);
        }
        if b > (2 as ::core::ffi::c_int) << BITRES
            && *remaining_bits > (2 as celt_int32) << BITRES
        {
            if encode != 0 {
                ec_enc_bit_logp(ec, inv, 2 as ::core::ffi::c_uint);
            } else {
                inv = ec_dec_bit_logp(ec, 2 as ::core::ffi::c_uint);
            }
        } else {
            inv = 0 as ::core::ffi::c_int;
        }
        itheta = 0 as ::core::ffi::c_int;
    }
    qalloc = ec_tell_frac(ec).wrapping_sub(tell as celt_uint32)
        as ::core::ffi::c_int;
    b -= qalloc;
    orig_fill = fill;
    if itheta == 0 as ::core::ffi::c_int {
        imid = 32767 as ::core::ffi::c_int;
        iside = 0 as ::core::ffi::c_int;
        fill &= ((1 as ::core::ffi::c_int) << B) - 1 as ::core::ffi::c_int;
        delta = -(16384 as ::core::ffi::c_int);
    } else if itheta == 16384 as ::core::ffi::c_int {
        imid = 0 as ::core::ffi::c_int;
        iside = 32767 as ::core::ffi::c_int;
        fill &= (((1 as ::core::ffi::c_int) << B) - 1 as ::core::ffi::c_int) << B;
        delta = 16384 as ::core::ffi::c_int;
    } else {
        imid = bitexact_cos(itheta as celt_int16) as ::core::ffi::c_int;
        iside = bitexact_cos((16384 as ::core::ffi::c_int - itheta) as celt_int16)
            as ::core::ffi::c_int;
        delta = (16384 as celt_int32
            + ((N - 1 as ::core::ffi::c_int) << 7 as ::core::ffi::c_int)
                as celt_int16 as celt_int32
                * bitexact_log2tan(iside, imid) as celt_int16 as celt_int32
            >> 15 as ::core::ffi::c_int) as ::core::ffi::c_int;
    }
    mid = (1.0f32 / 32768 as ::core::ffi::c_int as ::core::ffi::c_float
        * imid as ::core::ffi::c_float) as celt_word16;
    side = (1.0f32 / 32768 as ::core::ffi::c_int as ::core::ffi::c_float
        * iside as ::core::ffi::c_float) as celt_word16;
    if N == 2 as ::core::ffi::c_int && stereo != 0 {
        let mut c_0: ::core::ffi::c_int = 0;
        let mut sign_0: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        mbits = b;
        sbits = 0 as ::core::ffi::c_int;
        if itheta != 0 as ::core::ffi::c_int && itheta != 16384 as ::core::ffi::c_int {
            sbits = (1 as ::core::ffi::c_int) << BITRES;
        }
        mbits -= sbits;
        c_0 = (itheta > 8192 as ::core::ffi::c_int) as ::core::ffi::c_int;
        *remaining_bits = (*remaining_bits as ::core::ffi::c_int - (qalloc + sbits))
            as celt_int32;
        {
            let (x2, y2): (&mut [f32], &mut [f32]) = if c_0 != 0 {
                (&mut *Y, &mut *X)
            } else {
                (&mut *X, &mut *Y)
            };
            if sbits != 0 {
                if encode != 0 {
                    sign_0 = (x2[0 as ::core::ffi::c_int as usize]
                        * y2[1 as ::core::ffi::c_int as usize]
                        - x2[1 as ::core::ffi::c_int as usize]
                            * y2[0 as ::core::ffi::c_int as usize]
                        < 0 as ::core::ffi::c_int as celt_norm) as ::core::ffi::c_int;
                    ec_enc_bits(ec, sign_0 as celt_uint32, 1 as ::core::ffi::c_uint);
                } else {
                    sign_0 = ec_dec_bits(ec, 1 as ::core::ffi::c_uint)
                        as ::core::ffi::c_int;
                }
            }
            sign_0 = 1 as ::core::ffi::c_int - 2 as ::core::ffi::c_int * sign_0;
            cm = quant_band(
                encode,
                m,
                i,
                x2,
                None,
                N,
                mbits,
                spread,
                B,
                intensity,
                tf_change,
                lowband,
                resynth,
                ec,
                remaining_bits,
                LM,
                lowband_out.as_deref_mut(),
                None,
                level,
                seed,
                gain,
                orig_fill,
            );
            y2[0 as ::core::ffi::c_int as usize] = -sign_0 as celt_norm
                * x2[1 as ::core::ffi::c_int as usize];
            y2[1 as ::core::ffi::c_int as usize] = sign_0 as celt_norm
                * x2[0 as ::core::ffi::c_int as usize];
        }
        if resynth != 0 {
            let mut tmp: celt_norm = 0.;
            X[0 as ::core::ffi::c_int as usize] = mid as celt_norm
                * X[0 as ::core::ffi::c_int as usize];
            X[1 as ::core::ffi::c_int as usize] = mid as celt_norm
                * X[1 as ::core::ffi::c_int as usize];
            Y[0 as ::core::ffi::c_int as usize] = side as celt_norm
                * Y[0 as ::core::ffi::c_int as usize];
            Y[1 as ::core::ffi::c_int as usize] = side as celt_norm
                * Y[1 as ::core::ffi::c_int as usize];
            tmp = X[0 as ::core::ffi::c_int as usize];
            X[0 as ::core::ffi::c_int as usize] = tmp
                - Y[0 as ::core::ffi::c_int as usize];
            Y[0 as ::core::ffi::c_int as usize] = tmp
                + Y[0 as ::core::ffi::c_int as usize];
            tmp = X[1 as ::core::ffi::c_int as usize];
            X[1 as ::core::ffi::c_int as usize] = tmp
                - Y[1 as ::core::ffi::c_int as usize];
            Y[1 as ::core::ffi::c_int as usize] = tmp
                + Y[1 as ::core::ffi::c_int as usize];
        }
    } else {
        let mut next_lowband2: Option<&[f32]> = None;
        let mut next_lowband_out1: Option<&mut [f32]> = None;
        let mut next_level: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let mut rebalance: celt_int32 = 0;
        if B0 > 1 as ::core::ffi::c_int && stereo == 0
            && itheta & 0x3fff as ::core::ffi::c_int != 0
        {
            if itheta > 8192 as ::core::ffi::c_int {
                delta -= delta >> 4 as ::core::ffi::c_int - LM;
            } else {
                delta = if (0 as ::core::ffi::c_int)
                    < delta
                        + (N << 3 as ::core::ffi::c_int
                            >> 5 as ::core::ffi::c_int - LM)
                {
                    0 as ::core::ffi::c_int
                } else {
                    delta
                        + (N << 3 as ::core::ffi::c_int
                            >> 5 as ::core::ffi::c_int - LM)
                };
            }
        }
        mbits = if 0 as ::core::ffi::c_int
            > (if b < (b - delta) / 2 as ::core::ffi::c_int {
                b
            } else {
                (b - delta) / 2 as ::core::ffi::c_int
            })
        {
            0 as ::core::ffi::c_int
        } else if b < (b - delta) / 2 as ::core::ffi::c_int {
            b
        } else {
            (b - delta) / 2 as ::core::ffi::c_int
        };
        sbits = b - mbits;
        *remaining_bits = (*remaining_bits as ::core::ffi::c_int - qalloc)
            as celt_int32;
        if lowband.is_some() && stereo == 0 {
            let lb = lowband.unwrap();
            next_lowband2 = Some(&lb[N as usize..]);
        }
        if stereo != 0 {
            next_lowband_out1 = lowband_out;
        } else {
            next_level = level + 1 as ::core::ffi::c_int;
        }
        rebalance = *remaining_bits;
        if mbits >= sbits {
            cm = quant_band(
                encode,
                m,
                i,
                &mut *X,
                None,
                N,
                mbits,
                spread,
                B,
                intensity,
                tf_change,
                lowband,
                resynth,
                ec,
                remaining_bits,
                LM,
                next_lowband_out1.as_deref_mut(),
                None,
                next_level,
                seed,
                if stereo != 0 { Q15ONE } else { gain * mid },
                fill,
            );
            rebalance = mbits as celt_int32 - (rebalance - *remaining_bits);
            if rebalance > (3 as celt_int32) << BITRES
                && itheta != 0 as ::core::ffi::c_int
            {
                sbits
                    += (rebalance - ((3 as celt_int32) << BITRES))
                        as ::core::ffi::c_int;
            }
            cm
                |= quant_band(
                    encode,
                    m,
                    i,
                    &mut *Y,
                    None,
                    N,
                    sbits,
                    spread,
                    B,
                    intensity,
                    tf_change,
                    next_lowband2,
                    resynth,
                    ec,
                    remaining_bits,
                    LM,
                    None,
                    None,
                    next_level,
                    seed,
                    gain * side,
                    fill >> B,
                )
                    << (B0 >> 1 as ::core::ffi::c_int
                        & stereo - 1 as ::core::ffi::c_int);
        } else {
            cm = quant_band(
                encode,
                m,
                i,
                &mut *Y,
                None,
                N,
                sbits,
                spread,
                B,
                intensity,
                tf_change,
                next_lowband2,
                resynth,
                ec,
                remaining_bits,
                LM,
                None,
                None,
                next_level,
                seed,
                gain * side,
                fill >> B,
            ) << (B0 >> 1 as ::core::ffi::c_int & stereo - 1 as ::core::ffi::c_int);
            rebalance = sbits as celt_int32 - (rebalance - *remaining_bits);
            if rebalance > (3 as celt_int32) << BITRES
                && itheta != 16384 as ::core::ffi::c_int
            {
                mbits
                    += (rebalance - ((3 as celt_int32) << BITRES))
                        as ::core::ffi::c_int;
            }
            cm
                |= quant_band(
                    encode,
                    m,
                    i,
                    &mut *X,
                    None,
                    N,
                    mbits,
                    spread,
                    B,
                    intensity,
                    tf_change,
                    lowband,
                    resynth,
                    ec,
                    remaining_bits,
                    LM,
                    next_lowband_out1.as_deref_mut(),
                    None,
                    next_level,
                    seed,
                    if stereo != 0 { Q15ONE } else { gain * mid },
                    fill,
                );
        }
    }
    return (cm, mid, inv);
}
pub fn quant_all_bands(
    encode: ::core::ffi::c_int,
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    X: &mut [f32],
    mut Y: Option<&mut [f32]>,
    collapse_masks: &mut [u8],
    bandE: &[f32],
    pulses: &mut [i32],
    time_domain: ::core::ffi::c_int,
    fold: ::core::ffi::c_int,
    mut dual_stereo: ::core::ffi::c_int,
    intensity: ::core::ffi::c_int,
    tf_res: &mut [i32],
    resynth: ::core::ffi::c_int,
    total_bits: celt_int32,
    mut balance: celt_int32,
    ec: &mut ec_ctx,
    M: ::core::ffi::c_int,
    codedBands: ::core::ffi::c_int,
    seed: &mut celt_uint32,
) {
    let shortBlocks = time_domain;
    let spread = fold;
    let LM = M;
    let mut i: ::core::ffi::c_int = 0;
    let mut remaining_bits: celt_int32 = 0;
    let eBands = &m.eBands;
    let mut B: ::core::ffi::c_int = 0;
    let mut M: ::core::ffi::c_int = 0;
    let mut lowband_offset: ::core::ffi::c_int = 0;
    let mut update_lowband: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
    let C: ::core::ffi::c_int = if Y.is_some() {
        2 as ::core::ffi::c_int
    } else {
        1 as ::core::ffi::c_int
    };
    M = (1 as ::core::ffi::c_int) << LM;
    B = if shortBlocks != 0 { M } else { 1 as ::core::ffi::c_int };
    let norm_half = (M * eBands[m.nbEBands as usize] as ::core::ffi::c_int) as usize;
    let mut norm_vec: Vec<celt_norm> = vec![0.; (C as usize) * norm_half];
    let (mut norm, mut norm2) = norm_vec.split_at_mut(norm_half);
    lowband_offset = 0 as ::core::ffi::c_int;
    i = start;
    while i < end {
        let mut tell: celt_int32 = 0;
        let mut b: ::core::ffi::c_int = 0;
        let mut N: ::core::ffi::c_int = 0;
        let mut curr_balance: celt_int32 = 0;
        let mut effective_lowband: ::core::ffi::c_int = -(1 as ::core::ffi::c_int);
        let mut tf_change: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let mut x_cm: ::core::ffi::c_uint = 0;
        let mut y_cm: ::core::ffi::c_uint = 0;
        let band_pos = (M * eBands[i as usize] as ::core::ffi::c_int) as usize;
        let use_norm = i >= m.effEBands;
        N = M
            * eBands[(i + 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int
            - M * eBands[i as usize] as ::core::ffi::c_int;
        tell = ec_tell_frac(ec) as celt_int32;
        if i != start {
            balance -= tell;
        }
        remaining_bits = total_bits - tell - 1 as celt_int32;
        if i <= codedBands - 1 as ::core::ffi::c_int {
            curr_balance = balance
                / (if (3 as ::core::ffi::c_int) < codedBands - i {
                    3 as celt_int32
                } else {
                    codedBands as celt_int32 - i as celt_int32
                });
            b = (if 0 as celt_int32
                > (if (16383 as celt_int32)
                    < (if (remaining_bits + 1 as celt_int32)
                        < pulses[i as usize] as celt_int32 + curr_balance
                    {
                        remaining_bits + 1 as celt_int32
                    } else {
                        pulses[i as usize] as celt_int32 + curr_balance
                    })
                {
                    16383 as celt_int32
                } else {
                    (if (remaining_bits + 1 as celt_int32)
                        < pulses[i as usize] as celt_int32 + curr_balance
                    {
                        remaining_bits + 1 as celt_int32
                    } else {
                        pulses[i as usize] as celt_int32 + curr_balance
                    })
                })
            {
                0 as celt_int32
            } else if (16383 as celt_int32)
                < (if (remaining_bits + 1 as celt_int32)
                    < pulses[i as usize] as celt_int32 + curr_balance
                {
                    remaining_bits + 1 as celt_int32
                } else {
                    pulses[i as usize] as celt_int32 + curr_balance
                })
            {
                16383 as celt_int32
            } else if (remaining_bits + 1 as celt_int32)
                < pulses[i as usize] as celt_int32 + curr_balance
            {
                remaining_bits + 1 as celt_int32
            } else {
                pulses[i as usize] as celt_int32 + curr_balance
            }) as ::core::ffi::c_int;
        } else {
            b = 0 as ::core::ffi::c_int;
        }
        if resynth != 0
            && M * eBands[i as usize] as ::core::ffi::c_int - N
                >= M * eBands[start as usize] as ::core::ffi::c_int
            && (update_lowband != 0 || lowband_offset == 0 as ::core::ffi::c_int)
        {
            lowband_offset = i;
        }
        tf_change = tf_res[i as usize];
        if lowband_offset != 0 as ::core::ffi::c_int
            && (spread != SPREAD_AGGRESSIVE || B > 1 as ::core::ffi::c_int
                || tf_change < 0 as ::core::ffi::c_int)
        {
            let mut fold_start: ::core::ffi::c_int = 0;
            let mut fold_end: ::core::ffi::c_int = 0;
            let mut fold_i: ::core::ffi::c_int = 0;
            effective_lowband = if M
                * eBands[start as usize] as ::core::ffi::c_int
                > M * eBands[lowband_offset as usize] as ::core::ffi::c_int - N
            {
                M * eBands[start as usize] as ::core::ffi::c_int
            } else {
                M * eBands[lowband_offset as usize] as ::core::ffi::c_int - N
            };
            fold_start = lowband_offset;
            loop {
                fold_start -= 1;
                if !(M * eBands[fold_start as usize] as ::core::ffi::c_int
                    > effective_lowband)
                {
                    break;
                }
            }
            fold_end = lowband_offset - 1 as ::core::ffi::c_int;
            loop {
                fold_end += 1;
                if !((M * eBands[fold_end as usize] as ::core::ffi::c_int)
                    < effective_lowband + N)
                {
                    break;
                }
            }
            y_cm = 0 as ::core::ffi::c_uint;
            x_cm = y_cm;
            fold_i = fold_start;
            loop {
                x_cm
                    |= collapse_masks[(fold_i * C + 0 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_uint;
                y_cm
                    |= collapse_masks[(fold_i * C + C - 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_uint;
                fold_i += 1;
                if !(fold_i < fold_end) {
                    break;
                }
            }
        } else {
            y_cm = (((1 as ::core::ffi::c_int) << B) - 1 as ::core::ffi::c_int)
                as ::core::ffi::c_uint;
            x_cm = y_cm;
        }
        if dual_stereo != 0 && i == intensity {
            let mut j: ::core::ffi::c_int = 0;
            dual_stereo = 0 as ::core::ffi::c_int;
            j = M * eBands[start as usize] as ::core::ffi::c_int;
            while j < M * eBands[i as usize] as ::core::ffi::c_int {
                norm[j as usize] = 0.5f32
                    * (norm[j as usize] + norm2[j as usize]);
                j += 1;
            }
        }
        let band_len = N as usize;
        let mut temp_x: Vec<f32> = Vec::new();
        let mut temp_y: Vec<f32> = Vec::new();
        if use_norm {
            temp_x = vec![0.; band_len];
            let copy_len = if band_len < norm.len() { band_len } else { norm.len() };
            temp_x[..copy_len].copy_from_slice(&norm[..copy_len]);
            if C == 2 as ::core::ffi::c_int {
                temp_y = temp_x.clone();
            }
        }
        if dual_stereo != 0 {
            {
                let x_band: &mut [f32] = if use_norm {
                    &mut temp_x[..]
                } else {
                    &mut X[band_pos..band_pos + band_len]
                };
                let mut lowband_copy: Vec<f32> = Vec::new();
                if effective_lowband != -(1 as ::core::ffi::c_int) {
                    let s = effective_lowband as usize;
                    lowband_copy.extend_from_slice(&norm[s..s + band_len]);
                }
                let lb = if effective_lowband != -(1 as ::core::ffi::c_int) {
                    Some(&lowband_copy[..])
                } else {
                    None
                };
                let lo = &mut norm[band_pos..band_pos + band_len];
                x_cm = quant_band(
                    encode,
                    m,
                    i,
                    x_band,
                    None,
                    N,
                    b / 2 as ::core::ffi::c_int,
                    spread,
                    B,
                    intensity,
                    tf_change,
                    lb,
                    resynth,
                    ec,
                    &mut remaining_bits,
                    LM,
                    Some(lo),
                    Some(bandE),
                    0 as ::core::ffi::c_int,
                    seed,
                    Q15ONE,
                    x_cm as ::core::ffi::c_int,
                );
            }
            {
                let y_band: &mut [f32] = if use_norm {
                    &mut temp_y[..]
                } else {
                    match Y.as_deref_mut() {
                        Some(y) => &mut y[band_pos..band_pos + band_len],
                        None => panic!("dual stereo requires Y"),
                    }
                };
                let mut lowband_copy: Vec<f32> = Vec::new();
                if effective_lowband != -(1 as ::core::ffi::c_int) {
                    let s = effective_lowband as usize;
                    lowband_copy.extend_from_slice(&norm2[s..s + band_len]);
                }
                let lb = if effective_lowband != -(1 as ::core::ffi::c_int) {
                    Some(&lowband_copy[..])
                } else {
                    None
                };
                let lo = &mut norm2[band_pos..band_pos + band_len];
                y_cm = quant_band(
                    encode,
                    m,
                    i,
                    y_band,
                    None,
                    N,
                    b / 2 as ::core::ffi::c_int,
                    spread,
                    B,
                    intensity,
                    tf_change,
                    lb,
                    resynth,
                    ec,
                    &mut remaining_bits,
                    LM,
                    Some(lo),
                    Some(bandE),
                    0 as ::core::ffi::c_int,
                    seed,
                    Q15ONE,
                    y_cm as ::core::ffi::c_int,
                );
            }
        } else {
            {
                let x_band: &mut [f32] = if use_norm {
                    &mut temp_x[..]
                } else {
                    &mut X[band_pos..band_pos + band_len]
                };
                let y_band: Option<&mut [f32]> = if use_norm {
                    if C == 2 as ::core::ffi::c_int {
                        Some(&mut temp_y[..])
                    } else {
                        None
                    }
                } else {
                    match Y.as_deref_mut() {
                        Some(y) => Some(&mut y[band_pos..band_pos + band_len]),
                        None => None,
                    }
                };
                let mut lowband_copy: Vec<f32> = Vec::new();
                if effective_lowband != -(1 as ::core::ffi::c_int) {
                    let s = effective_lowband as usize;
                    lowband_copy.extend_from_slice(&norm[s..s + band_len]);
                }
                let lb = if effective_lowband != -(1 as ::core::ffi::c_int) {
                    Some(&lowband_copy[..])
                } else {
                    None
                };
                let lo = &mut norm[band_pos..band_pos + band_len];
                x_cm = quant_band(
                    encode,
                    m,
                    i,
                    x_band,
                    y_band,
                    N,
                    b,
                    spread,
                    B,
                    intensity,
                    tf_change,
                    lb,
                    resynth,
                    ec,
                    &mut remaining_bits,
                    LM,
                    Some(lo),
                    Some(bandE),
                    0 as ::core::ffi::c_int,
                    seed,
                    Q15ONE,
                    (x_cm | y_cm) as ::core::ffi::c_int,
                );
                y_cm = x_cm;
            }
        }
        collapse_masks[(i * C + 0 as ::core::ffi::c_int) as usize] = x_cm
            as ::core::ffi::c_uchar;
        collapse_masks[(i * C + C - 1 as ::core::ffi::c_int) as usize] = y_cm
            as ::core::ffi::c_uchar;
        balance = (balance as ::core::ffi::c_int
            + (pulses[i as usize] as celt_int32 + tell) as ::core::ffi::c_int)
            as celt_int32;
        update_lowband = (b > N << BITRES) as ::core::ffi::c_int;
        i += 1;
    }
}
pub const SPREAD_NONE: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
pub const SPREAD_LIGHT: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
pub const SPREAD_NORMAL: ::core::ffi::c_int = 2 as ::core::ffi::c_int;
pub const SPREAD_AGGRESSIVE: ::core::ffi::c_int = 3 as ::core::ffi::c_int;
pub const CHAR_BIT: ::core::ffi::c_int = __CHAR_BIT__;
pub const EC_CLZ0: ::core::ffi::c_int = ::core::mem::size_of::<::core::ffi::c_uint>()
    as ::core::ffi::c_int * CHAR_BIT;
pub const __CHAR_BIT__: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
