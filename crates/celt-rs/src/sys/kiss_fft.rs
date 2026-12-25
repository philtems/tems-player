// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub use crate::sys::types::{kiss_fft_cpx, kiss_twiddle_cpx, kiss_fft_state};
pub type size_t = usize;
pub type __int16_t = i16;
pub type __int32_t = i32;
pub type int16_t = __int16_t;
pub type int32_t = __int32_t;
pub type celt_int16 = int16_t;
pub type celt_int32 = int32_t;

fn kf_bfly2(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        let m_usize = m as usize;
        for j in 0..m as usize {
            let idx1 = base + j;
            let idx2 = idx1 + m_usize;
            let tw = st.twiddles[j * fstride];
            let mut t: kiss_fft_cpx = kiss_fft_cpx { r: 0., i: 0. };
            t.r = Fout[idx2].r * tw.r - Fout[idx2].i * tw.i;
            t.i = Fout[idx2].r * tw.i + Fout[idx2].i * tw.r;
            Fout[idx2].r = Fout[idx1].r - t.r;
            Fout[idx2].i = Fout[idx1].i - t.i;
            Fout[idx1].r += t.r;
            Fout[idx1].i += t.i;
        }
        i += 1;
    }
}

fn ki_bfly2(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        let m_usize = m as usize;
        for j in 0..m as usize {
            let idx1 = base + j;
            let idx2 = idx1 + m_usize;
            let tw = st.twiddles[j * fstride];
            let mut t: kiss_fft_cpx = kiss_fft_cpx { r: 0., i: 0. };
            t.r = Fout[idx2].r * tw.r + Fout[idx2].i * tw.i;
            t.i = Fout[idx2].i * tw.r - Fout[idx2].r * tw.i;
            Fout[idx2].r = Fout[idx1].r - t.r;
            Fout[idx2].i = Fout[idx1].i - t.i;
            Fout[idx1].r += t.r;
            Fout[idx1].i += t.i;
        }
        i += 1;
    }
}

fn kf_bfly4(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut scratch: [kiss_fft_cpx; 6] = [kiss_fft_cpx { r: 0., i: 0. }; 6];
    let m2: usize = (2 * m) as usize;
    let m3: usize = (3 * m) as usize;
    let m_usize = m as usize;
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        for j in 0..m_usize {
            let i0 = base + j;
            let i1 = i0 + m_usize;
            let i2 = i0 + m2;
            let i3 = i0 + m3;
            let tw1 = st.twiddles[j * fstride];
            let tw2 = st.twiddles[j * fstride * 2];
            let tw3 = st.twiddles[j * fstride * 3];
            scratch[0].r = Fout[i1].r * tw1.r - Fout[i1].i * tw1.i;
            scratch[0].i = Fout[i1].r * tw1.i + Fout[i1].i * tw1.r;
            scratch[1].r = Fout[i2].r * tw2.r - Fout[i2].i * tw2.i;
            scratch[1].i = Fout[i2].r * tw2.i + Fout[i2].i * tw2.r;
            scratch[2].r = Fout[i3].r * tw3.r - Fout[i3].i * tw3.i;
            scratch[2].i = Fout[i3].r * tw3.i + Fout[i3].i * tw3.r;
            scratch[5].r = Fout[i0].r - scratch[1].r;
            scratch[5].i = Fout[i0].i - scratch[1].i;
            Fout[i0].r += scratch[1].r;
            Fout[i0].i += scratch[1].i;
            scratch[3].r = scratch[0].r + scratch[2].r;
            scratch[3].i = scratch[0].i + scratch[2].i;
            scratch[4].r = scratch[0].r - scratch[2].r;
            scratch[4].i = scratch[0].i - scratch[2].i;
            Fout[i2].r = Fout[i0].r - scratch[3].r;
            Fout[i2].i = Fout[i0].i - scratch[3].i;
            Fout[i0].r += scratch[3].r;
            Fout[i0].i += scratch[3].i;
            Fout[i1].r = scratch[5].r + scratch[4].i;
            Fout[i1].i = scratch[5].i - scratch[4].r;
            Fout[i3].r = scratch[5].r - scratch[4].i;
            Fout[i3].i = scratch[5].i + scratch[4].r;
        }
        i += 1;
    }
}

