//! SBR polyphase QMF filterbanks: 32-band analysis and 64-band synthesis.
//!
//! The arithmetic mirrors the THOMSON mp3PRO filterbank (`sub_416ED0`,
//! `sub_417380`, and the fixed-point-free transform routines they call),
//! using the 640-coefficient prototype table from `docs/tables/`.

use std::f32::consts::PI;

use crate::sbr::tables::QMF_PROTO;

/// Complex QMF subband sample (real and imaginary components).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    pub fn add_assign(self, other: Self) -> Self {
        Self::new(self.re + other.re, self.im + other.im)
    }

    pub fn mul(self, other: Self) -> Self {
        Self::new(
            self.re * other.re - self.im * other.im,
            self.re * other.im + self.im * other.re,
        )
    }

    pub fn norm_sq(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
}

/// One QMF time row (up to 64 subbands).
pub type QmfRow = [Complex; 64];

/// Number of QMF time steps per 576-sample core frame (576 / 32 = 18).
pub const QMF_TIME_SLOTS: usize = 18;
/// Number of output samples per QMF time step at 64 bands.
pub const QMF_OUTPUT_SAMPLES_PER_SLOT: usize = 64;

#[derive(Debug, Clone)]
struct QmfTables {
    cos_tab: Vec<f32>,
    sin_tab: Vec<f32>,
    sin_tab2: Vec<f32>,
    win_cos: Vec<f32>,
    win_sin: Vec<f32>,
}

impl QmfTables {
    fn new(n: usize) -> Self {
        let half = n / 2;
        let angle_scale = if n == 32 { 0.75f64 } else { 1.0f64 };
        let scale = if n == 32 { 2.0f64 } else { 1.0f64 };
        let den = n as f64;
        let cos_tab = (0..half)
            .map(|i| ((i as f64 + 0.25) * PI as f64 / den).cos() as f32)
            .collect();
        let sin_tab = (0..half)
            .map(|i| ((i as f64 + 0.25) * PI as f64 / den).sin() as f32)
            .collect();
        let sin_tab2 = (0..=half)
            .map(|i| (i as f64 * PI as f64 / den).sin() as f32)
            .collect();
        let win_cos = (0..n)
            .map(|i| (((i as f64 + 0.5) * angle_scale * PI as f64 / den).cos() * scale) as f32)
            .collect();
        let win_sin = (0..n)
            .map(|i| (((i as f64 + 0.5) * angle_scale * PI as f64 / den).sin() * scale) as f32)
            .collect();
        Self {
            cos_tab,
            sin_tab,
            sin_tab2,
            win_cos,
            win_sin,
        }
    }
}

/// In-place `m`-point complex FFT on `2*m` interleaved floats (re, im pairs).
fn fft_interleaved_in_place(a: &mut [f32]) {
    let m = a.len() / 2;
    if m <= 1 {
        return;
    }
    let mut re: Vec<f32> = (0..m).map(|k| a[2 * k]).collect();
    let mut im: Vec<f32> = (0..m).map(|k| a[2 * k + 1]).collect();
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..m {
        let mut bit = m >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= m {
        let ang = -2.0 * PI as f64 / len as f64;
        let wlen_re = ang.cos() as f32;
        let wlen_im = ang.sin() as f32;
        let mut i = 0usize;
        while i < m {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            let half = len / 2;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let nw_re = w_re * wlen_re - w_im * wlen_im;
                let w_im_new = w_re * wlen_im + w_im * wlen_re;
                w_re = nw_re;
                w_im = w_im_new;
            }
            i += len;
        }
        len <<= 1;
    }
    for k in 0..m {
        a[2 * k] = re[k];
        a[2 * k + 1] = im[k];
    }
}

