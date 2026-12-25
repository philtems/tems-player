// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::kiss_fft::{kiss_fft, kiss_fft_alloc, kiss_fft_alloc_twiddles, kiss_ifft};
pub use crate::sys::types::{kiss_fft_cpx, kiss_fft_state, kiss_twiddle_cpx, mdct_lookup};
pub type size_t = usize;
pub type __int16_t = i16;
pub type int16_t = __int16_t;
pub type celt_int16 = int16_t;
pub type celt_word16 = f32;
pub const M_PI: f64 = 3.14159265358979323846f64;

pub fn clt_mdct_init(
    l: &mut mdct_lookup,
    N: i32,
    maxshift: i32,
) -> bool {
    let mut N4: i32 = 0;
    l.n = N;
    N4 = N >> 2;
    l.maxshift = maxshift;
    l.kfft.clear();
    for i in 0..=maxshift {
        let nfft = N >> 2 >> i;
        let state = if i == 0 {
            kiss_fft_alloc(nfft)
        } else {
            let base = l.kfft[0].clone();
            kiss_fft_alloc_twiddles(nfft, Some(&base))
        };
        match state {
            Some(s) => l.kfft.push(s),
            None => return false,
        }
    }
    l.trig = vec![0.; (N4 + 1) as usize];
    for i in 0..=N4 {
        l.trig[i as usize] = crate::sys::rt::cos(
            2.0f64 * M_PI * i as f64 / N as f64,
        ) as f32;
    }
    true
}

pub fn clt_mdct_clear(l: &mut mdct_lookup) {
    l.kfft.clear();
    l.trig.clear();
}

fn flat_to_cpx(flat: &[f32], n: usize) -> Vec<kiss_fft_cpx> {
    (0..n)
        .map(|i| kiss_fft_cpx {
            r: flat[2 * i],
            i: flat[2 * i + 1],
        })
        .collect()
}

fn cpx_to_flat(cpx: &[kiss_fft_cpx]) -> Vec<f32> {
    let mut out = vec![0f32; cpx.len() * 2];
    for (i, c) in cpx.iter().enumerate() {
        out[2 * i] = c.r;
        out[2 * i + 1] = c.i;
    }
    out
}

pub fn clt_mdct_forward(
    l: &mdct_lookup,
    in_0: &[f32],
    out: &mut [f32],
    window: &[f32],
    overlap: i32,
    shift: i32,
) {
    let mut i: i32 = 0;
    let mut N: i32 = 0;
    let mut N2: i32 = 0;
    let mut N4: i32 = 0;
    let mut sine: f32 = 0.;
    N = l.n;
    N >>= shift;
    N2 = N >> 1;
    N4 = N >> 2;
    sine = (2.0f32 as f64 * M_PI * 0.125f64 / N as f64) as f32;
    let mut xp1: isize = (overlap >> 1) as isize;
    let mut xp2: isize = (N2 - 1 + (overlap >> 1)) as isize;
    let mut yp: isize = 0;
    let mut wp1: isize = (overlap >> 1) as isize;
    let mut wp2: isize = (overlap >> 1) as isize - 1;
    i = 0;
    while i < overlap >> 2 {
        out[yp as usize] = window[wp2 as usize] * in_0[(xp1 + N2 as isize) as usize]
            + window[wp1 as usize] * in_0[xp2 as usize];
        yp += 1;
        out[yp as usize] = window[wp1 as usize] * in_0[xp1 as usize]
            - window[wp2 as usize] * in_0[(xp2 - N2 as isize) as usize];
        yp += 1;
        xp1 += 2;
        xp2 -= 2;
        wp1 += 2;
        wp2 -= 2;
        i += 1;
    }
    wp1 = 0;
    wp2 = overlap as isize - 1;
    while i < N4 - (overlap >> 2) {
        out[yp as usize] = in_0[xp2 as usize];
        yp += 1;
        out[yp as usize] = in_0[xp1 as usize];
        yp += 1;
        xp1 += 2;
        xp2 -= 2;
        i += 1;
    }
    while i < N4 {
        out[yp as usize] = -(window[wp1 as usize] * in_0[(xp1 - N2 as isize) as usize])
            + window[wp2 as usize] * in_0[xp2 as usize];
        yp += 1;
        out[yp as usize] = window[wp2 as usize] * in_0[xp1 as usize]
            + window[wp1 as usize] * in_0[(xp2 + N2 as isize) as usize];
        yp += 1;
        xp1 += 2;
        xp2 -= 2;
        wp1 += 2;
        wp2 -= 2;
        i += 1;
    }
    i = 0;
    while i < N4 {
        let re = out[(2 * i) as usize];
        let im = out[(2 * i + 1) as usize];
        let t1 = l.trig[((i << shift) as usize)];
        let t2 = l.trig[(((N4 - i) << shift) as usize)];
        let yr = -(re * t1) - im * t2;
        let yi = -(im * t1) + re * t2;
        out[(2 * i) as usize] = yr + yi * sine;
        out[(2 * i + 1) as usize] = yi - yr * sine;
        i += 1;
    }
    let fft_in = flat_to_cpx(&out[..N2 as usize], N4 as usize);
    let mut fft_out = vec![kiss_fft_cpx { r: 0., i: 0. }; N4 as usize];
    kiss_fft(&l.kfft[shift as usize], &fft_in, &mut fft_out);
    let mut yp1: isize = 0;
    let mut yp2: isize = N2 as isize - 1;
    i = 0;
    while i < N4 {
        let fp_r = fft_out[i as usize].r;
        let fp_i = fft_out[i as usize].i;
        let t1 = l.trig[((i << shift) as usize)];
        let t2 = l.trig[(((N4 - i) << shift) as usize)];
        let yr_0 = fp_i * t2 + fp_r * t1;
        let yi_0 = fp_r * t2 - fp_i * t1;
        out[yp1 as usize] = yr_0 - yi_0 * sine;
        out[yp2 as usize] = yi_0 + yr_0 * sine;
        yp1 += 2;
        yp2 -= 2;
        i += 1;
    }
}