fn ki_bfly4(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut scratch: [kiss_fft_cpx; 6] = [kiss_fft_cpx { r: 0., i: 0. }; 6];
    let m2: usize = (2 * m) as usize;
    let m3: usize = (3 * m) as usize;
    let m_usize = m as usize;
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        for j in 0..m_usize {
            let i0 = base + j;
            let i1 = i0 + m_usize;
            let i2 = i0 + m2;
            let i3 = i0 + m3;
            let tw1 = st.twiddles[j * fstride];
            let tw2 = st.twiddles[j * fstride * 2];
            let tw3 = st.twiddles[j * fstride * 3];
            scratch[0].r = Fout[i1].r * tw1.r + Fout[i1].i * tw1.i;
            scratch[0].i = Fout[i1].i * tw1.r - Fout[i1].r * tw1.i;
            scratch[1].r = Fout[i2].r * tw2.r + Fout[i2].i * tw2.i;
            scratch[1].i = Fout[i2].i * tw2.r - Fout[i2].r * tw2.i;
            scratch[2].r = Fout[i3].r * tw3.r + Fout[i3].i * tw3.i;
            scratch[2].i = Fout[i3].i * tw3.r - Fout[i3].r * tw3.i;
            scratch[5].r = Fout[i0].r - scratch[1].r;
            scratch[5].i = Fout[i0].i - scratch[1].i;
            Fout[i0].r += scratch[1].r;
            Fout[i0].i += scratch[1].i;
            scratch[3].r = scratch[0].r + scratch[2].r;
            scratch[3].i = scratch[0].i + scratch[2].i;
            scratch[4].r = scratch[0].r - scratch[2].r;
            scratch[4].i = scratch[0].i - scratch[2].i;
            Fout[i2].r = Fout[i0].r - scratch[3].r;
            Fout[i2].i = Fout[i0].i - scratch[3].i;
            Fout[i0].r += scratch[3].r;
            Fout[i0].i += scratch[3].i;
            Fout[i1].r = scratch[5].r - scratch[4].i;
            Fout[i1].i = scratch[5].i + scratch[4].r;
            Fout[i3].r = scratch[5].r + scratch[4].i;
            Fout[i3].i = scratch[5].i - scratch[4].r;
        }
        i += 1;
    }
}

fn kf_bfly3(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let m2: usize = (2 * m) as usize;
    let mut scratch: [kiss_fft_cpx; 5] = [kiss_fft_cpx { r: 0., i: 0. }; 5];
    let epi3 = st.twiddles[fstride * m as usize];
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        for k in 0..m as usize {
            let idx = base + k;
            let tw1 = st.twiddles[k * fstride];
            let tw2 = st.twiddles[k * fstride * 2];
            scratch[1].r = Fout[idx + m as usize].r * tw1.r - Fout[idx + m as usize].i * tw1.i;
            scratch[1].i = Fout[idx + m as usize].r * tw1.i + Fout[idx + m as usize].i * tw1.r;
            scratch[2].r = Fout[idx + m2].r * tw2.r - Fout[idx + m2].i * tw2.i;
            scratch[2].i = Fout[idx + m2].r * tw2.i + Fout[idx + m2].i * tw2.r;
            scratch[3].r = scratch[1].r + scratch[2].r;
            scratch[3].i = scratch[1].i + scratch[2].i;
            scratch[0].r = scratch[1].r - scratch[2].r;
            scratch[0].i = scratch[1].i - scratch[2].i;
            Fout[idx + m as usize].r = Fout[idx].r - scratch[3].r * 0.5f32;
            Fout[idx + m as usize].i = Fout[idx].i - scratch[3].i * 0.5f32;
            scratch[0].r *= epi3.i;
            scratch[0].i *= epi3.i;
            Fout[idx].r += scratch[3].r;
            Fout[idx].i += scratch[3].i;
            Fout[idx + m2].r = Fout[idx + m as usize].r + scratch[0].i;
            Fout[idx + m2].i = Fout[idx + m as usize].i - scratch[0].r;
            Fout[idx + m as usize].r -= scratch[0].i;
            Fout[idx + m as usize].i += scratch[0].r;
        }
        i += 1;
    }
}

