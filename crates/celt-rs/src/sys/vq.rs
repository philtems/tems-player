// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::cwrs::{decode_pulses, encode_pulses};
pub use crate::sys::types::ec_ctx;
pub type __uint32_t = u32;
pub type uint32_t = __uint32_t;
pub type celt_uint32 = uint32_t;
pub type celt_word16 = f32;
pub type celt_word32 = f32;
pub type celt_norm = f32;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
pub const EPSILON: f32 = 1e-15f32;
pub const VERY_LARGE16: f32 = 1e15f32;
pub const M_PI: f64 = 3.14159265358979323846f64;

fn exp_rotation1(
    X: &mut [celt_norm],
    len: i32,
    stride: i32,
    c: celt_word16,
    s: celt_word16,
) {
    let mut i: i32 = 0;
    i = 0;
    while i < len - stride {
        let mut x1: celt_norm = 0.;
        let mut x2: celt_norm = 0.;
        x1 = X[i as usize];
        x2 = X[(i + stride) as usize];
        X[(i + stride) as usize] = c * x2 + s * x1;
        X[i as usize] = c * x1 - s * x2;
        i += 1;
    }
    let mut k = len - 2 * stride - 1;
    while k >= 0 {
        let mut x1_0: celt_norm = 0.;
        let mut x2_0: celt_norm = 0.;
        x1_0 = X[k as usize];
        x2_0 = X[(k + stride) as usize];
        X[(k + stride) as usize] = c * x2_0 + s * x1_0;
        X[k as usize] = c * x1_0 - s * x2_0;
        k -= 1;
    }
}

fn exp_rotation(
    X: &mut [celt_norm],
    mut len: i32,
    dir: i32,
    stride: i32,
    K: i32,
    spread: i32,
) {
    static SPREAD_FACTOR: [i32; 3] = [15, 10, 5];
    let mut i: i32 = 0;
    let mut c: celt_word16 = 0.;
    let mut s: celt_word16 = 0.;
    let mut gain: celt_word16 = 0.;
    let mut theta: celt_word16 = 0.;
    let mut stride2: i32 = 0;
    let mut factor: i32 = 0;
    if 2 * K >= len || spread == SPREAD_NONE {
        return;
    }
    factor = SPREAD_FACTOR[(spread - 1) as usize];
    gain = 1.0f32 * len as celt_word32 / (len + factor * K) as celt_word32;
    theta = 0.5f32 * (gain * gain);
    c = crate::sys::rt::cos(0.5f64 * M_PI * theta as f64) as f32;
    s = crate::sys::rt::cos(0.5f64 * M_PI * (1.0f32 - theta) as f64) as f32;
    if len >= 8 * stride {
        stride2 = 1;
        while (stride2 * stride2 + stride2) * stride + (stride >> 2) < len {
            stride2 += 1;
        }
    }
    len /= stride;
    i = 0;
    while i < stride {
        let start = (i * len) as usize;
        let end = start + len as usize;
        if dir < 0 {
            if stride2 != 0 {
                exp_rotation1(&mut X[start..end], len, stride2, s, c);
            }
            exp_rotation1(&mut X[start..end], len, 1, c, s);
        } else {
            exp_rotation1(&mut X[start..end], len, 1, c, -s);
            if stride2 != 0 {
                exp_rotation1(&mut X[start..end], len, stride2, s, -c);
            }
        }
        i += 1;
    }
}

fn normalise_residual(
    iy: &[i32],
    X: &mut [celt_norm],
    N: i32,
    Ryy: celt_word32,
    gain: celt_word16,
) {
    let mut i: i32 = 0;
    let mut t: celt_word32 = 0.;
    let mut g: celt_word16 = 0.;
    t = Ryy;
    g = 1.0f32 / crate::sys::rt::sqrt(t as f64) as f32 * gain;
    i = 0;
    loop {
        X[i as usize] = (g * iy[i as usize] as celt_word32) as celt_norm;
        i += 1;
        if !(i < N) {
            break;
        }
    };
}

