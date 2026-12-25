//! Per-band bit allocation from psychoacoustic thresholds.
//!
//! The same logic serves long frames (one spectrum) and short frames (eight
//! short spectra sharing one scalefactor per band). For each band we look for
//! the coarsest step whose measured quantization error stays under the
//! masking threshold, then a global offset on the scalefactors fits the frame
//! into the CBR capacity. A local repair pass refines bands above their
//! threshold and takes the bits back from bands with headroom.
//!
//! The representation matters: the global gain is fixed from the centre of
//! the target steps, and the offset is applied to the scalefactors. This
//! leaves the full `[-64, 63]` range available to coarsen or refine, instead
//! of running into the 8-bit gain clamp at low bitrates.

use crate::profile;
use crate::psy::PsyFrame;
use crate::quantize::{dequantize, quantize_inv, step};

/// Base exponent of the quantizer step (`Delta = 2^(exponent / 4)`).
const BASE_GAIN: i32 = 190;

/// Only bands above this noise/threshold ratio are refined, worst first.
const REFINE_LIMIT: f64 = 2.0;
/// Total refinement steps allowed per repair pass.
const MAX_REFINE_STEPS: usize = 16;

/// The spectral source of one coded channel: one long spectrum, or eight
/// short spectra sharing the same scalefactors.
#[derive(Clone, Copy)]
pub enum BandSource<'a> {
    Long { spectrum: &'a [f64] },
    Short { spectra: &'a [Vec<f64>] },
}

impl BandSource<'_> {
    /// Total quantization error of one band at a given step exponent.
    #[inline]
    fn noise(&self, edges: &[usize], band: usize, exponent: i32) -> f64 {
        let (a, z) = (edges[band], edges[band + 1]);
        let delta = step(190, exponent);
        let inv_delta = 1.0 / delta;
        let error = |x: f64| {
            let q = quantize_inv(x, inv_delta);
            if q == 0 {
                x * x
            } else {
                let y = dequantize(q, delta);
                (x - y) * (x - y)
            }
        };
        match self {
            Self::Long { spectrum } => spectrum[a..z].iter().map(|&x| error(x)).sum(),
            Self::Short { spectra } => spectra
                .iter()
                .map(|spectrum| spectrum[a..z].iter().map(|&x| error(x)).sum::<f64>())
                .sum(),
        }
    }

    /// Rough entropy cost of one band at a given step exponent. Used only to
    /// rank donor/recipient moves; the final decision is validated by a real
    /// encode.
    fn cost(&self, edges: &[usize], band: usize, exponent: i32) -> f64 {
        let (a, z) = (edges[band], edges[band + 1]);
        let delta = step(190, exponent);
        let inv_delta = 1.0 / delta;
        let mut bits = 0.0;
        let add = |x: f64, bits: &mut f64| {
            let q = quantize_inv(x, inv_delta).unsigned_abs();
            *bits += if q == 0 {
                0.8
            } else {
                1.2 + 1.8 * (32 - q.leading_zeros()) as f64
            };
        };
        match self {
            Self::Long { spectrum } => {
                for &x in &spectrum[a..z] {
                    add(x, &mut bits);
                }
            }
            Self::Short { spectra } => {
                for spectrum in spectra.iter() {
                    for &x in &spectrum[a..z] {
                        add(x, &mut bits);
                    }
                }
            }
        }
        bits
    }
}

#[inline]
fn excess(ratio: f64) -> f64 {
    (ratio - 1.0).max(0.0)
}

/// Coarsest step whose band error stays under `threshold`.
#[inline]
fn target_sf_abs(source: &BandSource, edges: &[usize], band: usize, threshold: f64) -> i32 {
    // Most bands are fully masked at the coarsest step; one evaluation.
    if source.noise(edges, band, 63) <= threshold {
        return 63;
    }
    let mut lo = -64i32;
    let mut hi = 63i32;
    if source.noise(edges, band, lo) > threshold {
        return lo;
    }
    let mut best = lo;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        if source.noise(edges, band, mid) <= threshold {
            best = mid;
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    best
}

/// Spectral smoothing applied to the scalefactor shape before the global
/// offset search. Smoothing removes neighbour-to-neighbour oscillation, which
/// is expensive to code in DPCM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShapeSmoothing {
    /// Use the raw per-band targets.
    #[default]
    None,
    /// 7-band median filter.
    Median7,
    /// 7-band median filter, then round to two quarter-steps.
    Median7Round2,
}

