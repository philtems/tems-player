//! Experimental folding of zero-bit bands.
//!
//! CELT fills bands that receive no pulses with the normalized shape of a
//! lower-frequency region, then scales it to the band gain. TAA does not code
//! a per-band energy for inactive bands, so this decoder-side prototype uses
//! a conservative target derived from the donor energy and the band's
//! quantization step:
//!
//! `target_energy = min(alpha^2 * donor_energy, delta^2 * width)`
//!
//! The lower band is copied with deterministic random sign flips and
//! renormalized. The option is experimental and disabled by default.

use crate::quantize::step;

/// Folding configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fold {
    /// Fraction of the donor energy used for the folded band (0..1).
    pub alpha: f64,
    /// First band frequency to process, in Hz.
    pub cutoff_hz: f64,
    /// How many donor-widths to search below the band for a non-empty shape.
    pub max_search: usize,
    /// Do not process bands narrower than this many bins.
    pub min_width: usize,
}

/// Preset retained by listening at 64 and 96 kb/s.
pub const LOW_RATE: Fold = Fold {
    alpha: 0.1,
    cutoff_hz: 8000.0,
    max_search: 4,
    min_width: 8,
};

/// Default post-processing for a stream bitrate.
pub fn default_for_bitrate(bitrate: u32) -> Option<Fold> {
    matches!(bitrate, 64_000 | 96_000).then_some(LOW_RATE)
}

impl Fold {
    /// Parse `alpha,cutoff_hz[,max_search[,min_width]]`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(',').map(str::trim);
        let alpha = parts.next()?.parse::<f64>().ok()?;
        let cutoff_hz = parts.next()?.parse::<f64>().ok()?;
        let max_search = match parts.next() {
            Some(value) => value.parse::<usize>().ok()?,
            None => 4,
        };
        let min_width = match parts.next() {
            Some(value) => value.parse::<usize>().ok()?,
            None => 8,
        };
        if parts.next().is_some()
            || !alpha.is_finite()
            || alpha <= 0.0
            || alpha > 1.0
            || !cutoff_hz.is_finite()
            || cutoff_hz <= 0.0
            || max_search == 0
            || min_width == 0
        {
            return None;
        }
        Some(Self {
            alpha,
            cutoff_hz,
            max_search,
            min_width,
        })
    }
}

/// Fill inactive high bands by copying a lower spectral segment.
///
/// `active` and `pns` describe the decoded bands; `global_gain` and
/// `scalefactors` provide the per-band step used as an upper bound on the
/// folded level. `seed` makes the sign pattern deterministic.
#[allow(clippy::too_many_arguments)]
pub fn fold_spectrum(
    spectrum: &mut [f64],
    edges: &[usize],
    active: &[bool],
    pns: &[Option<i32>],
    global_gain: u8,
    scalefactors: &[i32],
    sample_rate: u32,
    seed: u32,
    config: Fold,
) {
    let Some(&last) = edges.last() else {
        return;
    };
    if last == 0 || spectrum.len() < last {
        return;
    }
    let bin_hz = f64::from(sample_rate) * 0.5 / last as f64;
    let bands = edges.len().saturating_sub(1);
    let mut state = seed | 1;
    for b in 0..bands {
        let (start, end) = (edges[b], edges[b + 1]);
        let width = end - start;
        if width < config.min_width || start == 0 {
            continue;
        }
        if start as f64 * bin_hz < config.cutoff_hz {
            continue;
        }
        if active.get(b).copied().unwrap_or(false)
            || pns.get(b).is_some_and(|value| value.is_some())
        {
            continue;
        }
        let Some(&sf) = scalefactors.get(b) else {
            continue;
        };
        let Some((donor_start, donor_energy)) =
            find_donor(spectrum, start, width, config.max_search)
        else {
            continue;
        };
        if donor_energy <= 0.0 {
            continue;
        }
        let delta = step(global_gain, sf);
        let cap = delta * delta * width as f64;
        let target = (config.alpha * config.alpha * donor_energy).min(cap);
        if target <= 0.0 {
            continue;
        }
        let scale = (target / donor_energy).sqrt();
        for k in 0..width {
            let sign = if xorshift(&mut state) & 1 == 0 {
                1.0
            } else {
                -1.0
            };
            spectrum[start + k] = sign * spectrum[donor_start + k] * scale;
        }
    }
}

