// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::plc::{_celt_lpc, fir, _celt_autocorr};
pub type celt_word16 = ::core::ffi::c_float;
pub type celt_word32 = ::core::ffi::c_float;
pub type celt_sig = ::core::ffi::c_float;
pub const Q15ONE: ::core::ffi::c_float = 1.0f32;
fn find_best_pitch(
    mut xcorr: &[celt_word32],
    mut maxcorr: celt_word32,
    mut y: &[celt_word16],
    mut yshift: i32,
    mut len: i32,
    mut max_pitch: i32,
    mut best_pitch: &mut [i32],
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut Syy: celt_word32 = 1 as ::core::ffi::c_int as celt_word32;
    let mut best_num: [celt_word16; 2] = [0.; 2];
    let mut best_den: [celt_word32; 2] = [0.; 2];
    best_num[0 as ::core::ffi::c_int as usize] = -(1 as ::core::ffi::c_int)
        as celt_word16;
    best_num[1 as ::core::ffi::c_int as usize] = -(1 as ::core::ffi::c_int)
        as celt_word16;
    best_den[0 as ::core::ffi::c_int as usize] = 0 as ::core::ffi::c_int as celt_word32;
    best_den[1 as ::core::ffi::c_int as usize] = 0 as ::core::ffi::c_int as celt_word32;
    best_pitch[0] = 0 as ::core::ffi::c_int;
    best_pitch[1] = 1 as ::core::ffi::c_int;
    j = 0 as ::core::ffi::c_int;
    while j < len {
        Syy = Syy + y[j as usize] * y[j as usize];
        j += 1;
    }
    i = 0 as ::core::ffi::c_int;
    while i < max_pitch {
        if xcorr[i as usize] > 0 as ::core::ffi::c_int as celt_word32 {
            let mut num: celt_word16 = 0.;
            let mut xcorr16: celt_word32 = 0.;
            xcorr16 = xcorr[i as usize];
            num = (xcorr16 * xcorr16) as celt_word16;
            if num as celt_word32 * best_den[1 as ::core::ffi::c_int as usize]
                > best_num[1 as ::core::ffi::c_int as usize] * Syy
            {
                if num as celt_word32 * best_den[0 as ::core::ffi::c_int as usize]
                    > best_num[0 as ::core::ffi::c_int as usize] * Syy
                {
                    best_num[1 as ::core::ffi::c_int as usize] = best_num[0
                        as ::core::ffi::c_int as usize];
                    best_den[1 as ::core::ffi::c_int as usize] = best_den[0
                        as ::core::ffi::c_int as usize];
                    best_pitch[1] = best_pitch[0];
                    best_num[0 as ::core::ffi::c_int as usize] = num;
                    best_den[0 as ::core::ffi::c_int as usize] = Syy;
                    best_pitch[0] = i;
                } else {
                    best_num[1 as ::core::ffi::c_int as usize] = num;
                    best_den[1 as ::core::ffi::c_int as usize] = Syy;
                    best_pitch[1] = i;
                }
            }
        }
        Syy
            += y[(i + len) as usize] * y[(i + len) as usize]
                - y[i as usize] * y[i as usize];
        Syy = if 1 as ::core::ffi::c_int as celt_word32 > Syy {
            1 as ::core::ffi::c_int as celt_word32
        } else {
            Syy
        };
        i += 1;
    }
}
pub fn pitch_downsample(
    mut x: &[&[celt_sig]],
    mut x_lp: &mut [celt_word16],
    mut len: i32,
    mut _C: i32,
) {
    let mut i: i32 = 0;
    let mut ac: [celt_word32; 5] = [0.; 5];
    let mut tmp: celt_word16 = Q15ONE;
    let mut lpc: [celt_word16; 4] = [0.; 4];
    let mut mem: [celt_word16; 4] = [0.; 4];
    let C: i32 = _C;
    i = 1;
    while i < len >> 1 {
        x_lp[i as usize] = (0.5f32
            * (0.5f32
                * (x[0][(2 * i - 1) as usize] + x[0][(2 * i + 1) as usize])
                + x[0][(2 * i) as usize])) as celt_word16;
        i += 1;
    }
    x_lp[0] = (0.5f32 * (0.5f32 * x[0][1] + x[0][0])) as celt_word16;
    if C == 2 {
        i = 1;
        while i < len >> 1 {
            x_lp[i as usize] += (0.5f32
                * (0.5f32
                    * (x[1][(2 * i - 1) as usize] + x[1][(2 * i + 1) as usize])
                    + x[1][(2 * i) as usize])) as f32;
            i += 1;
        }
        x_lp[0] += (0.5f32 * (0.5f32 * x[1][1] + x[1][0])) as f32;
    }
    _celt_autocorr(
        x_lp,
        &mut ac,
        &[],
        0,
        4,
        len >> 1,
    );
    ac[0] *= 1.0001f32;
    i = 1;
    while i <= 4 {
        ac[i as usize] -= ac[i as usize] * (0.008f32 * i as f32) * (0.008f32 * i as f32);
        i += 1;
    }
    _celt_lpc(&mut lpc, &ac, 4);
    i = 0;
    while i < 4 {
        tmp = 0.9f32 * tmp;
        lpc[i as usize] = lpc[i as usize] * tmp;
        i += 1;
    }
    fir(x_lp, &lpc, len >> 1, 4, &mut mem);
    mem[0] = 0.;
    lpc[0] = 0.8f32;
    fir(x_lp, &lpc, len >> 1, 1, &mut mem);
}
pub fn pitch_search(
    mut x_lp: &[celt_word16],
    mut y: &[celt_word16],
    mut len: i32,
    mut max_pitch: i32,
    mut pitch: &mut i32,
) {
    let mut i: i32 = 0;
    let mut j: i32 = 0;
    let mut lag: i32 = 0;
    let mut best_pitch: [i32; 2] = [0; 2];
    let mut maxcorr: celt_word32 = 1.;
    let mut offset: i32 = 0;
    let mut shift: i32 = 0;
    lag = len + max_pitch;
    let mut x_lp4: Vec<celt_word16> = vec![0.; (len >> 2) as usize];
    let mut y_lp4: Vec<celt_word16> = vec![0.; (lag >> 2) as usize];
    let mut xcorr: Vec<celt_word32> = vec![0.; (max_pitch >> 1) as usize];
    j = 0;
    while j < len >> 2 {
        x_lp4[j as usize] = x_lp[(2 * j) as usize];
        j += 1;
    }
    j = 0;
    while j < lag >> 2 {
        y_lp4[j as usize] = y[(2 * j) as usize];
        j += 1;
    }
    i = 0;
    while i < max_pitch >> 2 {
        let mut sum: celt_word32 = 0.;
        j = 0;
        while j < len >> 2 {
            sum = sum + x_lp4[j as usize] * y_lp4[(i + j) as usize];
            j += 1;
        }
        xcorr[i as usize] = if -1. > sum { -1. } else { sum };
        maxcorr = if maxcorr > sum { maxcorr } else { sum };
        i += 1;
    }
    find_best_pitch(
        &xcorr,
        maxcorr,
        &y_lp4,
        0,
        len >> 2,
        max_pitch >> 2,
        &mut best_pitch,
    );
    maxcorr = 1.;
    i = 0;
    while i < max_pitch >> 1 {
        let mut sum_0: celt_word32 = 0.;
        xcorr[i as usize] = 0.;
        if !(crate::sys::rt::abs(i - 2 * best_pitch[0]) > 2
            && crate::sys::rt::abs(i - 2 * best_pitch[1]) > 2)
        {
            j = 0;
            while j < len >> 1 {
                sum_0 += x_lp[j as usize] * y[(i + j) as usize];
                j += 1;
            }
            xcorr[i as usize] = if -1. > sum_0 { -1. } else { sum_0 };
            maxcorr = if maxcorr > sum_0 { maxcorr } else { sum_0 };
        }
        i += 1;
    }
    find_best_pitch(
        &xcorr,
        maxcorr,
        y,
        shift,
        len >> 1,
        max_pitch >> 1,
        &mut best_pitch,
    );
    if best_pitch[0] > 0 && best_pitch[0] < (max_pitch >> 1) - 1 {
        let mut a: celt_word32 = 0.;
        let mut b: celt_word32 = 0.;
        let mut c: celt_word32 = 0.;
        a = xcorr[(best_pitch[0] - 1) as usize];
        b = xcorr[best_pitch[0] as usize];
        c = xcorr[(best_pitch[0] + 1) as usize];
        if c - a > 0.7f32 * (b - a) {
            offset = 1;
        } else if a - c > 0.7f32 * (b - c) {
            offset = -1;
        } else {
            offset = 0;
        }
    } else {
        offset = 0;
    }
    *pitch = 2 * best_pitch[0] - offset;
}
static second_check: [::core::ffi::c_int; 16] = [
    0 as ::core::ffi::c_int,
    0 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    5 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    5 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
    3 as ::core::ffi::c_int,
    2 as ::core::ffi::c_int,
];
pub fn remove_doubling(
    mut x: &[celt_word16],
    mut maxperiod: i32,
    mut minperiod: i32,
    mut N: i32,
    mut _T0: &mut i32,
    mut prev_period: i32,
    mut prev_gain: celt_word16,
) -> celt_word16 {
    let mut k: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut T: ::core::ffi::c_int = 0;
    let mut T0: ::core::ffi::c_int = 0;
    let mut g: celt_word16 = 0.;
    let mut g0: celt_word16 = 0.;
    let mut pg: celt_word16 = 0.;
    let mut xy: celt_word32 = 0.;
    let mut xx: celt_word32 = 0.;
    let mut yy: celt_word32 = 0.;
    let mut xcorr: [celt_word32; 3] = [0.; 3];
    let mut best_xy: celt_word32 = 0.;
    let mut best_yy: celt_word32 = 0.;
    let mut offset: ::core::ffi::c_int = 0;
    let mut minperiod0: ::core::ffi::c_int = 0;
    minperiod0 = minperiod;
    maxperiod /= 2 as ::core::ffi::c_int;
    minperiod /= 2 as ::core::ffi::c_int;
    *_T0 /= 2 as ::core::ffi::c_int;
    prev_period /= 2 as ::core::ffi::c_int;
    N /= 2 as ::core::ffi::c_int;
    let base = maxperiod as usize;
    if *_T0 >= maxperiod {
        *_T0 = maxperiod - 1 as ::core::ffi::c_int;
    }
    T0 = *_T0;
    T = T0;
    yy = 0 as ::core::ffi::c_int as celt_word32;
    xy = yy;
    xx = xy;
    i = 0 as ::core::ffi::c_int;
    while i < N {
        xy = xy + x[base + i as usize] * x[(base as i32 + i - T0) as usize];
        xx = xx + x[base + i as usize] * x[base + i as usize];
        yy = yy + x[(base as i32 + i - T0) as usize] * x[(base as i32 + i - T0) as usize];
        i += 1;
    }
    best_xy = xy;
    best_yy = yy;
    g0 = (xy as ::core::ffi::c_double
        / crate::sys::rt::sqrt(
            (1 as ::core::ffi::c_int as celt_word32 + xx * yy) as ::core::ffi::c_double,
        )) as celt_word16;
    g = g0;
    k = 2 as ::core::ffi::c_int;
    while k <= 15 as ::core::ffi::c_int {
        let mut T1: ::core::ffi::c_int = 0;
        let mut T1b: ::core::ffi::c_int = 0;
        let mut g1: celt_word16 = 0.;
        let mut cont: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
        T1 = (2 as ::core::ffi::c_int * T0 + k) / (2 as ::core::ffi::c_int * k);
        if T1 < minperiod {
            break;
        }
        if k == 2 as ::core::ffi::c_int {
            if T1 + T0 > maxperiod {
                T1b = T0;
            } else {
                T1b = T0 + T1;
            }
        } else {
            T1b = (2 as ::core::ffi::c_int * second_check[k as usize] * T0 + k)
                / (2 as ::core::ffi::c_int * k);
        }
        yy = 0 as ::core::ffi::c_int as celt_word32;
        xy = yy;
        i = 0 as ::core::ffi::c_int;
        while i < N {
            xy = xy + x[base + i as usize] * x[(base as i32 + i - T1) as usize];
            yy = yy + x[(base as i32 + i - T1) as usize] * x[(base as i32 + i - T1) as usize];
            xy = xy + x[base + i as usize] * x[(base as i32 + i - T1b) as usize];
            yy = yy + x[(base as i32 + i - T1b) as usize] * x[(base as i32 + i - T1b) as usize];
            i += 1;
        }
        g1 = (xy as ::core::ffi::c_double
            / crate::sys::rt::sqrt(
                (1 as ::core::ffi::c_int as celt_word32 + 2.0f32 * xx * 1.0f32 * yy)
                    as ::core::ffi::c_double,
            )) as celt_word16;
        if crate::sys::rt::abs(T1 - prev_period) <= 1 as ::core::ffi::c_int {
            cont = prev_gain;
        } else if crate::sys::rt::abs(T1 - prev_period) <= 2 as ::core::ffi::c_int
            && 5 as ::core::ffi::c_int * k * k < T0
        {
            cont = 0.5f32 * prev_gain;
        } else {
            cont = 0 as ::core::ffi::c_int as celt_word16;
        }
        if g1 > 0.3f32 + 0.4f32 * g0 - cont {
            best_xy = xy;
            best_yy = yy;
            T = T1;
            g = g1;
        }
        k += 1;
    }
    if best_yy <= best_xy {
        pg = Q15ONE as celt_word16;
    } else {
        pg = (best_xy / (best_yy + 1 as ::core::ffi::c_int as celt_word32))
            as celt_word16;
    }
    k = 0 as ::core::ffi::c_int;
    while k < 3 as ::core::ffi::c_int {
        let mut T1_0: ::core::ffi::c_int = T + k - 1 as ::core::ffi::c_int;
        xy = 0 as ::core::ffi::c_int as celt_word32;
        i = 0 as ::core::ffi::c_int;
        while i < N {
            xy = xy + x[base + i as usize] * x[(base as i32 + i - T1_0) as usize];
            i += 1;
        }
        xcorr[k as usize] = xy;
        k += 1;
    }
    if xcorr[2 as ::core::ffi::c_int as usize] - xcorr[0 as ::core::ffi::c_int as usize]
        > 0.7f32
            * (xcorr[1 as ::core::ffi::c_int as usize]
                - xcorr[0 as ::core::ffi::c_int as usize])
    {
        offset = 1 as ::core::ffi::c_int;
    } else if xcorr[0 as ::core::ffi::c_int as usize]
        - xcorr[2 as ::core::ffi::c_int as usize]
        > 0.7f32
            * (xcorr[1 as ::core::ffi::c_int as usize]
                - xcorr[2 as ::core::ffi::c_int as usize])
    {
        offset = -(1 as ::core::ffi::c_int);
    } else {
        offset = 0 as ::core::ffi::c_int;
    }
    if pg > g {
        pg = g;
    }
    *_T0 = 2 as ::core::ffi::c_int * T + offset;
    if *_T0 < minperiod0 {
        *_T0 = minperiod0;
    }
    return pg;
}
