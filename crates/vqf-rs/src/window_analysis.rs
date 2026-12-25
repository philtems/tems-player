//! Forward analysis for the TwinVQ window sequences.
//!
//! The long-frame analysis lives in `encoder.rs` because it is expressed as
//! the inverse of the decoder's lapped synthesis.  Short blocks also use a
//! lifting analysis in `encoder.rs`, because the decoder's short synthesis
//! is not a plain MDCT.  This module keeps the long-start, long-stop and
//! long-medium transition transforms.
//!
//! [`TransitionAnalyzer`] owns the window tables and scratch buffers: they
//! only depend on the mode, so they are built once instead of once per
//! transition frame and channel.

use std::f64::consts::PI;

use crate::mdct::Dct4;

/// Forward MDCT with `2N` inputs and `N` outputs, matching the reference
/// formula used by the transition analysis:
///
/// ```text
/// out[i] = 1/N * sum_j in[j] * cos(pi/N (i + 1/2) (j + N/2 + 1/2))
/// ```
///
/// The direct evaluation is O(N^2).  Splitting the cosine with
/// `pi/N (i+1/2)(j+N/2+1/2) = A + pi/4 (2i+1)` where
/// `A = pi/(4N) (2i+1)(2j+1)` shows that the sum is a rotation of a
/// DCT-IV and a DST-IV.  Both reduce to a single length-`N` DCT-IV after
/// folding the `2N` input samples:
///
/// ```text
/// y[m] = x[m] - x[2N-1-m]      (feeds the DCT-IV)
/// z[m] = x[m] + x[2N-1-m]      (feeds the DST-IV)
/// S[k] = (-1)^k * DCT-IV(reverse(z))[k]
/// out[k] = (cos B_k * C[k] - sin B_k * S[k]) / N,  B_k = pi/4 (2k+1)
/// ```
///
/// This keeps the exact same coefficients as the reference sum while
/// replacing the O(N^2) loop with two O(N log N) transforms (Lot 4).
pub(crate) struct FastMdct {
    half: usize,
    dct: Dct4,
    folded: Vec<f32>,
    summed: Vec<f32>,
    reversed: Vec<f32>,
    cos_b: Vec<f64>,
    sin_b: Vec<f64>,
    out_c: Vec<f32>,
    out_s: Vec<f32>,
}

impl FastMdct {
    pub(crate) fn new(len: usize) -> Self {
        assert!(len > 0 && len % 2 == 0);
        let half = len / 2;
        let cos_b: Vec<f64> = (0..half)
            .map(|k| (PI * (2 * k + 1) as f64 / 4.0).cos())
            .collect();
        let sin_b: Vec<f64> = (0..half)
            .map(|k| (PI * (2 * k + 1) as f64 / 4.0).sin())
            .collect();
        Self {
            half,
            dct: Dct4::new(half),
            folded: vec![0.0; half],
            summed: vec![0.0; half],
            reversed: vec![0.0; half],
            cos_b,
            sin_b,
            out_c: vec![0.0; half],
            out_s: vec![0.0; half],
        }
    }

    /// `input` must hold `2N` samples, `output` is filled with `N`
    /// coefficients.  This is the same transform as the O(N^2) reference.
    pub(crate) fn process(&mut self, input: &[f64], output: &mut [f64]) {
        let n = self.half;
        assert!(input.len() >= 2 * n);
        assert!(output.len() >= n);

        for m in 0..n {
            let head = input[m];
            let tail = input[2 * n - 1 - m];
            self.folded[m] = (head - tail) as f32;
            self.summed[m] = (head + tail) as f32;
        }

        self.dct.process(&self.folded, &mut self.out_c);

        for m in 0..n {
            self.reversed[m] = self.summed[n - 1 - m];
        }
        self.dct.process(&self.reversed, &mut self.out_s);

        let inv_n = 1.0 / n as f64;
        for k in 0..n {
            let s = if k % 2 == 0 {
                self.out_s[k] as f64
            } else {
                -(self.out_s[k] as f64)
            };
            output[k] = inv_n * (self.cos_b[k] * self.out_c[k] as f64 - self.sin_b[k] * s);
        }
    }
}

pub(crate) struct TransitionAnalyzer {
    frame_size: usize,
    short_sub: usize,
    medium_block: usize,
    window_long: Vec<f64>,
    window_short: Vec<f64>,
    window_medium: Vec<f64>,
    input: Vec<f64>,
    windowed: Vec<f64>,
    spectrum: Vec<f64>,
    transform: FastMdct,
}