/// Find the densest non-empty segment of `width` bins below `start`.
fn find_donor(
    spectrum: &[f64],
    start: usize,
    width: usize,
    max_search: usize,
) -> Option<(usize, f64)> {
    if start < width {
        return None;
    }
    let mut best: Option<(usize, f64, usize)> = None;
    let step = (width / 2).max(1);
    let mut offset = start - width;
    for _ in 0..max_search {
        let segment = &spectrum[offset..offset + width];
        let energy: f64 = segment.iter().map(|&value| value * value).sum();
        let nonzero = segment.iter().filter(|&&value| value != 0.0).count();
        if energy > 0.0 {
            let candidate = (offset, energy, nonzero);
            if best
                .as_ref()
                .is_none_or(|&(_, _, best_nonzero)| nonzero > best_nonzero)
            {
                best = Some(candidate);
            }
            if nonzero * 2 >= width {
                break;
            }
        }
        if offset < step {
            break;
        }
        offset -= step;
    }
    best.map(|(offset, energy, _)| (offset, energy))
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

    #[test]
    fn default_preset_applies_only_at_low_bitrates() {
        assert_eq!(default_for_bitrate(64_000), Some(LOW_RATE));
        assert_eq!(default_for_bitrate(96_000), Some(LOW_RATE));
        assert_eq!(default_for_bitrate(128_000), None);
        assert_eq!(LOW_RATE.alpha, 0.1);
        assert_eq!(LOW_RATE.cutoff_hz, 8000.0);
    }

    #[test]
    fn parses_valid_and_rejects_invalid() {
        let fold = Fold::parse("0.1,8000").expect("valid");
        assert_eq!(fold.alpha, 0.1);
        assert_eq!(fold.cutoff_hz, 8000.0);
        assert_eq!(fold.max_search, 4);
        assert_eq!(fold.min_width, 8);

        assert!(Fold::parse("0,8000").is_none());
        assert!(Fold::parse("1.5,8000").is_none());
        assert!(Fold::parse("0.1").is_none());
        assert!(Fold::parse("0.1,8000,0").is_none());
    }

    #[test]
    fn fills_an_inactive_band_from_a_lower_segment() {
        let edges = [0usize, 16, 32, 48, 64];
        let mut spectrum = vec![0.0f64; 64];
        for (i, value) in spectrum.iter_mut().enumerate().take(32) {
            *value = (i as f64 + 1.0) * 0.1;
        }
        let active = [true, true, false, false];
        let pns = [None, None, None, None];
        let scalefactors = [0i32; 4];
        let config = Fold {
            alpha: 0.5,
            cutoff_hz: 1.0,
            max_search: 4,
            min_width: 8,
        };
        fold_spectrum(
            &mut spectrum,
            &edges,
            &active,
            &pns,
            190,
            &scalefactors,
            48_000,
            1,
            config,
        );
        assert!(spectrum[32..48].iter().any(|&value| value != 0.0));
        assert!(spectrum[48..64].iter().any(|&value| value != 0.0));
        // Active bands are untouched.
        assert_eq!(spectrum[0], 0.1);
    }

    #[test]
    fn leaves_bands_below_the_cutoff_alone() {
        let edges = [0usize, 16, 32, 48, 64];
        let mut spectrum = vec![0.0f64; 64];
        for (i, value) in spectrum.iter_mut().enumerate().take(32) {
            *value = (i as f64 + 1.0) * 0.1;
        }
        let active = [true, true, false, false];
        let pns = [None, None, None, None];
        let scalefactors = [0i32; 4];
        let config = Fold {
            alpha: 0.5,
            cutoff_hz: 20_000.0,
            max_search: 4,
            min_width: 8,
        };
        fold_spectrum(
            &mut spectrum,
            &edges,
            &active,
            &pns,
            190,
            &scalefactors,
            48_000,
            1,
            config,
        );
        assert!(spectrum[32..].iter().all(|&value| value == 0.0));
    }
}
