//! MDCT and window sequences (Annexe A / §7).
//!
//! Long blocks: `N` coefficients, `2N`-sample window. Short blocks:
//! `Ns = N/8` coefficients, `2Ns`-sample window, eight per frame. The
//! transition windows use the standard centred alignment (`448` samples at
//! `N = 1024`).

use std::f64::consts::PI;

use crate::fft::{fft_with, Complex, FftTables};

/// Precomputed twiddles for one MDCT size.
#[derive(Debug, Clone)]
pub struct MdctTables {
    pre: Vec<Complex>,
    post: Vec<Complex>,
    fft: FftTables,
}

impl MdctTables {
    pub fn new(n: usize) -> Self {
        let m = 2 * n;
        let pre = (0..m)
            .map(|i| {
                let angle = -PI * i as f64 / m as f64;
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        let beta_scale = PI / n as f64 * ((n as f64 + 1.0) / 2.0);
        let post = (0..n)
            .map(|k| {
                let angle = beta_scale * (k as f64 + 0.5);
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        Self {
            pre,
            post,
            fft: FftTables::new(m),
        }
    }
}

/// Forward MDCT with precomputed tables and caller-provided scratch buffers.
/// `buf` must have length `2N` and `out` length `N`.
pub fn mdct_into(input: &[f64], tables: &MdctTables, buf: &mut [Complex], out: &mut [f64]) {
    let m = input.len();
    let n = m / 2;
    assert!(m >= 2 && m % 2 == 0, "input length must be even");
    debug_assert_eq!(tables.pre.len(), m);
    debug_assert_eq!(tables.post.len(), n);
    debug_assert_eq!(buf.len(), m);
    debug_assert_eq!(out.len(), n);
    for (i, &x) in input.iter().enumerate() {
        let t = tables.pre[i];
        buf[i] = Complex::new(x * t.re, x * t.im);
    }
    fft_with(buf, &tables.fft);
    for (k, slot) in out.iter_mut().enumerate() {
        let e = tables.post[k];
        let b = buf[k];
        *slot = e.re * b.re + e.im * b.im;
    }
}

/// Forward MDCT with precomputed tables.
pub fn mdct_with(input: &[f64], tables: &MdctTables) -> Vec<f64> {
    let n = input.len() / 2;
    let mut buf = vec![Complex::ZERO; 2 * n];
    let mut out = vec![0.0; n];
    mdct_into(input, tables, &mut buf, &mut out);
    out
}

/// Forward MDCT: `2N` windowed samples in, `N` coefficients out.
pub fn mdct(input: &[f64]) -> Vec<f64> {
    mdct_with(input, &MdctTables::new(input.len() / 2))
}

/// Precomputed twiddles for one IMDCT size.
#[derive(Debug, Clone)]
pub struct ImdctTables {
    beta: Vec<Complex>,
    phase: Vec<Complex>,
    scale: f64,
    fft: FftTables,
}

impl ImdctTables {
    pub fn new(n: usize) -> Self {
        let m = 2 * n;
        let beta_scale = PI / n as f64 * ((n as f64 + 1.0) / 2.0);
        let beta = (0..n)
            .map(|k| {
                let angle = beta_scale * (k as f64 + 0.5);
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        let phase = (0..m)
            .map(|i| {
                let angle = PI * i as f64 / m as f64;
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        Self {
            beta,
            phase,
            scale: 2.0 / n as f64,
            fft: FftTables::new(m),
        }
    }
}

/// Inverse MDCT with precomputed tables and caller-provided scratch buffers.
/// `buf` and `out` must both have length `2N`.
pub fn imdct_into(spectrum: &[f64], tables: &ImdctTables, buf: &mut [Complex], out: &mut [f64]) {
    let n = spectrum.len();
    let m = 2 * n;
    debug_assert_eq!(tables.beta.len(), n);
    debug_assert_eq!(tables.phase.len(), m);
    debug_assert_eq!(buf.len(), m);
    debug_assert_eq!(out.len(), m);
    buf.fill(Complex::ZERO);
    for (k, &x) in spectrum.iter().enumerate() {
        let t = tables.beta[k];
        buf[k] = Complex::new(x * t.re, x * t.im).conj();
    }
    fft_with(buf, &tables.fft);
    for (i, slot) in out.iter_mut().enumerate() {
        let e = tables.phase[i];
        let b = buf[i];
        *slot = tables.scale * (e.re * b.re + e.im * b.im);
    }
}

/// Inverse MDCT with precomputed tables: `N` coefficients in, `2N` samples out.
pub fn imdct_with(spectrum: &[f64], tables: &ImdctTables) -> Vec<f64> {
    let m = 2 * spectrum.len();
    let mut buf = vec![Complex::ZERO; m];
    let mut out = vec![0.0; m];
    imdct_into(spectrum, tables, &mut buf, &mut out);
    out
}

/// Inverse MDCT: `N` coefficients in, `2N` samples out (before windowing).
pub fn imdct(spectrum: &[f64]) -> Vec<f64> {
    imdct_with(spectrum, &ImdctTables::new(spectrum.len()))
}

/// The four block types of §7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSequence {
    OnlyLong,
    LongStart,
    EightShort,
    LongStop,
}

impl WindowSequence {
    pub fn is_short(self) -> bool {
        matches!(self, Self::EightShort)
    }
}

/// `W_LONG[i] = sin(pi/(2N) (i + 1/2))`.
fn sine_window(len: usize) -> Vec<f64> {
    (0..len)
        .map(|i| (PI / len as f64 * (i as f64 + 0.5)).sin())
        .collect()
}

/// Offset of the first short window: `N/2 - Ns/2` (§7.2).
pub fn short_offset(n: usize) -> usize {
    let ns = n / 8;
    n / 2 - ns / 2
}

/// Build the length-`2N` window for a long sequence (§7.3).
///
/// `EightShort` is not a long window; use [`short_window`] for the short
/// blocks.
pub fn long_window(seq: WindowSequence, n: usize) -> Vec<f64> {
    assert!(n % 8 == 0 && n >= 16, "N must be a multiple of 8");
    let ns = n / 8;
    let mid = short_offset(n);
    let long = sine_window(2 * n);
    let short = sine_window(2 * ns);
    let mut w = vec![0.0; 2 * n];
    match seq {
        WindowSequence::OnlyLong => w.copy_from_slice(&long),
        WindowSequence::LongStart => {
            w[..n].copy_from_slice(&long[..n]);
            for slot in w.iter_mut().take(n + mid).skip(n) {
                *slot = 1.0;
            }
            for m in 0..ns {
                // cos(pi/(2Ns)(m+1/2)) = short[Ns + m] with the sine window.
                w[n + mid + m] = short[ns + m];
            }
            // The remaining samples stay 0.
        }
        WindowSequence::LongStop => {
            for (m, &s) in short[..ns].iter().enumerate() {
                w[mid + m] = s;
            }
            for slot in w.iter_mut().take(n).skip(mid + ns) {
                *slot = 1.0;
            }
            w[n..].copy_from_slice(&long[n..]);
        }
        WindowSequence::EightShort => panic!("EightShort has no long window"),
    }
    w
}

/// The length-`2Ns` sine window used by each short block.
pub fn short_window(n: usize) -> Vec<f64> {
    let ns = n / 8;
    sine_window(2 * ns)
}

/// Analysis/synthesis round trip through a sequence of blocks, with
/// overlap-add. Used to exercise TDAC.
///
/// Returns a buffer the same length as `signal`. The region
/// `[N, (frames-1)*N)` is fully reconstructed when the first and last
/// sequence entries are long.
pub fn render(signal: &[f64], sequences: &[WindowSequence], n: usize) -> Vec<f64> {
    assert!(n % 8 == 0 && n >= 16);
    let ns = n / 8;
    let mid = short_offset(n);
    let mut out = vec![0.0; signal.len()];
    for (frame, &seq) in sequences.iter().enumerate() {
        let base = frame * n;
        if seq.is_short() {
            let win = short_window(n);
            for j in 0..8 {
                let start = base + mid + j * ns;
                let mut buf = vec![0.0; 2 * ns];
                for i in 0..2 * ns {
                    buf[i] = signal[start + i] * win[i];
                }
                let spec = mdct(&buf);
                let y = imdct(&spec);
                for i in 0..2 * ns {
                    out[start + i] += y[i] * win[i];
                }
            }
        } else {
            let win = long_window(seq, n);
            let mut buf = vec![0.0; 2 * n];
            for i in 0..2 * n {
                buf[i] = signal[base + i] * win[i];
            }
            let spec = mdct(&buf);
            let y = imdct(&spec);
            for i in 0..2 * n {
                out[base + i] += y[i] * win[i];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo_random(len: usize, seed: u64) -> Vec<f64> {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((x >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
            })
            .collect()
    }

    fn mdct_direct(input: &[f64]) -> Vec<f64> {
        let n = input.len() / 2;
        let mut out = vec![0.0; n];
        for (k, slot) in out.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (i, &x) in input.iter().enumerate() {
                let angle = PI / n as f64 * (i as f64 + 0.5 + n as f64 / 2.0) * (k as f64 + 0.5);
                sum += x * angle.cos();
            }
            *slot = sum;
        }
        out
    }

    fn imdct_direct(spectrum: &[f64]) -> Vec<f64> {
        let n = spectrum.len();
        let mut out = vec![0.0; 2 * n];
        for (i, slot) in out.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (k, &x) in spectrum.iter().enumerate() {
                let angle = PI / n as f64 * (i as f64 + 0.5 + n as f64 / 2.0) * (k as f64 + 0.5);
                sum += x * angle.cos();
            }
            *slot = 2.0 / n as f64 * sum;
        }
        out
    }

    #[test]
    fn mdct_matches_direct_formula() {
        for &n in &[8usize, 16, 64] {
            let input = pseudo_random(2 * n, 0x1234 + n as u64);
            let fast = mdct(&input);
            let slow = mdct_direct(&input);
            for (a, b) in fast.iter().zip(slow.iter()) {
                assert!((a - b).abs() < 1e-9, "n={n}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn imdct_matches_direct_formula() {
        for &n in &[8usize, 16, 64] {
            let spectrum = pseudo_random(n, 0x5678 + n as u64);
            let fast = imdct(&spectrum);
            let slow = imdct_direct(&spectrum);
            for (a, b) in fast.iter().zip(slow.iter()) {
                assert!((a - b).abs() < 1e-9, "n={n}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn tdac_only_long() {
        let n = 1024;
        let frames = 6;
        let signal = pseudo_random(frames * n + 2 * n, 0xAAAA);
        let seq = vec![WindowSequence::OnlyLong; frames];
        let out = render(&signal, &seq, n);
        for i in n..(frames - 1) * n {
            assert!(
                (out[i] - signal[i]).abs() < 1e-8,
                "sample {i}: {} vs {}",
                out[i],
                signal[i]
            );
        }
    }

    #[test]
    fn tdac_short_transition() {
        let n = 1024;
        let seq = [
            WindowSequence::OnlyLong,
            WindowSequence::LongStart,
            WindowSequence::EightShort,
            WindowSequence::LongStop,
            WindowSequence::OnlyLong,
            WindowSequence::OnlyLong,
        ];
        let signal = pseudo_random(seq.len() * n + 2 * n, 0xBBBB);
        let out = render(&signal, &seq, n);
        for i in n..(seq.len() - 1) * n {
            assert!(
                (out[i] - signal[i]).abs() < 1e-8,
                "sample {i}: {} vs {}",
                out[i],
                signal[i]
            );
        }
    }

    #[test]
    fn tdac_multiple_short_frames() {
        let n = 1024;
        let seq = [
            WindowSequence::OnlyLong,
            WindowSequence::LongStart,
            WindowSequence::EightShort,
            WindowSequence::EightShort,
            WindowSequence::LongStop,
            WindowSequence::OnlyLong,
        ];
        let signal = pseudo_random(seq.len() * n + 2 * n, 0xCCCC);
        let out = render(&signal, &seq, n);
        for i in n..(seq.len() - 1) * n {
            assert!(
                (out[i] - signal[i]).abs() < 1e-8,
                "sample {i}: {} vs {}",
                out[i],
                signal[i]
            );
        }
    }

    #[test]
    fn window_tdac_condition() {
        let n = 64;
        let long = sine_window(2 * n);
        for i in 0..n {
            let sum = long[i] * long[i] + long[i + n] * long[i + n];
            assert!((sum - 1.0).abs() < 1e-12, "long-long at {i}: {sum}");
        }
    }
}