fn extract_collapse_mask(
    iy: &[i32],
    N: i32,
    B: i32,
) -> u32 {
    let mut collapse_mask: u32 = 0;
    let mut N0: i32 = 0;
    let mut i: i32 = 0;
    if B <= 1 {
        return 1;
    }
    N0 = N / B;
    collapse_mask = 0;
    i = 0;
    loop {
        let mut j: i32 = 0;
        j = 0;
        loop {
            collapse_mask
                |= (((iy[(i * N0 + j) as usize] != 0) as i32) << i) as u32;
            j += 1;
            if !(j < N0) {
                break;
            }
        }
        i += 1;
        if !(i < B) {
            break;
        }
    }
    collapse_mask
}

pub fn alg_quant(
    X: &mut [celt_norm],
    N: i32,
    K: i32,
    spread: i32,
    B: i32,
    resynth: i32,
    enc: &mut ec_enc,
    gain: celt_word16,
) -> u32 {
    let mut i: i32 = 0;
    let mut j: i32 = 0;
    let mut s: celt_word16 = 0.;
    let mut pulsesLeft: i32 = 0;
    let mut sum: celt_word32 = 0.;
    let mut xy: celt_word32 = 0.;
    let mut yy: celt_word16 = 0.;
    let mut collapse_mask: u32 = 0;
    let mut y: Vec<celt_norm> = vec![0.; N as usize];
    let mut iy: Vec<i32> = vec![0; N as usize];
    let mut signx: Vec<celt_word16> = vec![0.; N as usize];
    exp_rotation(X, N, 1, B, K, spread);
    sum = 0.;
    j = 0;
    loop {
        if X[j as usize] > 0. {
            signx[j as usize] = 1.;
        } else {
            signx[j as usize] = -1.;
            X[j as usize] = -X[j as usize];
        }
        iy[j as usize] = 0;
        y[j as usize] = 0.;
        j += 1;
        if !(j < N) {
            break;
        }
    }
    yy = 0.;
    xy = yy as celt_word32;
    pulsesLeft = K;
    if K > N >> 1 {
        let mut rcp: celt_word16 = 0.;
        j = 0;
        loop {
            sum += X[j as usize] as f32;
            j += 1;
            if !(j < N) {
                break;
            }
        }
        if sum <= EPSILON {
            X[0] = 1.0f32;
            j = 1;
            loop {
                X[j as usize] = 0.;
                j += 1;
                if !(j < N) {
                    break;
                }
            }
            sum = 1.0f32;
        }
        rcp = ((K - 1) as celt_word32 * (1.0f32 / sum)) as celt_word16;
        j = 0;
        loop {
            iy[j as usize] = crate::sys::rt::floor((rcp as celt_norm * X[j as usize]) as f64)
                as i32;
            y[j as usize] = iy[j as usize] as celt_norm;
            yy = (yy as celt_word32 + y[j as usize] * y[j as usize]) as celt_word16;
            xy = xy + X[j as usize] * y[j as usize];
            y[j as usize] *= 2.;
            pulsesLeft -= iy[j as usize];
            j += 1;
            if !(j < N) {
                break;
            }
        }
    }
    if pulsesLeft > N + 3 {
        let mut tmp: celt_word16 = pulsesLeft as celt_word16;
        yy = (yy as celt_word32 + tmp * tmp) as celt_word16;
        yy = (yy as celt_word32 + tmp * y[0]) as celt_word16;
        iy[0] += pulsesLeft;
        pulsesLeft = 0;
    }
    s = 1.;
    i = 0;
    while i < pulsesLeft {
        let mut best_id: i32 = 0;
        let mut best_num: celt_word32 = -VERY_LARGE16;
        let mut best_den: celt_word16 = 0.;
        best_id = 0;
        yy = yy + 1.;
        j = 0;
        loop {
            let mut Rxy: celt_word16 = 0.;
            let mut Ryy: celt_word16 = 0.;
            Rxy = xy as celt_norm + X[j as usize];
            Ryy = yy as celt_norm + y[j as usize];
            Rxy = Rxy * Rxy;
            if best_den * Rxy > Ryy * best_num {
                best_den = Ryy;
                best_num = Rxy as celt_word32;
                best_id = j;
            }
            j += 1;
            if !(j < N) {
                break;
            }
        }
        xy = xy as celt_norm + X[best_id as usize];
        yy = yy as celt_norm + y[best_id as usize];
        y[best_id as usize] += 2. * s;
        iy[best_id as usize] += 1;
        i += 1;
    }
    j = 0;
    loop {
        X[j as usize] = signx[j as usize] * X[j as usize];
        if signx[j as usize] < 0. {
            iy[j as usize] = -iy[j as usize];
        }
        j += 1;
        if !(j < N) {
            break;
        }
    }
    encode_pulses(&iy, N, K, enc);
    if resynth != 0 {
        normalise_residual(&iy, X, N, yy as celt_word32, gain);
        exp_rotation(X, N, -1, B, K, spread);
    }
    collapse_mask = extract_collapse_mask(&iy, N, B);
    collapse_mask
}

