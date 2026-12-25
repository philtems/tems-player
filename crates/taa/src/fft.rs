//! Shared complex FFT.
//!
//! Used by the MDCT (and available for a separate psychoacoustic analysis).
//! Unnormalised forward transform with the `e^{-i 2 pi nk / size}` sign.

use std::f64::consts::PI;

/// A complex number, kept local so the crate has no dependency.
#[derive(Clone, Copy, Debug, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }
}

impl std::ops::Add for Complex {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl std::ops::Sub for Complex {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl std::ops::Mul for Complex {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re * rhs.re - self.im * rhs.im,
            self.re * rhs.im + self.im * rhs.re,
        )
    }
}

/// Precomputed bit-reversal permutation and twiddle roots.
#[derive(Debug, Clone)]
pub struct FftTables {
    n: usize,
    bitrev: Vec<usize>,
    roots: Vec<Complex>,
}

impl FftTables {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two(), "FFT size must be a power of two");
        let bits = n.trailing_zeros();
        let bitrev = (0..n)
            .map(|i| (i.reverse_bits() >> (usize::BITS - bits)) as usize)
            .collect();
        let roots = (0..n / 2)
            .map(|j| {
                let angle = -2.0 * PI * j as f64 / n as f64;
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        Self { n, bitrev, roots }
    }

    pub fn len(&self) -> usize {
        self.n
    }
}

/// In-place radix-2 FFT with precomputed tables.
pub fn fft_with(buf: &mut [Complex], tables: &FftTables) {
    let n = buf.len();
    assert_eq!(n, tables.n, "FFT size does not match its tables");
    for i in 0..n {
        let j = tables.bitrev[i];
        if i < j {
            buf.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let stride = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let w = tables.roots[k * stride];
                let u = buf[start + k];
                let v = buf[start + k + len / 2] * w;
                buf[start + k] = u + v;
                buf[start + k + len / 2] = u - v;
            }
        }
        len <<= 1;
    }
}

/// In-place radix-2 FFT, unnormalised.
pub fn fft(buf: &mut [Complex]) {
    let tables = FftTables::new(buf.len());
    fft_with(buf, &tables);
}

/// Power spectrum of a real signal, zero-padded imaginary part.
///
/// Returns `len/2 + 1` non-negative energies.
pub fn real_power_spectrum(input: &[f64]) -> Vec<f64> {
    let mut buf: Vec<Complex> = input.iter().map(|&x| Complex::new(x, 0.0)).collect();
    fft(&mut buf);
    let half = input.len() / 2;
    (0..=half)
        .map(|k| {
            let c = buf[k];
            c.re * c.re + c.im * c.im
        })
        .collect()
}