fn ki_bfly3(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: usize,
    N: i32,
    mm: i32,
) {
    let m2: usize = 2 * m;
    let mut scratch: [kiss_fft_cpx; 5] = [kiss_fft_cpx { r: 0., i: 0. }; 5];
    let epi3 = st.twiddles[fstride * m];
    let mut i: usize = 0;
    while i < N as usize {
        let base = i * mm as usize;
        for k in 0..m {
            let idx = base + k;
            let tw1 = st.twiddles[k * fstride];
            let tw2 = st.twiddles[k * fstride * 2];
            scratch[1].r = Fout[idx + m].r * tw1.r + Fout[idx + m].i * tw1.i;
            scratch[1].i = Fout[idx + m].i * tw1.r - Fout[idx + m].r * tw1.i;
            scratch[2].r = Fout[idx + m2].r * tw2.r + Fout[idx + m2].i * tw2.i;
            scratch[2].i = Fout[idx + m2].i * tw2.r - Fout[idx + m2].r * tw2.i;
            scratch[3].r = scratch[1].r + scratch[2].r;
            scratch[3].i = scratch[1].i + scratch[2].i;
            scratch[0].r = scratch[1].r - scratch[2].r;
            scratch[0].i = scratch[1].i - scratch[2].i;
            Fout[idx + m].r = Fout[idx].r - scratch[3].r * 0.5f32;
            Fout[idx + m].i = Fout[idx].i - scratch[3].i * 0.5f32;
            scratch[0].r *= -epi3.i;
            scratch[0].i *= -epi3.i;
            Fout[idx].r += scratch[3].r;
            Fout[idx].i += scratch[3].i;
            Fout[idx + m2].r = Fout[idx + m].r + scratch[0].i;
            Fout[idx + m2].i = Fout[idx + m].i - scratch[0].r;
            Fout[idx + m].r -= scratch[0].i;
            Fout[idx + m].i += scratch[0].r;
        }
        i += 1;
    }
}

fn kf_bfly5(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut scratch: [kiss_fft_cpx; 13] = [kiss_fft_cpx { r: 0., i: 0. }; 13];
    let ya = st.twiddles[fstride * m as usize];
    let yb = st.twiddles[fstride * 2 * m as usize];
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        let m_usize = m as usize;
        for u in 0..m_usize {
            let i0 = base + u;
            let i1 = i0 + m_usize;
            let i2 = i0 + 2 * m_usize;
            let i3 = i0 + 3 * m_usize;
            let i4 = i0 + 4 * m_usize;
            let tw1 = st.twiddles[u * fstride];
            let tw2 = st.twiddles[2 * u * fstride];
            let tw3 = st.twiddles[3 * u * fstride];
            let tw4 = st.twiddles[4 * u * fstride];
            scratch[0] = Fout[i0];
            scratch[1].r = Fout[i1].r * tw1.r - Fout[i1].i * tw1.i;
            scratch[1].i = Fout[i1].r * tw1.i + Fout[i1].i * tw1.r;
            scratch[2].r = Fout[i2].r * tw2.r - Fout[i2].i * tw2.i;
            scratch[2].i = Fout[i2].r * tw2.i + Fout[i2].i * tw2.r;
            scratch[3].r = Fout[i3].r * tw3.r - Fout[i3].i * tw3.i;
            scratch[3].i = Fout[i3].r * tw3.i + Fout[i3].i * tw3.r;
            scratch[4].r = Fout[i4].r * tw4.r - Fout[i4].i * tw4.i;
            scratch[4].i = Fout[i4].r * tw4.i + Fout[i4].i * tw4.r;
            scratch[7].r = scratch[1].r + scratch[4].r;
            scratch[7].i = scratch[1].i + scratch[4].i;
            scratch[10].r = scratch[1].r - scratch[4].r;
            scratch[10].i = scratch[1].i - scratch[4].i;
            scratch[8].r = scratch[2].r + scratch[3].r;
            scratch[8].i = scratch[2].i + scratch[3].i;
            scratch[9].r = scratch[2].r - scratch[3].r;
            scratch[9].i = scratch[2].i - scratch[3].i;
            Fout[i0].r += scratch[7].r + scratch[8].r;
            Fout[i0].i += scratch[7].i + scratch[8].i;
            scratch[5].r = scratch[0].r + scratch[7].r * ya.r + scratch[8].r * yb.r;
            scratch[5].i = scratch[0].i + scratch[7].i * ya.r + scratch[8].i * yb.r;
            scratch[6].r = scratch[10].i * ya.i + scratch[9].i * yb.i;
            scratch[6].i = -(scratch[10].r * ya.i) - scratch[9].r * yb.i;
            Fout[i1].r = scratch[5].r - scratch[6].r;
            Fout[i1].i = scratch[5].i - scratch[6].i;
            Fout[i4].r = scratch[5].r + scratch[6].r;
            Fout[i4].i = scratch[5].i + scratch[6].i;
            scratch[11].r = scratch[0].r + scratch[7].r * yb.r + scratch[8].r * ya.r;
            scratch[11].i = scratch[0].i + scratch[7].i * yb.r + scratch[8].i * ya.r;
            scratch[12].r = -(scratch[10].i * yb.i) + scratch[9].i * ya.i;
            scratch[12].i = scratch[10].r * yb.i - scratch[9].r * ya.i;
            Fout[i2].r = scratch[11].r + scratch[12].r;
            Fout[i2].i = scratch[11].i + scratch[12].i;
            Fout[i3].r = scratch[11].r - scratch[12].r;
            Fout[i3].i = scratch[11].i - scratch[12].i;
        }
        i += 1;
    }
}

