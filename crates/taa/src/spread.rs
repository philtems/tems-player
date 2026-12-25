//! Experimental spectral spreading for sparse high bands.
//!
//! At low bitrates a high band often keeps only a few non-zero coefficients.
//! The reconstructed band then contains isolated lines, which can be heard as
//! "birdies". This module rotates the dequantized band with the same family of
//! Givens rotations as CELT's `exp_rotation` (`vq.c`), preserving the band
//! energy while distributing it over the band.
//!
//! This is intentionally a decoder-side experiment: the bitstream is not
//! changed, and the encoder does not simulate the rotation. The band is only
//! spread above a cutoff and when its coefficient density is low, so dense or
//! tonal bands are left alone.

use std::f64::consts::FRAC_PI_2;

/// Spreading configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spread {
    /// Rotation strength, 1 = light, 2 = normal, 3 = aggressive.
    pub level: u8,
    /// First band frequency to process, in Hz.
    pub cutoff_hz: f64,
    /// Maximum non-zero density (`nonzeros / width`) for a band to be spread.
    pub max_density: f64,
    /// Do not process bands narrower than this many bins.
    pub min_width: usize,
    /// Skip bands whose largest quantized magnitude exceeds this value.
    pub max_abs: i32,
}

/// Preset retained by listening at 64 and 96 kb/s.
pub const STRONG_8K: Spread = Spread {
    level: 3,
    cutoff_hz: 8000.0,
    max_density: 0.05,
    min_width: 8,
    max_abs: 2,
};

/// Default post-processing for a stream bitrate.
pub fn default_for_bitrate(bitrate: u32) -> Option<Spread> {
    matches!(bitrate, 64_000 | 96_000).then_some(STRONG_8K)
}

impl Spread {
    /// Parse `level,cutoff_hz,max_density[,min_width[,max_abs]]`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(',').map(str::trim);
        let level = parts.next()?.parse::<u8>().ok()?;
        let cutoff_hz = parts.next()?.parse::<f64>().ok()?;
        let max_density = parts.next()?.parse::<f64>().ok()?;
        let min_width = match parts.next() {
            Some(value) => value.parse::<usize>().ok()?,
            None => 8,
        };
        let max_abs = match parts.next() {
            Some(value) => value.parse::<i32>().ok()?,
            None => 2,
        };
        if parts.next().is_some()
            || !(1..=3).contains(&level)
            || !cutoff_hz.is_finite()
            || cutoff_hz <= 0.0
            || !max_density.is_finite()
            || !(0.0..=1.0).contains(&max_density)
            || min_width == 0
            || max_abs < 1
        {
            return None;
        }
        Some(Self {
            level,
            cutoff_hz,
            max_density,
            min_width,
            max_abs,
        })
    }
}

/// Rotate sparse bands using the decoded quantized vectors for the density
/// and magnitude gates. Strong lines (`max |q| > max_abs`) are left alone:
/// they are more likely to be genuine tonal content than quantization
/// artifacts.
pub fn spread_spectrum_with_q(
    spectrum: &mut [f64],
    coefficients: &[Vec<i32>],
    edges: &[usize],
    sample_rate: u32,
    config: Spread,
) {
    let Some(&last) = edges.last() else {
        return;
    };
    if last == 0 || spectrum.len() < last {
        return;
    }
    let bin_hz = f64::from(sample_rate) * 0.5 / last as f64;
    for (b, pair) in edges.windows(2).enumerate() {
        let (start, end) = (pair[0], pair[1]);
        let width = end - start;
        if width == 0 || width < config.min_width {
            continue;
        }
        if start as f64 * bin_hz < config.cutoff_hz {
            continue;
        }
        let Some(q) = coefficients.get(b) else {
            continue;
        };
        let nonzero = q.iter().filter(|&&value| value != 0).count();
        if nonzero == 0 || nonzero as f64 / width as f64 > config.max_density {
            continue;
        }
        let max_abs = q
            .iter()
            .map(|value| value.unsigned_abs())
            .max()
            .unwrap_or(0);
        if max_abs > config.max_abs.unsigned_abs() {
            continue;
        }
        spread_band(&mut spectrum[start..end], nonzero, config.level);
    }
}

