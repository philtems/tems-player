use std::f64::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// Half-length inverse MDCT used by TwinVQ.
///
/// FFmpeg exposes this transform as `AV_TX_FLOAT_MDCT` with `inv = 1` and the
/// default (half-length) output.  The transform consumes exactly `len` spectral
/// coefficients and produces `len` samples; the redundant second half of a
/// normal IMDCT is reconstructed by the windowing code.
#[derive(Clone)]
pub(crate) struct Imdct {
    len: usize,
    fft: Arc<dyn Fft<f32>>,
    input: Vec<Complex<f32>>,
    pre: Vec<Complex<f32>>,
    post: Vec<Complex<f32>>,
    scale: f32,
}

impl Imdct {
    pub(crate) fn new(len: usize, scale: f32) -> Self {
        assert!(len > 0 && len % 2 == 0);
        let fft_len = len * 2;
        let fft = FftPlanner::<f32>::new().plan_fft_forward(fft_len);

        let mut pre = Vec::with_capacity(len);
        let mut post = Vec::with_capacity(len);
        for n in 0..len {
            let a = PI * n as f64 / (2.0 * len as f64);
            pre.push(Complex::new(a.cos() as f32, -a.sin() as f32));
            let b = PI * (2 * n + 1) as f64 / (4.0 * len as f64);
            post.push(Complex::new(b.cos() as f32, -b.sin() as f32));
        }

        Self {
            len,
            fft,
            input: vec![Complex::new(0.0, 0.0); fft_len],
            pre,
            post,
            scale,
        }
    }

    /// `input` and `output` must both contain `len` samples.  They may alias.
    pub(crate) fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let len = self.len;
        assert!(input.len() >= len);
        assert!(output.len() >= len);

        for n in 0..len {
            let value = input[n];
            let twiddle = self.pre[n];
            self.input[n] = Complex::new(value * twiddle.re, value * twiddle.im);
        }
        for value in &mut self.input[len..] {
            *value = Complex::new(0.0, 0.0);
        }

        self.fft.process(&mut self.input);

        // DCT-IV: C[k] = Re{ exp(-i*pi*(2k+1)/(4M)) * FFT(z)[k] }.
        // FFmpeg's half-length IMDCT output is:
        //   out[i]     = scale * C[M-1-i], i in 0..M/2
        //   out[i+M/2] = scale * C[M/2-1-i], i in 0..M/2
        let half = len / 2;
        for i in 0..half {
            let k = len - 1 - i;
            let z = self.input[k];
            let tw = self.post[k];
            output[i] = self.scale * (z.re * tw.re - z.im * tw.im);
        }
        for i in 0..half {
            let k = half - 1 - i;
            let z = self.input[k];
            let tw = self.post[k];
            output[half + i] = self.scale * (z.re * tw.re - z.im * tw.im);
        }
    }
}

/// Forward DCT-IV, the analysis transform paired with [`Imdct`].
///
/// The decoder's inverse MDCT is `t = scale * reverse(DCT-IV(X))`.  The
/// encoder therefore only needs `DCT-IV` to recover `X` from a desired
/// time-domain buffer `t`.
#[derive(Clone)]
#[cfg(feature = "encode")]
pub(crate) struct Dct4 {
    len: usize,
    fft: Arc<dyn Fft<f32>>,
    input: Vec<Complex<f32>>,
    pre: Vec<Complex<f32>>,
    post: Vec<Complex<f32>>,
}

#[cfg(feature = "encode")]
impl Dct4 {
    pub(crate) fn new(len: usize) -> Self {
        assert!(len > 0 && len % 2 == 0);
        let fft_len = len * 2;
        let fft = FftPlanner::<f32>::new().plan_fft_forward(fft_len);

        let mut pre = Vec::with_capacity(len);
        let mut post = Vec::with_capacity(len);
        for n in 0..len {
            let a = PI * n as f64 / (2.0 * len as f64);
            pre.push(Complex::new(a.cos() as f32, -a.sin() as f32));
            let b = PI * (2 * n + 1) as f64 / (4.0 * len as f64);
            post.push(Complex::new(b.cos() as f32, -b.sin() as f32));
        }

        Self {
            len,
            fft,
            input: vec![Complex::new(0.0, 0.0); fft_len],
            pre,
            post,
        }
    }