/// The `sub_417090` / `sub_417200` transform (kind 1 / kind 2).
fn harmonic_transform(a: &mut [f32], tables: &QmfTables, kind: u8) {
    let n = a.len();
    let v4 = n / 2;
    let v5 = v4 / 2;
    for j in 0..v5 {
        let l0 = a[2 * j];
        let l1 = a[2 * j + 1];
        let r0 = a[n - 1 - 2 * j];
        let r1 = a[n - 2 - 2 * j];
        let cj = tables.cos_tab[j];
        let sj = tables.sin_tab[j];
        let km = v4 - 1 - j;
        let cm = tables.cos_tab[km];
        let sm = tables.sin_tab[km];
        if kind == 1 {
            a[2 * j] = sj * r0 + cj * l0;
            a[2 * j + 1] = cj * r0 - sj * l0;
            a[n - 2 - 2 * j] = cm * r1 + sm * l1;
            a[n - 1 - 2 * j] = cm * l1 - sm * r1;
        } else {
            a[2 * j] = sj * r0 - cj * l0;
            a[2 * j + 1] = cj * r0 + sj * l0;
            a[n - 2 - 2 * j] = sm * l1 - cm * r1;
            a[n - 1 - 2 * j] = sm * r1 + cm * l1;
        }
    }
    fft_interleaved_in_place(a);
    let sin2 = &tables.sin_tab2;
    let mut v16 = sin2[0];
    let mut v17 = sin2[v4];
    for it in 0..v5 {
        let i0 = 2 * it;
        let i1 = n - 2 - 2 * it;
        let i2 = n - 1 - 2 * it;
        let v20 = a[i0];
        let v21 = a[i0 + 1];
        let v25 = a[i1];
        let v27 = a[i2];
        if kind == 1 {
            a[i0] = v16 * v21 + v17 * v20;
            a[i2] = v16 * v20 - v17 * v21;
            v16 = sin2[it + 1];
            v17 = sin2[v4 - 1 - it];
            a[i1] = v16 * v25 + v17 * v27;
            a[i0 + 1] = v17 * v25 - v16 * v27;
        } else {
            a[i2] = -(v21 * v16 + v20 * v17);
            a[i0] = -(v20 * v16 - v21 * v17);
            v16 = sin2[it + 1];
            v17 = sin2[v4 - 1 - it];
            a[i0 + 1] = -(v25 * v16 + v27 * v17);
            a[i1] = -(v25 * v17 - v27 * v16);
        }
    }
}

/// 32-band complex analysis QMF for the mp3PRO core signal.
#[derive(Debug, Clone)]
pub struct QmfAnalysis {
    tables: QmfTables,
    history: [f32; 288],
}

impl Default for QmfAnalysis {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfAnalysis {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tables: QmfTables::new(32),
            history: [0.0; 288],
        }
    }

    /// Analyze one core frame (`core_samples` = 576 samples) into 18 complex
    /// QMF rows. Bands 32..63 are left as zero for the high-frequency stage.
    #[must_use]
    pub fn analyze_frame(&mut self, core_samples: &[f32]) -> Vec<QmfRow> {
        let n = core_samples.len().min(576);
        let mut full = [0.0f32; 288 + 576];
        full[..288].copy_from_slice(&self.history);
        full[288..288 + n].copy_from_slice(&core_samples[..n]);
        let mut rows = vec![[Complex::ZERO; 64]; QMF_TIME_SLOTS];
        let proto = &QMF_PROTO;
        for (step, row) in rows.iter_mut().enumerate() {
            let window = &full[step * 32..step * 32 + 320];
            let mut buf = [0.0f32; 64];
            // Proto accesses 320 odd coefficients (1,3,...,639) over the
            // 320-sample window; the result is folded into 64 taps.
            for block in 0..5 {
                for j in 0..64 {
                    let v = window[64 * block + j] * proto[1 + 128 * block + 2 * j];
                    buf[63 - j] += v;
                }
            }
            let mut u = [0.0f32; 32];
            let mut w = [0.0f32; 32];
            for i in 0..32 {
                u[i] = buf[i] - buf[63 - i];
                w[i] = buf[i] + buf[63 - i];
            }
            harmonic_transform(&mut u, &self.tables, 1);
            harmonic_transform(&mut w, &self.tables, 2);
            for i in 0..32 {
                let wc = self.tables.win_cos[i];
                let ws = self.tables.win_sin[i];
                let re = u[i] * wc + w[i] * ws;
                let im = w[i] * wc - u[i] * ws;
                row[i] = Complex::new(re, im);
            }
        }
        // Keep the last 288 input samples for the next frame overlap.
        self.history
            .copy_from_slice(&full[full.len() - 288..]);
        rows
    }
}

/// 64-band synthesis QMF producing 1152 output samples per frame.
#[derive(Debug, Clone)]
pub struct QmfSynthesis {
    tables: QmfTables,
    history: [f32; 640],
}