/// Rotate the sparse bands of `spectrum` in place.
///
/// `edges` are the long-block band edges and `sample_rate` selects the
/// frequency scale. Bands below `cutoff_hz`, narrower than `min_width`, or
/// denser than `max_density` are left untouched.
pub fn spread_spectrum(spectrum: &mut [f64], edges: &[usize], sample_rate: u32, config: Spread) {
    let Some(&last) = edges.last() else {
        return;
    };
    if last == 0 || spectrum.len() < last {
        return;
    }
    let bin_hz = f64::from(sample_rate) * 0.5 / last as f64;
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let width = end - start;
        if width == 0 || width < config.min_width {
            continue;
        }
        if start as f64 * bin_hz < config.cutoff_hz {
            continue;
        }
        let band = &mut spectrum[start..end];
        let nonzero = band.iter().filter(|&&value| value != 0.0).count();
        if nonzero == 0 {
            continue;
        }
        if nonzero as f64 / width as f64 > config.max_density {
            continue;
        }
        spread_band(band, nonzero, config.level);
    }
}

/// Rotate one band and restore its exact L2 energy.
fn spread_band(band: &mut [f64], nonzero: usize, level: u8) {
    let energy: f64 = band.iter().map(|&value| value * value).sum();
    if energy <= 0.0 {
        return;
    }
    exp_rotation(band, nonzero, level);
    let rotated: f64 = band.iter().map(|&value| value * value).sum();
    if rotated > 0.0 {
        let scale = (energy / rotated).sqrt();
        for value in band {
            *value *= scale;
        }
    }
}

/// CELT's `SPREAD_FACTOR` table, indexed by `level - 1`.
const SPREAD_FACTOR: [f64; 3] = [15.0, 10.0, 5.0];

/// Apply one forward rotation pass to a sparse band.
fn exp_rotation(x: &mut [f64], k: usize, level: u8) {
    let len = x.len();
    if level == 0 || k == 0 || 2 * k >= len {
        return;
    }
    let factor = SPREAD_FACTOR[(level - 1) as usize];
    let gain = len as f64 / (len as f64 + factor * k as f64);
    let theta = 0.5 * gain * gain;
    let c = (FRAC_PI_2 * theta).cos();
    let s = (FRAC_PI_2 * (1.0 - theta)).cos();

    let stride = 1usize;
    let mut stride2 = 0usize;
    if len >= 8 * stride {
        stride2 = 1;
        while (stride2 * stride2 + stride2) * stride + (stride >> 2) < len {
            stride2 += 1;
        }
    }
    let sub_len = len / stride;
    for i in 0..stride {
        let start = i * sub_len;
        exp_rotation1(&mut x[start..start + sub_len], sub_len, 1, c, -s);
        if stride2 != 0 {
            exp_rotation1(&mut x[start..start + sub_len], sub_len, stride2, s, -c);
        }
    }
}