fn ki_bfly5(
    Fout: &mut [kiss_fft_cpx],
    fstride: usize,
    st: &kiss_fft_state,
    m: i32,
    N: i32,
    mm: i32,
) {
    let mut scratch: [kiss_fft_cpx; 13] = [kiss_fft_cpx { r: 0., i: 0. }; 13];
    let ya = st.twiddles[fstride * m as usize];
    let yb = st.twiddles[fstride * 2 * m as usize];
    let mut i: i32 = 0;
    while i < N {
        let base = (i * mm) as usize;
        let m_usize = m as usize;
        for u in 0..m_usize {
            let i0 = base + u;
            let i1 = i0 + m_usize;
            let i2 = i0 + 2 * m_usize;
            let i3 = i0 + 3 * m_usize;
            let i4 = i0 + 4 * m_usize;
            let tw1 = st.twiddles[u * fstride];
            let tw2 = st.twiddles[2 * u * fstride];
            let tw3 = st.twiddles[3 * u * fstride];
            let tw4 = st.twiddles[4 * u * fstride];
            scratch[0] = Fout[i0];
            scratch[1].r = Fout[i1].r * tw1.r + Fout[i1].i * tw1.i;
            scratch[1].i = Fout[i1].i * tw1.r - Fout[i1].r * tw1.i;
            scratch[2].r = Fout[i2].r * tw2.r + Fout[i2].i * tw2.i;
            scratch[2].i = Fout[i2].i * tw2.r - Fout[i2].r * tw2.i;
            scratch[3].r = Fout[i3].r * tw3.r + Fout[i3].i * tw3.i;
            scratch[3].i = Fout[i3].i * tw3.r - Fout[i3].r * tw3.i;
            scratch[4].r = Fout[i4].r * tw4.r + Fout[i4].i * tw4.i;
            scratch[4].i = Fout[i4].i * tw4.r - Fout[i4].r * tw4.i;
            scratch[7].r = scratch[1].r + scratch[4].r;
            scratch[7].i = scratch[1].i + scratch[4].i;
            scratch[10].r = scratch[1].r - scratch[4].r;
            scratch[10].i = scratch[1].i - scratch[4].i;
            scratch[8].r = scratch[2].r + scratch[3].r;
            scratch[8].i = scratch[2].i + scratch[3].i;
            scratch[9].r = scratch[2].r - scratch[3].r;
            scratch[9].i = scratch[2].i - scratch[3].i;
            Fout[i0].r += scratch[7].r + scratch[8].r;
            Fout[i0].i += scratch[7].i + scratch[8].i;
            scratch[5].r = scratch[0].r + scratch[7].r * ya.r + scratch[8].r * yb.r;
            scratch[5].i = scratch[0].i + scratch[7].i * ya.r + scratch[8].i * yb.r;
            scratch[6].r = -(scratch[10].i * ya.i) - scratch[9].i * yb.i;
            scratch[6].i = scratch[10].r * ya.i + scratch[9].r * yb.i;
            Fout[i1].r = scratch[5].r - scratch[6].r;
            Fout[i1].i = scratch[5].i - scratch[6].i;
            Fout[i4].r = scratch[5].r + scratch[6].r;
            Fout[i4].i = scratch[5].i + scratch[6].i;
            scratch[11].r = scratch[0].r + scratch[7].r * yb.r + scratch[8].r * ya.r;
            scratch[11].i = scratch[0].i + scratch[7].i * yb.r + scratch[8].i * ya.r;
            scratch[12].r = scratch[10].i * yb.i - scratch[9].i * ya.i;
            scratch[12].i = -(scratch[10].r * yb.i) + scratch[9].r * ya.i;
            Fout[i2].r = scratch[11].r + scratch[12].r;
            Fout[i2].i = scratch[11].i + scratch[12].i;
            Fout[i3].r = scratch[11].r - scratch[12].r;
            Fout[i3].i = scratch[11].i - scratch[12].i;
        }
        i += 1;
    }
}

