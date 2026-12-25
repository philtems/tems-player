// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub type celt_word16 = f32;
pub type celt_word32 = f32;

pub fn _celt_lpc(
    _lpc: &mut [f32],
    ac: &[f32],
    p: i32,
) {
    let mut i: i32 = 0;
    let mut j: i32 = 0;
    let mut r: f32 = 0.;
    let mut error: f32 = ac[0];
    i = 0;
    while i < p {
        _lpc[i as usize] = 0.;
        i += 1;
    }
    if ac[0] != 0. {
        i = 0;
        while i < p {
            let mut rr: f32 = 0.;
            j = 0;
            while j < i {
                rr += (_lpc[j as usize] as f32 * ac[(i - j) as usize]) as f32;
                j += 1;
            }
            rr += ac[(i + 1) as usize];
            r = -(rr / error);
            _lpc[i as usize] = r;
            j = 0;
            while j < i + 1 >> 1 {
                let mut tmp1: f32 = 0.;
                let mut tmp2: f32 = 0.;
                tmp1 = _lpc[j as usize];
                tmp2 = _lpc[(i - 1 - j) as usize];
                _lpc[j as usize] = tmp1 + r * tmp2;
                _lpc[(i - 1 - j) as usize] = tmp2 + r * tmp1;
                j += 1;
            }
            error = error - r * r * error;
            if error < 0.001f32 * ac[0] {
                break;
            }
            i += 1;
        }
    }
}

pub fn fir(
    x: &mut [f32],
    num: &[f32],
    N: i32,
    ord: i32,
    mem: &mut [f32],
) {
    let mut i: i32 = 0;
    let mut j: i32 = 0;
    i = 0;
    while i < N {
        let mut sum: f32 = x[i as usize];
        j = 0;
        while j < ord {
            sum += num[j as usize] * mem[j as usize];
            j += 1;
        }
        j = ord - 1;
        while j >= 1 {
            mem[j as usize] = mem[(j - 1) as usize];
            j -= 1;
        }
        mem[0] = x[i as usize];
        x[i as usize] = sum;
        i += 1;
    }
}

pub fn iir(
    x: &mut [f32],
    den: &[f32],
    N: i32,
    ord: i32,
    mem: &mut [f32],
) {
    let mut i: i32 = 0;
    let mut j: i32 = 0;
    i = 0;
    while i < N {
        let mut sum: f32 = x[i as usize];
        j = 0;
        while j < ord {
            sum -= den[j as usize] * mem[j as usize];
            j += 1;
        }
        j = ord - 1;
        while j >= 1 {
            mem[j as usize] = mem[(j - 1) as usize];
            j -= 1;
        }
        mem[0] = sum;
        x[i as usize] = sum;
        i += 1;
    }
}

pub fn _celt_autocorr(
    x: &[f32],
    ac: &mut [f32],
    window: &[f32],
    overlap: i32,
    mut lag: i32,
    n: i32,
) {
    let mut d: f32 = 0.;
    let mut i: i32 = 0;
    let mut xx: Vec<f32> = vec![0.; n as usize];
    i = 0;
    while i < n {
        xx[i as usize] = x[i as usize];
        i += 1;
    }
    i = 0;
    while i < overlap {
        xx[i as usize] = x[i as usize] * window[i as usize];
        xx[(n - i - 1) as usize] = x[(n - i - 1) as usize] * window[i as usize];
        i += 1;
    }
    while lag >= 0 {
        i = lag;
        d = 0.;
        while i < n {
            d += xx[i as usize] * xx[(i - lag) as usize];
            i += 1;
        }
        ac[lag as usize] = d;
        lag -= 1;
    }
    ac[0] += 10.;
}