impl TransitionAnalyzer {
    pub(crate) fn new(frame_size: usize, short_sub: usize, medium_block: usize) -> Self {
        let nshort = frame_size / short_sub.max(1);
        let medium_block = medium_block.clamp(1, frame_size);
        let window_long: Vec<f64> = (0..frame_size)
            .map(|i| ((i as f64 + 0.5) * PI / (2.0 * frame_size as f64)).sin())
            .collect();
        let window_short: Vec<f64> = (0..nshort)
            .map(|i| ((i as f64 + 0.5) * PI / (2.0 * nshort as f64)).sin())
            .collect();
        let window_medium: Vec<f64> = (0..medium_block)
            .map(|i| ((i as f64 + 0.5) * PI / (2.0 * medium_block as f64)).sin())
            .collect();
        Self {
            frame_size,
            short_sub,
            medium_block,
            window_long,
            window_short,
            window_medium,
            input: vec![0.0f64; 2 * frame_size],
            windowed: vec![0.0f64; 2 * frame_size],
            spectrum: vec![0.0f64; frame_size],
            transform: FastMdct::new(2 * frame_size),
        }
    }

    fn fill_input(&mut self, previous: &[f32], current: &[f32]) {
        let frame_size = self.frame_size;
        self.input.fill(0.0);
        for (i, &value) in previous.iter().take(frame_size).enumerate() {
            self.input[i] = value as f64;
        }
        for (i, &value) in current.iter().take(frame_size).enumerate() {
            self.input[frame_size + i] = value as f64;
        }
    }

    /// Computes the spectrum of a `LONG_START_SEQUENCE` frame.
    ///
    /// The analysis window is long at the beginning and short at the end, the
    /// mirror image of [`Self::long_stop`].  Ported from `buffer2freq` in the
    /// MPEG-4 reference software; using the long-frame analysis here would
    /// make the encoder's window disagree with the decoder's start window.
    pub(crate) fn long_start(&mut self, previous: &[f32], current: &[f32], out: &mut [f32]) {
        let frame_size = self.frame_size;
        let nshort = frame_size / self.short_sub.max(1);
        let nflat = (frame_size - nshort) / 2;
        self.fill_input(previous, current);
        self.windowed.fill(0.0);

        // First half: normal long analysis window.
        for i in 0..frame_size {
            self.windowed[i] = self.input[i] * self.window_long[i];
        }
        // Second half: flat part, then the falling half of the short window,
        // then a zero tail.
        let flat_end = frame_size + nflat;
        self.windowed[frame_size..flat_end].copy_from_slice(&self.input[frame_size..flat_end]);
        for i in 0..nshort {
            self.windowed[flat_end + i] =
                self.input[flat_end + i] * self.window_short[nshort - 1 - i];
        }

        self.transform.process(&self.windowed, &mut self.spectrum);
        for (slot, &value) in out.iter_mut().zip(&self.spectrum) {
            *slot = value as f32;
        }
    }

    /// Computes the spectrum of a `LONG_MEDIUM` transition frame.
    ///
    /// The window is long over the previous block, then flat, then a medium
    /// window over the end of the current block, then a zero tail.
    pub(crate) fn long_medium(&mut self, previous: &[f32], current: &[f32], out: &mut [f32]) {
        let frame_size = self.frame_size;
        let medium_block = self.medium_block;
        let nflat = (frame_size - medium_block) / 2;
        self.fill_input(previous, current);
        self.windowed.fill(0.0);

        for i in 0..frame_size {
            self.windowed[i] = self.input[i] * self.window_long[i];
        }
        let flat_end = frame_size + nflat;
        self.windowed[frame_size..flat_end].copy_from_slice(&self.input[frame_size..flat_end]);
        for i in 0..medium_block {
            self.windowed[flat_end + i] =
                self.input[flat_end + i] * self.window_medium[medium_block - 1 - i];
        }

        self.transform.process(&self.windowed, &mut self.spectrum);
        for (slot, &value) in out.iter_mut().zip(&self.spectrum) {
            *slot = value as f32;
        }
    }

