//! Parametric stereo (profile 4).
//!
//! The encoder keeps true stereo below a crossover and codes a single mid
//! spectrum above it, together with one pair of stereo cues per group of two
//! MDCT bands: an inter-channel level difference (ILD) and an inter-channel
//! coherence (ICC). The decoder reconstructs the side component from the mid
//! spectrum and a deterministic, orthogonal decorrelator.

use std::f64::consts::FRAC_1_SQRT_2;

/// Frequency above which the stereo image is parametric.
pub const PS_CROSSOVER_HZ: f64 = 3000.0;

/// Number of MDCT bands sharing one cue above the crossover.
pub const PS_BAND_GROUP: usize = 2;

/// Quantized ILD range, in 2 dB steps: `[-16, 15]` means -32..+30 dB.
pub const PS_ILD_MIN: i8 = -16;
/// Largest quantized ILD code.
pub const PS_ILD_MAX: i8 = 15;
/// ILD quantization step in dB.
pub const PS_ILD_STEP_DB: f64 = 2.0;

/// ICC quantization table (coherence in `[0, 1]`).
pub const PS_ICC_TABLE: [f64; 8] = [0.0, 0.25, 0.5, 0.7, 0.85, 0.94, 0.985, 1.0];

/// One parametric-stereo cue for a group of bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PsCue {
    /// Quantized inter-channel level difference, `-16..=15`.
    pub ild: i8,
    /// Index into [`PS_ICC_TABLE`], `0..=7`.
    pub icc: u8,
}

impl Default for PsCue {
    fn default() -> Self {
        Self { ild: 0, icc: 7 }
    }
}

/// First long-block band whose centre is at or above [`PS_CROSSOVER_HZ`].
pub fn crossover_band(edges: &[usize], sample_rate: u32) -> usize {
    let bands = edges.len().saturating_sub(1);
    let bin_hz = f64::from(sample_rate) / (2.0 * 1024.0);
    for b in 0..bands {
        let center = 0.5 * (edges[b] + edges[b + 1]) as f64 * bin_hz;
        if center >= PS_CROSSOVER_HZ {
            return b;
        }
    }
    bands
}

/// Number of cue groups needed for bands from `crossover` to `bands`.
pub fn cue_count(bands: usize, crossover: usize) -> usize {
    if crossover >= bands {
        0
    } else {
        (bands - crossover + PS_BAND_GROUP - 1) / PS_BAND_GROUP
    }
}

/// Bin range covered by one cue group.
pub fn group_range(edges: &[usize], crossover: usize, group: usize) -> (usize, usize) {
    let bands = edges.len() - 1;
    let first = crossover + group * PS_BAND_GROUP;
    let last = (first + PS_BAND_GROUP).min(bands);
    (edges[first], edges[last])
}

/// Analyse `left`/`right` spectra and quantize the cues above `crossover`.
pub fn analyze(left: &[f64], right: &[f64], edges: &[usize], crossover: usize) -> Vec<PsCue> {
    let bands = edges.len().saturating_sub(1);
    let groups = cue_count(bands, crossover);
    let mut cues = Vec::with_capacity(groups);
    for group in 0..groups {
        let (a, z) = group_range(edges, crossover, group);
        let mut el = 0.0f64;
        let mut er = 0.0f64;
        let mut cross = 0.0f64;
        for i in a..z {
            el += left[i] * left[i];
            er += right[i] * right[i];
            cross += left[i] * right[i];
        }
        let ild = if el <= 1e-30 && er <= 1e-30 {
            0
        } else {
            let db = 10.0 * (el.max(1e-30) / er.max(1e-30)).log10();
            (db / PS_ILD_STEP_DB)
                .round()
                .clamp(f64::from(PS_ILD_MIN), f64::from(PS_ILD_MAX)) as i8
        };
        let rho = if el <= 1e-30 || er <= 1e-30 {
            0.0
        } else {
            (cross / (el * er).sqrt()).clamp(0.0, 1.0)
        };
        let icc = PS_ICC_TABLE
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (*a - rho)
                    .abs()
                    .partial_cmp(&(*b - rho).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(index, _)| index as u8)
            .unwrap_or(7);
        cues.push(PsCue { ild, icc });
    }
    cues
}