/// Per-band shape (relative to its centre) and the centre itself.
fn sf_shape(
    source: &BandSource,
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    tilt: i32,
    smoothing: ShapeSmoothing,
) -> (Vec<i32>, i32) {
    let bands = widths.len();
    let mut absolute = Vec::with_capacity(bands);
    for b in 0..bands {
        absolute.push(target_sf_abs(source, edges, b, psy.threshold[b]));
    }
    if tilt != 0 && bands > 0 {
        for (b, value) in absolute.iter_mut().enumerate() {
            *value += (b as i32 * tilt) / bands as i32;
        }
    }
    smooth_shape(&mut absolute, smoothing);
    let min = *absolute.iter().min().unwrap_or(&0);
    let max = *absolute.iter().max().unwrap_or(&0);
    let center = (min + max) / 2;
    let shape: Vec<i32> = absolute.iter().map(|&s| s - center).collect();
    (shape, center)
}

fn smooth_shape(absolute: &mut [i32], smoothing: ShapeSmoothing) {
    match smoothing {
        ShapeSmoothing::None => {}
        ShapeSmoothing::Median7 => median_filter(absolute, 3),
        ShapeSmoothing::Median7Round2 => {
            median_filter(absolute, 3);
            for value in absolute.iter_mut() {
                *value = ((f64::from(*value) / 2.0).round() * 2.0) as i32;
            }
        }
    }
    for value in absolute.iter_mut() {
        *value = (*value).clamp(-64, 63);
    }
}

fn median_filter(absolute: &mut [i32], radius: usize) {
    let original = absolute.to_vec();
    let bands = original.len();
    let mut values = Vec::with_capacity(2 * radius + 1);
    for b in 0..bands {
        values.clear();
        for offset in 0..=2 * radius {
            let index = (b as isize + offset as isize - radius as isize)
                .clamp(0, bands.saturating_sub(1) as isize) as usize;
            values.push(original[index]);
        }
        values.sort_unstable();
        absolute[b] = values[radius];
    }
}