/// CELT's `exp_rotation1`: rotate pairs separated by `stride`, walking from
/// both ends so that the in-place pairs do not overlap incorrectly.
fn exp_rotation1(x: &mut [f64], len: usize, stride: usize, c: f64, s: f64) {
    if stride == 0 || len <= stride {
        return;
    }
    let mut i = 0usize;
    while i + stride < len {
        let x1 = x[i];
        let x2 = x[i + stride];
        x[i + stride] = c * x2 + s * x1;
        x[i] = c * x1 - s * x2;
        i += 1;
    }
    if 2 * stride + 1 > len {
        return;
    }
    let mut i = len - 2 * stride - 1;
    loop {
        let x1 = x[i];
        let x2 = x[i + stride];
        x[i + stride] = c * x2 + s * x1;
        x[i] = c * x1 - s * x2;
        if i == 0 {
            break;
        }
        i -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: [usize; 5] = [0, 16, 64, 192, 256];

    #[test]
    fn default_preset_applies_only_at_low_bitrates() {
        assert_eq!(default_for_bitrate(64_000), Some(STRONG_8K));
        assert_eq!(default_for_bitrate(96_000), Some(STRONG_8K));
        assert_eq!(default_for_bitrate(128_000), None);
        assert_eq!(default_for_bitrate(384_000), None);
        assert_eq!(STRONG_8K.max_density, 0.05);
        assert_eq!(STRONG_8K.cutoff_hz, 8000.0);
    }

    #[test]
    fn parses_valid_and_rejects_invalid() {
        let config = Spread::parse("2,4000,0.25").expect("valid");
        assert_eq!(config.level, 2);
        assert_eq!(config.cutoff_hz, 4000.0);
        assert_eq!(config.max_density, 0.25);
        assert_eq!(config.min_width, 8);
        assert_eq!(config.max_abs, 2);

        let config = Spread::parse("3,6000,0.1,16,4").expect("valid");
        assert_eq!(config.min_width, 16);
        assert_eq!(config.max_abs, 4);

        assert!(Spread::parse("0,4000,0.25").is_none());
        assert!(Spread::parse("4,4000,0.25").is_none());
        assert!(Spread::parse("2,0,0.25").is_none());
        assert!(Spread::parse("2,4000,1.5").is_none());
        assert!(Spread::parse("2,4000").is_none());
        assert!(Spread::parse("2,4000,0.2,8,0").is_none());
    }

    #[test]
    fn rotation_preserves_energy_and_spreads_a_line() {
        let mut band = vec![0.0f64; 128];
        band[3] = 1.0;
        let energy: f64 = band.iter().map(|&value| value * value).sum();
        exp_rotation(&mut band, 1, 3);
        let rotated: f64 = band.iter().map(|&value| value * value).sum();
        assert!((rotated - energy).abs() < 1e-9);
        let nonzero = band.iter().filter(|&&value| value != 0.0).count();
        assert!(nonzero > 1, "the isolated line should be spread");
    }

    #[test]
    fn with_q_skips_strong_lines_and_spreads_weak_ones() {
        let mut spectrum = vec![0.0f64; 256];
        spectrum[200] = 3.0;
        let strong = vec![vec![0i32; 0]; 4];
        let mut coefficients = strong.clone();
        coefficients[3] = vec![0i32; 64];
        coefficients[3][8] = 3;
        let config = Spread {
            level: 3,
            cutoff_hz: 4000.0,
            max_density: 0.25,
            min_width: 8,
            max_abs: 2,
        };
        spread_spectrum_with_q(&mut spectrum, &coefficients, &EDGES, 48_000, config);
        assert_eq!(spectrum[200], 3.0, "a strong line must be preserved");

        let mut weak = vec![0.0f64; 256];
        weak[200] = 1.0;
        coefficients[3][8] = 1;
        spread_spectrum_with_q(&mut weak, &coefficients, &EDGES, 48_000, config);
        assert!(weak.iter().filter(|&&value| value != 0.0).count() > 1);
    }

    #[test]
    fn spread_spectrum_respects_cutoff_and_density() {
        let mut spectrum = vec![0.0f64; 256];
        // A sparse line in the last (high) band.
        spectrum[200] = 1.0;
        let config = Spread {
            level: 3,
            cutoff_hz: 4000.0,
            max_density: 0.25,
            min_width: 8,
            max_abs: 2,
        };
        // 256 bins at 48 kHz => 93.75 Hz/bin; band starting at 192 is 18 kHz.
        spread_spectrum(&mut spectrum, &EDGES, 48_000, config);
        assert!(spectrum.iter().filter(|&&value| value != 0.0).count() > 1);

        let mut dense = vec![1.0f64; 256];
        let before = dense.clone();
        spread_spectrum(&mut dense, &EDGES, 48_000, config);
        assert_eq!(dense, before);

        let mut low = vec![0.0f64; 256];
        low[4] = 1.0;
        let before = low.clone();
        spread_spectrum(&mut low, &EDGES, 48_000, config);
        assert_eq!(low, before);
    }
}