/// Deterministic decorrelated signal, orthogonal to `x` and with the same
/// energy as `x`.
fn decorrelate(x: &[f64]) -> Vec<f64> {
    let width = x.len();
    let mut out = vec![0.0f64; width];
    if width == 0 {
        return out;
    }
    let energy: f64 = x.iter().map(|v| v * v).sum();
    if energy <= 1e-30 {
        return out;
    }
    let shift = (width / 2).max(1);
    for i in 0..width {
        out[i] = x[(i + shift) % width];
    }
    let dot: f64 = x.iter().zip(&out).map(|(a, b)| a * b).sum();
    for i in 0..width {
        out[i] -= dot / energy * x[i];
    }
    let mut norm: f64 = out.iter().map(|v| v * v).sum();
    if norm <= energy * 1e-9 {
        // Cyclic shift can be parallel to x for very regular bands; use a
        // deterministic pseudo-random direction instead.
        let mut state = 0x9E37_79B9u32 ^ (width as u32);
        for slot in &mut out {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let unit = (state >> 8) as f64 / f64::from(1u32 << 24);
            *slot = unit * 2.0 - 1.0;
        }
        let dot: f64 = x.iter().zip(&out).map(|(a, b)| a * b).sum();
        for i in 0..width {
            out[i] -= dot / energy * x[i];
        }
        norm = out.iter().map(|v| v * v).sum();
    }
    if norm > 1e-30 {
        let scale = (energy / norm).sqrt();
        for value in &mut out {
            *value *= scale;
        }
    } else {
        out.fill(0.0);
    }
    out
}

/// Reconstruct the high bands of `left`/`right` from the decoded mid spectrum.
/// Bands below `crossover` must already be filled by the caller.
pub fn synthesize(
    mid: &[f64],
    edges: &[usize],
    crossover: usize,
    cues: &[PsCue],
    left: &mut [f64],
    right: &mut [f64],
) {
    let bands = edges.len().saturating_sub(1);
    let groups = cue_count(bands, crossover).min(cues.len());
    for (group, cue) in cues.iter().take(groups).enumerate() {
        let first = crossover + group * PS_BAND_GROUP;
        let last = (first + PS_BAND_GROUP).min(bands);
        let ild_db = f64::from(cue.ild) * PS_ILD_STEP_DB;
        let gain = 10f64.powf(ild_db / 20.0);
        let g2 = gain * gain;
        let rho = PS_ICC_TABLE[usize::from(cue.icc).min(7)];
        let den = g2 + 1.0 + 2.0 * rho * gain;
        let alpha = (g2 - 1.0) / den;
        let beta = 2.0 * gain * (1.0 - rho * rho).max(0.0).sqrt() / den;
        for b in first..last {
            let (a, z) = (edges[b], edges[b + 1]);
            let band = &mid[a..z];
            let energy: f64 = band.iter().map(|v| v * v).sum();
            if energy <= 1e-30 {
                continue;
            }
            let decorrelated = decorrelate(band);
            for i in 0..band.len() {
                let side = alpha * band[i] + beta * decorrelated[i];
                left[a + i] = (band[i] + side) * FRAC_1_SQRT_2;
                right[a + i] = (band[i] - side) * FRAC_1_SQRT_2;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cue_quantization_and_reconstruction_preserve_energy() {
        let edges = [0usize, 10, 20, 30, 40];
        let mut left = vec![0.0f64; 40];
        let mut right = vec![0.0f64; 40];
        for i in 0..40 {
            left[i] = (i as f64 * 0.7).sin();
            right[i] = 0.5 * (i as f64 * 0.7 + 0.4).sin();
        }
        let crossover = 1;
        let cues = analyze(&left, &right, &edges, crossover);
        let mid: Vec<f64> = left
            .iter()
            .zip(&right)
            .map(|(&l, &r)| (l + r) * FRAC_1_SQRT_2)
            .collect();
        let mut out_l = vec![0.0; 40];
        let mut out_r = vec![0.0; 40];
        synthesize(&mid, &edges, crossover, &cues, &mut out_l, &mut out_r);
        let in_energy: f64 = left[10..].iter().map(|v| v * v).sum::<f64>()
            + right[10..].iter().map(|v| v * v).sum::<f64>();
        let out_energy: f64 = out_l[10..].iter().map(|v| v * v).sum::<f64>()
            + out_r[10..].iter().map(|v| v * v).sum::<f64>();
        let ratio = out_energy / in_energy;
        assert!((0.8..1.25).contains(&ratio), "energy ratio {ratio}");
    }
}