pub fn clt_mdct_backward(
    l: &mdct_lookup,
    in_0: &[f32],
    out: &mut [f32],
    window: &[f32],
    overlap: i32,
    shift: i32,
) {
    let mut i: i32 = 0;
    let mut N: i32 = 0;
    let mut N2: i32 = 0;
    let mut N4: i32 = 0;
    let mut sine: f32 = 0.;
    N = l.n;
    N >>= shift;
    N2 = N >> 1;
    N4 = N >> 2;
    let mut f2: Vec<f32> = vec![0.; N2 as usize];
    let mut f: Vec<f32>;
    sine = (2.0f32 as f64 * M_PI * 0.125f64 / N as f64) as f32;
    let mut xp1: isize = 0;
    let mut xp2: isize = N2 as isize - 1;
    let mut yp: isize = 0;
    i = 0;
    while i < N4 {
        let t1 = l.trig[((i << shift) as usize)];
        let t2 = l.trig[(((N4 - i) << shift) as usize)];
        let yr = -(in_0[xp2 as usize] * t1) + in_0[xp1 as usize] * t2;
        let yi = -(in_0[xp2 as usize] * t2) - in_0[xp1 as usize] * t1;
        f2[yp as usize] = yr - yi * sine;
        yp += 1;
        f2[yp as usize] = yi + yr * sine;
        yp += 1;
        xp1 += 2;
        xp2 -= 2;
        i += 1;
    }
    let ifft_in = flat_to_cpx(&f2[..N2 as usize], N4 as usize);
    let mut ifft_out = vec![kiss_fft_cpx { r: 0., i: 0. }; N4 as usize];
    kiss_ifft(&l.kfft[shift as usize], &ifft_in, &mut ifft_out);
    f = cpx_to_flat(&ifft_out);
    i = 0;
    while i < N4 {
        let re = f[(2 * i) as usize];
        let im = f[(2 * i + 1) as usize];
        let t1 = l.trig[((i << shift) as usize)];
        let t2 = l.trig[(((N4 - i) << shift) as usize)];
        let yr_0 = re * t1 - im * t2;
        let yi_0 = im * t1 + re * t2;
        f[(2 * i) as usize] = yr_0 - yi_0 * sine;
        f[(2 * i + 1) as usize] = yi_0 + yr_0 * sine;
        i += 1;
    }
    i = 0;
    let mut fp1: isize = 0;
    let mut fp2: isize = N2 as isize - 1;
    let mut yp_0: isize = 0;
    while i < N4 {
        f2[yp_0 as usize] = -f[fp1 as usize];
        yp_0 += 1;
        f2[yp_0 as usize] = f[fp2 as usize];
        yp_0 += 1;
        fp1 += 2;
        fp2 -= 2;
        i += 1;
    }
    let out_off: isize = ((N2 - overlap) >> 1) as isize;
    // Original code shifts the output pointer backwards by out_off.
    // Indices below are relative to `out_base`.
    let out_base = -(out_off);
    let mut fp1_0: isize = N4 as isize - 1;
    let mut xp1_0: isize = N2 as isize - 1;
    let mut yp1: isize = N4 as isize - (overlap / 2) as isize;
    let mut wp1: isize = 0;
    let mut wp2: isize = overlap as isize - 1;
    i = 0;
    while i < N4 - overlap / 2 {
        out[(out_base + xp1_0) as usize] = f2[fp1_0 as usize];
        xp1_0 -= 1;
        fp1_0 -= 1;
        i += 1;
    }
    while i < N4 {
        let x1 = f2[fp1_0 as usize];
        fp1_0 -= 1;
        out[(out_base + yp1) as usize] += -(window[wp1 as usize] * x1);
        yp1 += 1;
        out[(out_base + xp1_0) as usize] += window[wp2 as usize] * x1;
        xp1_0 -= 1;
        wp1 += 1;
        wp2 -= 1;
        i += 1;
    }
    let mut fp2_0: isize = N4 as isize;
    let mut xp2_0: isize = N2 as isize;
    let mut yp2: isize = N as isize - 1 - (N4 - overlap / 2) as isize;
    let mut wp1_0: isize = 0;
    let mut wp2_0: isize = overlap as isize - 1;
    i = 0;
    while i < N4 - overlap / 2 {
        out[(out_base + xp2_0) as usize] = f2[fp2_0 as usize];
        xp2_0 += 1;
        fp2_0 += 1;
        i += 1;
    }
    while i < N4 {
        let x2 = f2[fp2_0 as usize];
        fp2_0 += 1;
        out[(out_base + yp2) as usize] = window[wp1_0 as usize] * x2;
        yp2 -= 1;
        out[(out_base + xp2_0) as usize] = window[wp2_0 as usize] * x2;
        xp2_0 += 1;
        wp1_0 += 1;
        wp2_0 -= 1;
        i += 1;
    }
}