    /// Computes `C[k] = sum_j input[j] * cos(pi/M * (j + 1/2) * (k + 1/2))`.
    pub(crate) fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let len = self.len;
        assert!(input.len() >= len);
        assert!(output.len() >= len);

        for n in 0..len {
            let value = input[n];
            let twiddle = self.pre[n];
            self.input[n] = Complex::new(value * twiddle.re, value * twiddle.im);
        }
        for value in &mut self.input[len..] {
            *value = Complex::new(0.0, 0.0);
        }

        self.fft.process(&mut self.input);

        for k in 0..len {
            let z = self.input[k];
            let tw = self.post[k];
            output[k] = z.re * tw.re - z.im * tw.im;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "decode")]
    fn naive(input: &[f32], scale: f32) -> Vec<f32> {
        let m = input.len();
        let n = m / 2;
        let phase = PI / (4.0 * m as f64);
        let mut out = vec![0.0f32; m];
        for i in 0..n {
            let i_d = phase * (4 * n - 2 * i - 1) as f64;
            let i_u = phase * (3 * m + 2 * i + 1) as f64;
            let mut sum_d = 0.0f64;
            let mut sum_u = 0.0f64;
            for (j, &x) in input.iter().enumerate() {
                let a = (2 * j + 1) as f64;
                sum_d += x as f64 * (a * i_d).cos();
                sum_u += x as f64 * (a * i_u).cos();
            }
            out[i] = (sum_d * scale as f64) as f32;
            out[i + n] = (-sum_u * scale as f64) as f32;
        }
        out
    }

    #[cfg(feature = "encode")]
    fn naive_dct4(input: &[f32]) -> Vec<f32> {
        let m = input.len();
        let mut out = vec![0.0f32; m];
        for k in 0..m {
            let mut sum = 0.0f64;
            for (j, &x) in input.iter().enumerate() {
                let phase = PI * (2 * j + 1) as f64 * (2 * k + 1) as f64 / (4.0 * m as f64);
                sum += x as f64 * phase.cos();
            }
            out[k] = sum as f32;
        }
        out
    }

    #[cfg(feature = "encode")]
    #[test]
    fn fast_dct4_matches_naive() {
        for &len in &[32usize, 64, 128, 256, 512, 1024, 2048] {
            let mut tx = Dct4::new(len);
            let input: Vec<f32> = (0..len)
                .map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0)
                .collect();
            let mut got = vec![0.0; len];
            tx.process(&input, &mut got);
            let want = naive_dct4(&input);
            let mut max_err = 0.0f32;
            for (a, b) in got.iter().zip(&want) {
                max_err = max_err.max((a - b).abs());
            }
            assert!(max_err < 2e-2, "len {len}: max error {max_err}");
        }
    }

    #[cfg(feature = "decode")]
    #[test]
    fn fast_imdct_matches_naive() {
        for &len in &[32usize, 64, 128, 256, 512, 1024, 2048] {
            let scale = -((1.0f32 / len as f32).sqrt()) / (1 << 15) as f32;
            let mut tx = Imdct::new(len, scale);
            let input: Vec<f32> = (0..len)
                .map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0)
                .collect();
            let mut got = vec![0.0; len];
            tx.process(&input, &mut got);
            let want = naive(&input, scale);
            let mut max_err = 0.0f32;
            for (a, b) in got.iter().zip(&want) {
                max_err = max_err.max((a - b).abs());
            }
            assert!(max_err < 2e-5, "len {len}: max error {max_err}");
        }
    }
}