pub fn alg_unquant(
    X: &mut [celt_norm],
    N: i32,
    K: i32,
    spread: i32,
    B: i32,
    dec: &mut ec_dec,
    gain: celt_word16,
) -> u32 {
    let mut i: i32 = 0;
    let mut Ryy: celt_word32 = 0.;
    let mut collapse_mask: u32 = 0;
    let mut iy: Vec<i32> = vec![0; N as usize];
    decode_pulses(&mut iy, N, K, dec);
    Ryy = 0.;
    i = 0;
    loop {
        Ryy = Ryy + iy[i as usize] as celt_word32 * iy[i as usize] as celt_word32;
        i += 1;
        if !(i < N) {
            break;
        }
    }
    normalise_residual(&iy, X, N, Ryy, gain);
    exp_rotation(X, N, -1, B, K, spread);
    collapse_mask = extract_collapse_mask(&iy, N, B);
    collapse_mask
}

pub fn renormalise_vector(
    X: &mut [celt_norm],
    N: i32,
    gain: celt_word16,
) {
    let mut i: i32 = 0;
    let mut E: celt_word32 = EPSILON;
    let mut g: celt_word16 = 0.;
    let mut t: celt_word32 = 0.;
    i = 0;
    while i < N {
        E = E + X[i as usize] * X[i as usize];
        i += 1;
    }
    t = E;
    g = 1.0f32 / crate::sys::rt::sqrt(t as f64) as f32 * gain;
    i = 0;
    while i < N {
        X[i as usize] = g * X[i as usize];
        i += 1;
    }
}

pub fn stereo_itheta(
    X: &[celt_norm],
    Y: &[celt_norm],
    stereo: i32,
    N: i32,
) -> i32 {
    let mut i: i32 = 0;
    let mut itheta: i32 = 0;
    let mut mid: celt_word16 = 0.;
    let mut side: celt_word16 = 0.;
    let mut Emid: celt_word32 = 0.;
    let mut Eside: celt_word32 = 0.;
    Eside = EPSILON as celt_word32;
    Emid = Eside;
    if stereo != 0 {
        i = 0;
        while i < N {
            let mut m: celt_norm = 0.;
            let mut s: celt_norm = 0.;
            m = X[i as usize] + Y[i as usize];
            s = X[i as usize] - Y[i as usize];
            Emid = Emid + m * m;
            Eside = Eside + s * s;
            i += 1;
        }
    } else {
        i = 0;
        while i < N {
            let mut m_0: celt_norm = 0.;
            let mut s_0: celt_norm = 0.;
            m_0 = X[i as usize];
            s_0 = Y[i as usize];
            Emid = Emid + m_0 * m_0;
            Eside = Eside + s_0 * s_0;
            i += 1;
        }
    }
    mid = crate::sys::rt::sqrt(Emid as f64) as f32;
    side = crate::sys::rt::sqrt(Eside as f64) as f32;
    itheta = crate::sys::rt::floor(
        0.5f64
            + (16384 as f32 * 0.63662f32) as f64
                * crate::sys::rt::atan2(side as f64, mid as f64),
    ) as i32;
    itheta
}
pub const SPREAD_NONE: i32 = 0;