fn repair_channel<F>(
    source: &BandSource,
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    sf: &mut [i32],
    center: i32,
    capacity: usize,
    encode: &mut F,
) -> Option<Vec<u8>>
where
    F: FnMut(u8, &[i32]) -> Vec<u8>,
{
    profile::bump(&profile::REPAIR_CALLS);
    let bands = widths.len();
    let gain = (BASE_GAIN + center).clamp(0, 255) as u8;
    let mut noise = vec![0.0f64; bands];
    for b in 0..bands {
        noise[b] = source.noise(edges, b, center + sf[b]);
    }

    let mut candidates: Vec<(usize, f64)> = (0..bands)
        .map(|b| (b, noise[b] / psy.threshold[b].max(1e-30)))
        .filter(|&(_, ratio)| ratio > REFINE_LIMIT)
        .collect();
    candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut steps = 0usize;
    for (b, _) in candidates {
        while noise[b] > psy.threshold[b] && sf[b] > -64 && steps < MAX_REFINE_STEPS {
            sf[b] -= 1;
            noise[b] = source.noise(edges, b, center + sf[b]);
            profile::bump(&profile::REFINE_STEPS);
            steps += 1;
        }
    }

    let mut payload = encode(gain, sf);
    let mut guard = 0;
    while payload.len() > capacity && guard < 32 {
        profile::bump(&profile::COMP_ITERS);
        let mut bits_to_save = ((payload.len() - capacity) * 8) as i64 + 8;
        let mut candidates: Vec<(usize, f64)> = Vec::new();
        for b in 0..bands {
            if sf[b] >= 63 {
                continue;
            }
            let new_noise = source.noise(edges, b, center + sf[b] + 1);
            let ratio = new_noise / psy.threshold[b].max(1e-30);
            let score = if ratio <= 1.0 { ratio } else { 2.0 + ratio };
            candidates.push((b, score));
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        for (b, _) in candidates {
            if bits_to_save <= 0 {
                break;
            }
            if sf[b] >= 63 {
                continue;
            }
            sf[b] += 1;
            bits_to_save -= (widths[b] as i64) * 2;
            profile::bump(&profile::COMP_STEPS);
        }
        payload = encode(gain, sf);
        guard += 1;
    }
    (payload.len() <= capacity).then_some(payload)
}

/// One allocated mono frame.
#[derive(Debug, Clone)]
pub struct MonoAllocation {
    pub global_gain: u8,
    pub scalefactors: Vec<i32>,
    pub payload: Vec<u8>,
    pub offset: i32,
}

/// Allocate one mono frame.
pub fn allocate_mono<F>(
    source: BandSource,
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    repair: bool,
    tilt: i32,
    smoothing: ShapeSmoothing,
    mut encode: F,
) -> MonoAllocation
where
    F: FnMut(u8, &[i32]) -> Vec<u8>,
{
    let (shape, center) = profile::timed(&profile::SHAPE_NS, || {
        sf_shape(&source, psy, edges, widths, tilt, smoothing)
    });
    let gain = (BASE_GAIN + center).clamp(0, 255) as u8;

    let mut lo = -64i32;
    let mut hi = 128i32;
    let mut best: Option<(i32, Vec<i32>, Vec<u8>)> = None;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let sf: Vec<i32> = shape.iter().map(|&s| (s + mid).clamp(-64, 63)).collect();
        let payload = encode(gain, &sf);
        if payload.len() <= capacity {
            best = Some((mid, sf, payload));
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
    }
    let (offset, mut sf, original_sf, original_payload) = match best {
        Some((offset, sf, payload)) => (offset, sf.clone(), sf, payload),
        None => {
            let sf: Vec<i32> = shape.iter().map(|&s| (s + 128).clamp(-64, 63)).collect();
            let payload = encode(gain, &sf);
            (128, sf.clone(), sf, payload)
        }
    };

    let (payload, final_sf, final_gain) = if repair {
        let repaired = profile::timed(&profile::REPAIR_NS, || {
            repair_channel(
                &source,
                psy,
                edges,
                widths,
                &mut sf,
                center,
                capacity,
                &mut encode,
            )
        });
        match repaired {
            Some(payload) => (payload, sf, gain),
            None => {
                if original_payload.len() <= capacity {
                    (original_payload, original_sf, gain)
                } else {
                    let coarse = vec![63i32; widths.len()];
                    let payload = encode(255, &coarse);
                    (payload, coarse, 255u8)
                }
            }
        }
    } else if original_payload.len() <= capacity {
        (original_payload, original_sf, gain)
    } else {
        let coarse = vec![63i32; widths.len()];
        let payload = encode(255, &coarse);
        (payload, coarse, 255u8)
    };
    if crate::entropy::range::stats::enabled() {
        let _ = encode(final_gain, &final_sf);
    }
    MonoAllocation {
        global_gain: final_gain,
        scalefactors: final_sf,
        payload,
        offset,
    }
}

/// One allocated stereo frame.
#[derive(Debug, Clone)]
pub struct StereoAllocation {
    pub global_gain: [u8; 2],
    pub scalefactors: [Vec<i32>; 2],
    pub payload: Vec<u8>,
    pub offset: i32,
    /// Per-band shape and centre used for this allocation.
    pub shape: [Vec<i32>; 2],
    pub center: [i32; 2],
}

fn repair_stereo<F>(
    source0: &BandSource,
    source1: &BandSource,
    psy0: &PsyFrame,
    psy1: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    sf0: &mut [i32],
    sf1: &mut [i32],
    center0: i32,
    center1: i32,
    capacity: usize,
    encode: &mut F,
) -> Option<Vec<u8>>
where
    F: FnMut([u8; 2], &[i32], &[i32]) -> Vec<u8>,
{
    profile::bump(&profile::REPAIR_CALLS);
    let bands = widths.len();
    let gains = [
        (BASE_GAIN + center0).clamp(0, 255) as u8,
        (BASE_GAIN + center1).clamp(0, 255) as u8,
    ];
    let sources = [source0, source1];
    let psys = [psy0, psy1];
    let centers = [center0, center1];
    let shapes = [&mut *sf0, &mut *sf1];
    let mut noises = [vec![0.0f64; bands], vec![0.0f64; bands]];

    for ch in 0..2 {
        for b in 0..bands {
            noises[ch][b] = sources[ch].noise(edges, b, centers[ch] + shapes[ch][b]);
        }
    }

    let mut candidates: Vec<((usize, usize), f64)> = Vec::new();
    for ch in 0..2 {
        for b in 0..bands {
            let ratio = noises[ch][b] / psys[ch].threshold[b].max(1e-30);
            if ratio > REFINE_LIMIT {
                candidates.push(((ch, b), ratio));
            }
        }
    }
    candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut steps = 0usize;
    for ((ch, b), _) in candidates {
        while noises[ch][b] > psys[ch].threshold[b]
            && shapes[ch][b] > -64
            && steps < MAX_REFINE_STEPS
        {
            shapes[ch][b] -= 1;
            noises[ch][b] = sources[ch].noise(edges, b, centers[ch] + shapes[ch][b]);
            profile::bump(&profile::REFINE_STEPS);
            steps += 1;
        }
    }

    let mut payload = encode(gains, shapes[0], shapes[1]);
    let mut guard = 0;
    while payload.len() > capacity && guard < 32 {
        profile::bump(&profile::COMP_ITERS);
        let mut bits_to_save = ((payload.len() - capacity) * 8) as i64 + 8;
        let mut candidates: Vec<((usize, usize), f64)> = Vec::new();
        for ch in 0..2 {
            for b in 0..bands {
                if shapes[ch][b] >= 63 {
                    continue;
                }
                let new_noise = sources[ch].noise(edges, b, centers[ch] + shapes[ch][b] + 1);
                let ratio = new_noise / psys[ch].threshold[b].max(1e-30);
                let score = if ratio <= 1.0 { ratio } else { 2.0 + ratio };
                candidates.push(((ch, b), score));
            }
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        for ((ch, b), _) in candidates {
            if bits_to_save <= 0 {
                break;
            }
            if shapes[ch][b] >= 63 {
                continue;
            }
            shapes[ch][b] += 1;
            bits_to_save -= (widths[b] as i64) * 2;
            profile::bump(&profile::COMP_STEPS);
        }
        payload = encode(gains, shapes[0], shapes[1]);
        guard += 1;
    }
    (payload.len() <= capacity).then_some(payload)
}

/// Try a few per-band donor/recipient moves after the global allocation.
/// A donor is a band well under its threshold; a recipient is a band above it.
/// Every move is validated by a real encode.
fn reallocate_stereo<F>(
    source0: &BandSource,
    source1: &BandSource,
    psy0: &PsyFrame,
    psy1: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    center0: i32,
    center1: i32,
    gains: [u8; 2],
    mut sf0: Vec<i32>,
    mut sf1: Vec<i32>,
    capacity: usize,
    payload: Vec<u8>,
    encode: &mut F,
) -> (Vec<u8>, Vec<i32>, Vec<i32>)
where
    F: FnMut([u8; 2], &[i32], &[i32]) -> Vec<u8>,
{
    const MAX_MOVES: usize = 16;
    let bands = widths.len();
    let sources = [source0, source1];
    let psys = [psy0, psy1];
    let centers = [center0, center1];
    let mut ratios = [vec![0.0f64; bands], vec![0.0f64; bands]];
    let mut costs = [vec![0.0f64; bands], vec![0.0f64; bands]];
    let mut distortion = 0.0f64;
    for ch in 0..2 {
        for b in 0..bands {
            let exponent = centers[ch] + sf_for(&sf0, &sf1, ch)[b];
            let noise = sources[ch].noise(edges, b, exponent);
            let threshold = psys[ch].threshold[b].max(1e-30);
            ratios[ch][b] = noise / threshold;
            costs[ch][b] = sources[ch].cost(edges, b, exponent);
            distortion += excess(ratios[ch][b]);
        }
    }

    let mut best_payload = payload;
    for _ in 0..MAX_MOVES {
        profile::bump(&profile::MOVE_ITERS);
        let slack = (capacity.saturating_sub(best_payload.len()) * 8) as f64 + 8.0;
        // Recipients: worst bands above threshold.
        let mut recipients: Vec<(usize, usize)> = Vec::new();
        for ch in 0..2 {
            for b in 0..bands {
                let sf = sf_for(&sf0, &sf1, ch)[b];
                if sf > -64 && ratios[ch][b] > 1.0 {
                    recipients.push((ch, b));
                }
            }
        }
        recipients.sort_by(|&a, &b| {
            ratios[b.0][b.1]
                .partial_cmp(&ratios[a.0][a.1])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        recipients.truncate(4);

        // Donors: bands with headroom.
        let mut donors: Vec<(usize, usize)> = Vec::new();
        for ch in 0..2 {
            for b in 0..bands {
                let sf = sf_for(&sf0, &sf1, ch)[b];
                if sf < 63 && ratios[ch][b] < 1.0 {
                    donors.push((ch, b));
                }
            }
        }
        donors.sort_by(|&a, &b| {
            ratios[a.0][a.1]
                .partial_cmp(&ratios[b.0][b.1])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        donors.truncate(6);

        let mut best_move: Option<(f64, usize, usize, usize, usize)> = None;
        for &(rch, rb) in &recipients {
            let rexp = centers[rch] + sf_for(&sf0, &sf1, rch)[rb];
            let rcost = sources[rch].cost(edges, rb, rexp - 1);
            let radd = (rcost - costs[rch][rb]).max(0.0);
            let rnoise = sources[rch].noise(edges, rb, rexp - 1);
            let rratio = rnoise / psys[rch].threshold[rb].max(1e-30);
            let rgain = excess(ratios[rch][rb]) - excess(rratio);
            if rgain <= 0.0 {
                continue;
            }
            for &(dch, db) in &donors {
                if dch == rch && db == rb {
                    continue;
                }
                let dexp = centers[dch] + sf_for(&sf0, &sf1, dch)[db];
                let dsave = (costs[dch][db] - sources[dch].cost(edges, db, dexp + 1)).max(0.0);
                let dnoise = sources[dch].noise(edges, db, dexp + 1);
                let dratio = dnoise / psys[dch].threshold[db].max(1e-30);
                let dloss = excess(dratio) - excess(ratios[dch][db]);
                if radd - dsave > slack {
                    continue;
                }
                let net = dloss - rgain;
                if net < -1e-9 && best_move.map_or(true, |(best, ..)| net < best) {
                    best_move = Some((net, rch, rb, dch, db));
                }
            }
            // A recipient alone is possible when there is enough slack.
            if radd <= slack && -rgain < best_move.map_or(0.0, |(best, ..)| best) {
                best_move = Some((-rgain, rch, rb, usize::MAX, 0));
            }
        }

        let Some((net, rch, rb, dch, db)) = best_move else {
            break;
        };
        if net >= -1e-9 {
            break;
        }
        let old = (sf0.clone(), sf1.clone());
        let mut changed = Vec::new();
        refine(&mut sf0, &mut sf1, rch, rb);
        changed.push((rch, rb));
        if dch != usize::MAX {
            coarsen(&mut sf0, &mut sf1, dch, db);
            changed.push((dch, db));
        }
        let candidate = encode(gains, &sf0, &sf1);
        let mut new_distortion = 0.0f64;
        for ch in 0..2 {
            for b in 0..bands {
                let exponent = centers[ch] + sf_for(&sf0, &sf1, ch)[b];
                let ratio =
                    sources[ch].noise(edges, b, exponent) / psys[ch].threshold[b].max(1e-30);
                new_distortion += excess(ratio);
            }
        }
        if candidate.len() <= capacity && new_distortion < distortion - 1e-9 {
            distortion = new_distortion;
            best_payload = candidate;
            for (ch, b) in changed {
                let exponent = centers[ch] + sf_for(&sf0, &sf1, ch)[b];
                ratios[ch][b] =
                    sources[ch].noise(edges, b, exponent) / psys[ch].threshold[b].max(1e-30);
                costs[ch][b] = sources[ch].cost(edges, b, exponent);
            }
        } else {
            sf0 = old.0;
            sf1 = old.1;
            break;
        }
    }
    (best_payload, sf0, sf1)
}

#[inline]
fn sf_for<'a>(sf0: &'a [i32], sf1: &'a [i32], ch: usize) -> &'a [i32] {
    if ch == 0 {
        sf0
    } else {
        sf1
    }
}

#[inline]
fn refine(sf0: &mut [i32], sf1: &mut [i32], ch: usize, band: usize) {
    if ch == 0 {
        sf0[band] -= 1;
    } else {
        sf1[band] -= 1;
    }
}

#[inline]
fn coarsen(sf0: &mut [i32], sf1: &mut [i32], ch: usize, band: usize) {
    if ch == 0 {
        sf0[band] += 1;
    } else {
        sf1[band] += 1;
    }
}

/// Allocate one stereo frame with a common global offset and per-channel
/// shapes/gains.
pub fn allocate_stereo<F>(
    source0: BandSource,
    source1: BandSource,
    psy0: &PsyFrame,
    psy1: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    repair: bool,
    coarse: bool,
    offset_hint: Option<i32>,
    shape_hint: Option<(&[i32], i32, &[i32], i32)>,
    tilt: i32,
    smoothing: ShapeSmoothing,
    per_band: bool,
    mut encode: F,
) -> StereoAllocation
where
    F: FnMut([u8; 2], &[i32], &[i32]) -> Vec<u8>,
{
    let (shape0, center0, shape1, center1) = match shape_hint {
        Some((s0, c0, s1, c1)) => (s0.to_vec(), c0, s1.to_vec(), c1),
        None => {
            let (s0, c0) = profile::timed(&profile::SHAPE_NS, || {
                sf_shape(&source0, psy0, edges, widths, tilt, smoothing)
            });
            let (s1, c1) = profile::timed(&profile::SHAPE_NS, || {
                sf_shape(&source1, psy1, edges, widths, tilt, smoothing)
            });
            (s0, c0, s1, c1)
        }
    };
    let gains = [
        (BASE_GAIN + center0).clamp(0, 255) as u8,
        (BASE_GAIN + center1).clamp(0, 255) as u8,
    ];

    let (mut lo, mut hi) = match offset_hint {
        Some(hint) => ((hint - 8).max(-64), (hint + 8).min(128)),
        None => (-64, 128),
    };
    let iterations = match offset_hint {
        Some(_) => 4,
        None if coarse => 5,
        None => 8,
    };
    let mut best: Option<(i32, Vec<i32>, Vec<i32>, Vec<u8>)> = None;
    for _ in 0..iterations {
        if lo > hi {
            break;
        }
        let mid = (lo + hi) / 2;
        let sf0: Vec<i32> = shape0.iter().map(|&s| (s + mid).clamp(-64, 63)).collect();
        let sf1: Vec<i32> = shape1.iter().map(|&s| (s + mid).clamp(-64, 63)).collect();
        let payload = encode(gains, &sf0, &sf1);
        if payload.len() <= capacity {
            best = Some((mid, sf0, sf1, payload));
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
    }
    let (offset, mut sf0, mut sf1, original0, original1, original_payload) = match best {
        Some((offset, sf0, sf1, payload)) => (offset, sf0.clone(), sf1.clone(), sf0, sf1, payload),
        None => {
            let sf0: Vec<i32> = shape0.iter().map(|&s| (s + 128).clamp(-64, 63)).collect();
            let sf1: Vec<i32> = shape1.iter().map(|&s| (s + 128).clamp(-64, 63)).collect();
            let payload = encode(gains, &sf0, &sf1);
            (128, sf0.clone(), sf1.clone(), sf0, sf1, payload)
        }
    };

    let (payload, final0, final1, final_gains) = if repair {
        let repaired = profile::timed(&profile::REPAIR_NS, || {
            repair_stereo(
                &source0,
                &source1,
                psy0,
                psy1,
                edges,
                widths,
                &mut sf0,
                &mut sf1,
                center0,
                center1,
                capacity,
                &mut encode,
            )
        });
        match repaired {
            Some(payload) => (payload, sf0, sf1, gains),
            None => {
                if original_payload.len() <= capacity {
                    (original_payload, original0, original1, gains)
                } else {
                    let coarse0 = vec![63i32; widths.len()];
                    let coarse1 = vec![63i32; widths.len()];
                    let payload = encode([255, 255], &coarse0, &coarse1);
                    (payload, coarse0, coarse1, [255u8, 255u8])
                }
            }
        }
    } else if original_payload.len() <= capacity {
        (original_payload, original0, original1, gains)
    } else {
        let coarse0 = vec![63i32; widths.len()];
        let coarse1 = vec![63i32; widths.len()];
        let payload = encode([255, 255], &coarse0, &coarse1);
        (payload, coarse0, coarse1, [255u8, 255u8])
    };
    let (payload, final0, final1) = if per_band && repair {
        reallocate_stereo(
            &source0,
            &source1,
            psy0,
            psy1,
            edges,
            widths,
            center0,
            center1,
            final_gains,
            final0,
            final1,
            capacity,
            payload,
            &mut encode,
        )
    } else {
        (payload, final0, final1)
    };
    if crate::entropy::range::stats::enabled() {
        let _ = encode(final_gains, &final0, &final1);
    }
    StereoAllocation {
        global_gain: final_gains,
        scalefactors: [final0, final1],
        payload,
        offset,
        shape: [shape0, shape1],
        center: [center0, center1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entropy::{encode_mono_long_frame, MonoLongFrame};
    use crate::quantize::{quantize, step};

    fn build_frame(
        spectrum: &[f64],
        edges: &[usize],
        widths: &[usize],
        gain: u8,
        sf: &[i32],
    ) -> MonoLongFrame {
        let bands = widths.len();
        let mut band_active = vec![false; bands];
        let mut coefficients = vec![Vec::new(); bands];
        for b in 0..bands {
            let delta = step(gain, sf[b]);
            let mut band = Vec::with_capacity(widths[b]);
            let mut any = false;
            for &x in &spectrum[edges[b]..edges[b + 1]] {
                let q = quantize(x, delta);
                any |= q != 0;
                band.push(q);
            }
            if any {
                band_active[b] = true;
                coefficients[b] = band;
            }
        }
        MonoLongFrame {
            global_gain: gain,
            pns_start_band: None,
            tns: None,
            scalefactors: sf.to_vec(),
            band_active,
            pns: vec![None; bands],
            coefficients,
        }
    }

    #[test]
    fn generous_budget_meets_the_thresholds() {
        let edges = crate::container::band_edges(44_100).expect("band edges");
        let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
        let config = crate::psy::PsyConfig::new(44_100, edges);

        let mut spectrum = vec![0.0f64; 1024];
        let mut state = 0x1234_5678u64;
        for (k, slot) in spectrum.iter_mut().enumerate() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 200.0;
            *slot = if k == 100 { 1.0e6 } else { noise };
        }
        let psy = config.analyze(&spectrum);

        let capacity = 100_000;
        let allocation = allocate_mono(
            BandSource::Long {
                spectrum: &spectrum,
            },
            &psy,
            edges,
            &widths,
            capacity,
            true,
            0,
            ShapeSmoothing::None,
            |gain, sf| {
                encode_mono_long_frame(&build_frame(&spectrum, edges, &widths, gain, sf), &widths)
            },
        );
        assert!(allocation.payload.len() <= capacity);

        let mut max_ratio = 0.0f64;
        for b in 0..widths.len() {
            let delta = step(allocation.global_gain, allocation.scalefactors[b]);
            let mut noise = 0.0f64;
            for k in edges[b]..edges[b + 1] {
                let q = quantize(spectrum[k], delta);
                let y = dequantize(q, delta);
                noise += (spectrum[k] - y).powi(2);
            }
            if psy.threshold[b] > 0.0 {
                max_ratio = max_ratio.max(noise / psy.threshold[b]);
            }
        }
        assert!(max_ratio < 1.0, "max noise/threshold ratio {max_ratio}");
    }
}