fn kf_work(
    Fout: &mut [kiss_fft_cpx],
    mut fstride: usize,
    factors: &[i16],
    fi: usize,
    st: &kiss_fft_state,
    N: i32,
    m2: i32,
) {
    let p: i32 = factors[fi] as i32;
    let m: i32 = factors[fi + 1] as i32;
    if m != 1 {
        kf_work(
            Fout,
            fstride.wrapping_mul(p as usize),
            factors,
            fi + 2,
            st,
            N * p,
            m,
        );
    }
    if st.shift > 0 {
        fstride <<= st.shift;
    }
    match p {
        2 => kf_bfly2(Fout, fstride, st, m, N, m2),
        4 => kf_bfly4(Fout, fstride, st, m, N, m2),
        3 => kf_bfly3(Fout, fstride, st, m, N, m2),
        5 => kf_bfly5(Fout, fstride, st, m, N, m2),
        _ => {}
    }
}

fn ki_work(
    Fout: &mut [kiss_fft_cpx],
    mut fstride: usize,
    factors: &[i16],
    fi: usize,
    st: &kiss_fft_state,
    N: i32,
    m2: i32,
) {
    let p: i32 = factors[fi] as i32;
    let m: i32 = factors[fi + 1] as i32;
    if m != 1 {
        ki_work(
            Fout,
            fstride.wrapping_mul(p as usize),
            factors,
            fi + 2,
            st,
            N * p,
            m,
        );
    }
    if st.shift > 0 {
        fstride <<= st.shift;
    }
    match p {
        2 => ki_bfly2(Fout, fstride, st, m, N, m2),
        4 => ki_bfly4(Fout, fstride, st, m, N, m2),
        3 => ki_bfly3(Fout, fstride, st, m as usize, N, m2),
        5 => ki_bfly5(Fout, fstride, st, m, N, m2),
        _ => {}
    }
}

fn compute_bitrev_table(
    mut Fout: i32,
    bitrev: &mut [i16],
    mut f: usize,
    fstride: usize,
    in_stride: i32,
    factors: &[i16],
    fi: usize,
) {
    let p: i32 = factors[fi] as i32;
    let m: i32 = factors[fi + 1] as i32;
    if m == 1 {
        let mut j: i32 = 0;
        while j < p {
            bitrev[f] = (Fout + j) as i16;
            f += fstride.wrapping_mul(in_stride as usize);
            j += 1;
        }
    } else {
        let mut j_0: i32 = 0;
        while j_0 < p {
            compute_bitrev_table(
                Fout,
                bitrev,
                f,
                fstride.wrapping_mul(p as usize),
                in_stride,
                factors,
                fi + 2,
            );
            f += fstride.wrapping_mul(in_stride as usize);
            Fout += m;
            j_0 += 1;
        }
    }
}