    /// Computes the spectrum of a `LONG_STOP_SEQUENCE` frame.
    ///
    /// The analysis window is short at the beginning (transition out of the
    /// short blocks) and long at the end.  Ported from `buffer2freq` in the
    /// MPEG-4 reference software.
    pub(crate) fn long_stop(&mut self, previous: &[f32], current: &[f32], out: &mut [f32]) {
        let frame_size = self.frame_size;
        let nshort = frame_size / self.short_sub.max(1);
        let nflat = (frame_size - nshort) / 2;
        self.fill_input(previous, current);
        self.windowed.fill(0.0);

        for i in 0..nshort {
            self.windowed[nflat + i] = self.input[nflat + i] * self.window_short[i];
        }
        self.windowed[nflat + nshort..frame_size]
            .copy_from_slice(&self.input[nflat + nshort..frame_size]);
        for i in 0..frame_size {
            self.windowed[frame_size + i] =
                self.input[frame_size + i] * self.window_long[frame_size - 1 - i];
        }

        self.transform.process(&self.windowed, &mut self.spectrum);
        for (slot, &value) in out.iter_mut().zip(&self.spectrum) {
            *slot = value as f32;
        }
    }
}

/// Reference MDCT: `out[i] = 1/N * sum_j in[j] cos(pi/N (i+1/2)(j+N/2+1/2))`.
///
/// Only used by the tests to pin [`FastMdct`] to the direct evaluation.
#[cfg(test)]
fn mdct_reference(input: &[f64], output: &mut [f64]) {
    let n = output.len();
    let phi = PI / n as f64;
    let half = 0.5 * n as f64 + 0.5;
    for (i, out) in output.iter_mut().enumerate() {
        let a = i as f64 + 0.5;
        let mut sum = 0.0f64;
        for (j, &value) in input.iter().enumerate() {
            sum += value * (phi * a * (j as f64 + half)).cos();
        }
        *out = sum / n as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_start_has_a_zero_tail() {
        let frame_size = 64usize;
        let short_sub = 4usize;
        let nshort = frame_size / short_sub;
        let nflat = (frame_size - nshort) / 2;
        let previous = vec![0.0f32; frame_size];
        let mut current = vec![0.0f32; frame_size];
        // First sample of the zeroed tail of the LONG_START window.
        current[nflat + nshort] = 1.0;

        let mut analyzer = TransitionAnalyzer::new(frame_size, short_sub, frame_size / 2);
        let mut spectrum = vec![0.0f32; frame_size];
        analyzer.long_start(&previous, &current, &mut spectrum);
        assert!(spectrum.iter().all(|value| value.abs() < 1e-12));
    }

    #[test]
    fn long_stop_has_a_zero_head() {
        let frame_size = 64usize;
        let short_sub = 4usize;
        let mut previous = vec![0.0f32; frame_size];
        previous[0] = 1.0;
        let current = vec![0.0f32; frame_size];

        let mut analyzer = TransitionAnalyzer::new(frame_size, short_sub, frame_size / 2);
        let mut spectrum = vec![0.0f32; frame_size];
        analyzer.long_stop(&previous, &current, &mut spectrum);
        assert!(spectrum.iter().all(|value| value.abs() < 1e-12));
    }

    /// Deterministic pseudo-random signal so the test is reproducible.
    fn test_signal(len: usize, seed: u32) -> Vec<f64> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 8) as f64 / (1u32 << 24) as f64) * 2.0 - 1.0
            })
            .collect()
    }

    #[test]
    fn fast_mdct_matches_reference() {
        for &total in &[64usize, 128, 256, 1024] {
            let input = test_signal(total, total as u32);
            let half = total / 2;

            let mut want = vec![0.0f64; half];
            mdct_reference(&input, &mut want);

            let mut transform = FastMdct::new(total);
            let mut got = vec![0.0f64; half];
            transform.process(&input, &mut got);

            let mut max_err = 0.0f64;
            for (a, b) in got.iter().zip(&want) {
                max_err = max_err.max((a - b).abs());
            }
            assert!(max_err < 1e-4, "len {total}: max error {max_err}");
        }
    }

    #[test]
    fn fast_mdct_is_linear() {
        // Quick sanity check: scaling the input scales the output, and the
        // transform of an all-zero input is exactly zero.
        let total = 128usize;
        let input = test_signal(total, 7);
        let mut transform = FastMdct::new(total);

        let mut base = vec![0.0f64; total / 2];
        transform.process(&input, &mut base);

        let scaled: Vec<f64> = input.iter().map(|value| value * 3.5).collect();
        let mut got = vec![0.0f64; total / 2];
        transform.process(&scaled, &mut got);
        for (a, b) in got.iter().zip(&base) {
            assert!((a - b * 3.5).abs() < 1e-4);
        }

        let mut zero = vec![0.0f64; total / 2];
        transform.process(&vec![0.0f64; total], &mut zero);
        assert!(zero.iter().all(|value| *value == 0.0));
    }
}
