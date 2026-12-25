//! Experimental anti-collapse for short blocks.
//!
//! In a transient frame, a short window can lose all its coefficients in a
//! band while neighbouring short windows keep energy. CELT calls this
//! "collapse" and fills the empty slots with low-level noise. TAA does not
//! code collapse masks, but a short window is collapsed exactly when its band
//! is inactive. This prototype fills only bands that are active before *and*
//! after the empty window, which avoids adding pre-echo to a leading silence.

use crate::entropy::WindowData;
use crate::quantize::step;

/// Anti-collapse configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AntiCollapse {
    /// Fraction of the mean active-window energy used for the fill (0..1).
    pub alpha: f64,
    /// First band frequency to process, in Hz.
    pub cutoff_hz: f64,
    /// Do not process bands narrower than this many bins.
    pub min_width: usize,
}

/// Preset retained by listening at 64 and 96 kb/s.
pub const LOW_RATE: AntiCollapse = AntiCollapse {
    alpha: 0.3,
    cutoff_hz: 4000.0,
    min_width: 4,
};

/// Default post-processing for a stream bitrate.
pub fn default_for_bitrate(bitrate: u32) -> Option<AntiCollapse> {
    matches!(bitrate, 64_000 | 96_000).then_some(LOW_RATE)
}

impl AntiCollapse {
    /// Parse `alpha,cutoff_hz[,min_width]`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(',').map(str::trim);
        let alpha = parts.next()?.parse::<f64>().ok()?;
        let cutoff_hz = parts.next()?.parse::<f64>().ok()?;
        let min_width = match parts.next() {
            Some(value) => value.parse::<usize>().ok()?,
            None => 4,
        };
        if parts.next().is_some()
            || !alpha.is_finite()
            || alpha <= 0.0
            || alpha > 1.0
            || !cutoff_hz.is_finite()
            || cutoff_hz <= 0.0
            || min_width == 0
        {
            return None;
        }
        Some(Self {
            alpha,
            cutoff_hz,
            min_width,
        })
    }
}

/// Fill collapsed short-window/band slots with deterministic noise.
///
/// `spectra` holds one spectrum per short window, already dequantized.
/// `windows` provides the per-window activity map and `scalefactors` the
/// per-band step used to cap the fill level.
#[allow(clippy::too_many_arguments)]
pub fn anti_collapse(
    spectra: &mut [Vec<f64>],
    windows: &[WindowData],
    scalefactors: &[i32],
    global_gain: u8,
    edges: &[usize],
    sample_rate: u32,
    seed: u32,
    config: AntiCollapse,
) {
    let Some(&last) = edges.last() else {
        return;
    };
    if last == 0 || spectra.is_empty() {
        return;
    }
    let bin_hz = f64::from(sample_rate) * 0.5 / last as f64;
    let mut state = seed | 1;
    let count = spectra.len().min(windows.len());
    for b in 0..edges.len().saturating_sub(1) {
        let (start, end) = (edges[b], edges[b + 1]);
        let width = end - start;
        if width < config.min_width || start as f64 * bin_hz < config.cutoff_hz {
            continue;
        }
        let Some(&sf) = scalefactors.get(b) else {
            continue;
        };
        let active: Vec<bool> = windows
            .iter()
            .take(count)
            .map(|window| window.band_active.get(b).copied().unwrap_or(false))
            .collect();
        let active_count = active.iter().filter(|&&value| value).count();
        if active_count < 2 || active_count * 2 < count {
            continue;
        }
        let energies: Vec<f64> = (0..count)
            .map(|w| spectra[w][start..end].iter().map(|&x| x * x).sum())
            .collect();
        let mean_energy = active
            .iter()
            .zip(&energies)
            .filter(|(a, _)| **a)
            .map(|(_, e)| e)
            .sum::<f64>()
            / active_count as f64;
        if mean_energy <= 0.0 {
            continue;
        }
        let delta = step(global_gain, sf);
        let cap = 4.0 * delta * delta * width as f64;
        let target = (config.alpha * config.alpha * mean_energy).min(cap);
        if target <= 0.0 {
            continue;
        }
        let amplitude = (target / width as f64).sqrt();
        for w in 0..count {
            if active[w] {
                continue;
            }
            for slot in &mut spectra[w][start..end] {
                let sign = if xorshift(&mut state) & 1 == 0 {
                    1.0
                } else {
                    -1.0
                };
                *slot = sign * amplitude;
            }
        }
    }
}

#[inline]
fn xorshift(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(active: bool) -> WindowData {
        WindowData {
            band_active: vec![active; 2],
            coefficients: if active {
                vec![vec![1, 0], vec![0, 1]]
            } else {
                vec![Vec::new(), Vec::new()]
            },
        }
    }

    #[test]
    fn default_preset_applies_only_at_low_bitrates() {
        assert_eq!(default_for_bitrate(64_000), Some(LOW_RATE));
        assert_eq!(default_for_bitrate(96_000), Some(LOW_RATE));
        assert_eq!(default_for_bitrate(128_000), None);
        assert_eq!(LOW_RATE.alpha, 0.3);
        assert_eq!(LOW_RATE.cutoff_hz, 4000.0);
    }

    #[test]
    fn parses_valid_and_rejects_invalid() {
        let config = AntiCollapse::parse("0.2,4000").expect("valid");
        assert_eq!(config.alpha, 0.2);
        assert_eq!(config.cutoff_hz, 4000.0);
        assert_eq!(config.min_width, 4);

        assert!(AntiCollapse::parse("0,4000").is_none());
        assert!(AntiCollapse::parse("1.2,4000").is_none());
        assert!(AntiCollapse::parse("0.2").is_none());
    }

    #[test]
    fn fills_only_windows_between_active_neighbours() {
        let edges = [0usize, 8, 16];
        let mut spectra = vec![vec![0.0f64; 16]; 4];
        spectra[0][0] = 1.0;
        spectra[3][0] = 1.0;
        let mut windows = vec![window(true), window(false), window(false), window(true)];
        // Band 1 is active in every window, so it must not be filled.
        windows[1].band_active[1] = true;
        windows[2].band_active[1] = true;
        let scalefactors = [0i32; 2];
        let config = AntiCollapse {
            alpha: 0.5,
            cutoff_hz: 0.0,
            min_width: 4,
        };
        anti_collapse(
            &mut spectra,
            &windows,
            &scalefactors,
            190,
            &edges,
            48_000,
            1,
            config,
        );
        assert!(spectra[1][0..8].iter().any(|&value| value != 0.0));
        assert!(spectra[2][0..8].iter().any(|&value| value != 0.0));
        assert!(spectra[1][8..16].iter().all(|&value| value == 0.0));
    }

    #[test]
    fn leaves_leading_and_trailing_collapses_alone() {
        let edges = [0usize, 8, 16];
        let mut spectra = vec![vec![0.0f64; 16]; 4];
        spectra[2][0] = 1.0;
        let windows = vec![window(false), window(false), window(true), window(false)];
        let scalefactors = [0i32; 2];
        let config = AntiCollapse {
            alpha: 0.5,
            cutoff_hz: 0.0,
            min_width: 4,
        };
        anti_collapse(
            &mut spectra,
            &windows,
            &scalefactors,
            190,
            &edges,
            48_000,
            1,
            config,
        );
        assert!(spectra[0].iter().all(|&value| value == 0.0));
        assert!(spectra[1].iter().all(|&value| value == 0.0));
        assert!(spectra[3].iter().all(|&value| value == 0.0));
    }
}