fn kf_factor(mut n: i32, facbuf: &mut [i16]) -> i32 {
    let mut p: i32 = 4;
    let mut pos = 0usize;
    loop {
        while n % p != 0 {
            match p {
                4 => p = 2,
                2 => p = 3,
                _ => p += 2,
            }
            if p > 32000 || p as celt_int32 * p as celt_int32 > n as celt_int32 {
                p = n;
            }
        }
        n /= p;
        if p > 5 {
            return 0;
        }
        facbuf[pos] = p as celt_int16;
        pos += 1;
        facbuf[pos] = n as celt_int16;
        pos += 1;
        if !(n > 1) {
            break;
        }
    }
    1
}

fn compute_twiddles(twiddles: &mut [kiss_twiddle_cpx], nfft: i32) {
    let mut i: i32 = 0;
    while i < nfft {
        let pi: f64 = 3.14159265358979323846264338327f64;
        let phase: f64 = -(2 as f64) * pi / nfft as f64 * i as f64;
        twiddles[i as usize].r = crate::sys::rt::cos(phase) as f32;
        twiddles[i as usize].i = crate::sys::rt::sin(phase) as f32;
        i += 1;
    }
}

pub fn kiss_fft_alloc_twiddles(
    nfft: i32,
    base: Option<&kiss_fft_state>,
) -> Option<kiss_fft_state> {
    let mut st = kiss_fft_state {
        nfft,
        scale: (1.0f64 / nfft as f64) as f32,
        shift: 0,
        factors: [0; 16],
        bitrev: vec![0; nfft as usize],
        twiddles: Vec::new(),
    };
    if let Some(base) = base {
        st.twiddles = base.twiddles.clone();
        st.shift = 0;
        while nfft << st.shift != base.nfft && st.shift < 32 {
            st.shift += 1;
        }
        if st.shift >= 32 {
            return None;
        }
    } else {
        st.twiddles = vec![kiss_twiddle_cpx { r: 0., i: 0. }; nfft as usize];
        compute_twiddles(&mut st.twiddles, nfft);
        st.shift = -1;
    }
    if kf_factor(nfft, &mut st.factors) == 0 {
        return None;
    }
    let factors = st.factors;
    compute_bitrev_table(
        0,
        &mut st.bitrev,
        0,
        1,
        1,
        &factors,
        0,
    );
    Some(st)
}

pub fn kiss_fft_alloc(nfft: i32) -> Option<kiss_fft_state> {
    kiss_fft_alloc_twiddles(nfft, None)
}

fn kiss_fft_stride(
    st: &kiss_fft_state,
    fin: &[kiss_fft_cpx],
    fout: &mut [kiss_fft_cpx],
    in_stride: i32,
) {
    let mut i: i32 = 0;
    while i < st.nfft {
        let b = st.bitrev[i as usize] as usize;
        fout[b] = fin[i as usize];
        fout[b].r *= st.scale;
        fout[b].i *= st.scale;
        i += 1;
    }
    kf_work(
        fout,
        1,
        &st.factors,
        0,
        st,
        1,
        1,
    );
    let _ = in_stride;
}

pub fn kiss_fft(
    cfg: &kiss_fft_state,
    fin: &[kiss_fft_cpx],
    fout: &mut [kiss_fft_cpx],
) {
    kiss_fft_stride(cfg, fin, fout, 1);
}

fn kiss_ifft_stride(
    st: &kiss_fft_state,
    fin: &[kiss_fft_cpx],
    fout: &mut [kiss_fft_cpx],
    in_stride: i32,
) {
    let mut i: i32 = 0;
    while i < st.nfft {
        let b = st.bitrev[i as usize] as usize;
        fout[b] = fin[i as usize];
        i += 1;
    }
    ki_work(
        fout,
        1,
        &st.factors,
        0,
        st,
        1,
        1,
    );
    let _ = in_stride;
}

pub fn kiss_ifft(
    cfg: &kiss_fft_state,
    fin: &[kiss_fft_cpx],
    fout: &mut [kiss_fft_cpx],
) {
    kiss_ifft_stride(cfg, fin, fout, 1);
}