impl Default for QmfSynthesis {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfSynthesis {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tables: QmfTables::new(64),
            history: [0.0; 640],
        }
    }

    #[must_use]
    pub fn reset(&mut self) {
        self.history = [0.0; 640];
    }

    /// Synthesize 18 QMF rows into 1152 PCM samples (float).
    ///
    /// `start_band` corresponds to `f_reduced[0]` and `end_band` to
    /// `f_reduced[N_reduced]`. Bands below `start_band` come from the core
    /// analysis; bands in `[start_band, end_band)` carry the SBR HF result;
    /// bands at or above `end_band` are muted.
    #[must_use]
    pub fn synthesize_frame(
        &mut self,
        grid: &[QmfRow],
        start_band: usize,
        end_band: usize,
    ) -> Vec<f32> {
        let n = 64usize;
        let mut out = Vec::with_capacity(QMF_TIME_SLOTS * n);
        let scale = -1.0f32 / 64.0f32;
        let mut buf = [0.0f32; 128];
        for row in grid.iter().take(QMF_TIME_SLOTS) {
            for i in 0..n {
                if i < start_band {
                    buf[i] = scale * row[i].re;
                    buf[n + i] = scale * row[i].im;
                } else {
                    buf[i] = 0.0;
                    buf[n + i] = 0.0;
                }
            }
            for i in start_band..end_band.min(n) {
                buf[i] += scale * row[i].re;
                buf[n + i] += scale * row[i].im;
            }
            {
                let (first, second) = buf.split_at_mut(n);
                harmonic_transform(first, &self.tables, 1);
                harmonic_transform(second, &self.tables, 2);
            }
            for i in 0..n / 2 {
                let a = buf[i];
                let b = buf[n + i];
                let c = buf[2 * n - 1 - i];
                let d = buf[n - 1 - i];
                buf[i] = a - b;
                buf[n - 1 - i] = d - c;
                buf[2 * n - 1 - i] = -(b + a);
                buf[n + i] = -(d + c);
            }
            // Convolve the transformed block with the 640-tap prototype in
            // the analysis/synthesis history.
            let proto = &QMF_PROTO;
            for block in 0..4 {
                let base = block * 2 * n;
                for j in 0..2 * n {
                    self.history[base + j] += proto[base + j] * buf[2 * n - 1 - j];
                }
            }
            for i in 0..n {
                self.history[512 + i] += proto[512 + i] * buf[2 * n - 1 - i];
            }
            for j in 0..n {
                out.push(self.history[639 - j] + buf[j] * proto[639 - j]);
            }
            // Shift history right by 64 samples (after producing output).
            let mut shifted = [0.0f32; 640];
            shifted[n..].copy_from_slice(&self.history[..640 - n]);
            self.history = shifted;
        }
        out
    }
}

/// 64-band complex analysis QMF used on the full-rate (encoder-side)
/// signal to estimate high-band energies for mp3PRO SBR.
#[derive(Debug, Clone)]
pub struct QmfAnalysis64 {
    tables: QmfTables,
    history: [f32; 576],
}

impl Default for QmfAnalysis64 {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfAnalysis64 {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tables: QmfTables::new(64),
            history: [0.0; 576],
        }
    }

    /// Analyze 1152 full-rate samples into 18 rows of 64 complex bands.
    #[must_use]
    pub fn analyze_frame(&mut self, samples: &[f32]) -> Vec<QmfRow> {
        let mut full = [0.0f32; 576 + 1152];
        full[..576].copy_from_slice(&self.history);
        let n = samples.len().min(1152);
        full[576..576 + n].copy_from_slice(&samples[..n]);
        let mut rows = vec![[Complex::ZERO; 64]; QMF_TIME_SLOTS];
        let proto = &QMF_PROTO;
        for (step, row) in rows.iter_mut().enumerate() {
            let window = &full[step * 64..step * 64 + 640];
            let mut buf = [0.0f32; 128];
            for block in 0..5 {
                for j in 0..128 {
                    let v = window[128 * block + j] * proto[128 * block + j];
                    buf[127 - j] += v;
                }
            }
            let mut u = [0.0f32; 64];
            let mut w = [0.0f32; 64];
            for i in 0..64 {
                u[i] = buf[i] - buf[127 - i];
                w[i] = buf[i] + buf[127 - i];
            }
            harmonic_transform(&mut u, &self.tables, 1);
            harmonic_transform(&mut w, &self.tables, 2);
            for i in 0..64 {
                let wc = self.tables.win_cos[i];
                let ws = self.tables.win_sin[i];
                row[i] = Complex::new(
                    u[i] * wc + w[i] * ws,
                    w[i] * wc - u[i] * ws,
                );
            }
        }
        self.history
            .copy_from_slice(&full[full.len() - 576..]);
        rows
    }
}
