//! Psychoacoustic model.
//!
//! Adapted from LAME's `psymodel.c` / `util.c` / `quantize_pvt.c` / `encoder.c`
//! (LGPL-2, compatible with this GPL-2.0-or-later crate): bark partitions,
//! spreading, tonality, ATH, masking, temporal pre-echo control, loudness
//! based ATH adjustment, short blocks and the mid/side threshold correction.
//! The analysis runs on the MDCT coefficients of the current frame, so
//! `energy` and `threshold` are in the same units as the quantization error.
//! This is a deliberate adaptation: LAME analyses a separate FFT, but using
//! the MDCT keeps the thresholds scale-consistent with the quantizer.
//!
//! LAME runs a short-block FFT three times per granule and gives each short
//! block its own scalefactors. TAA has eight short MDCT blocks per frame and
//! shares the scalefactors across the eight windows, so the short analysis
//! runs once per short MDCT block, applies the short pre-echo control across
//! the eight windows, and sums the per-window thresholds into the single
//! threshold vector that the shared-scalefactor allocator consumes.

use std::f64::consts::{LN_10, PI};

use crate::mdct::WindowSequence;

/// Partition width in bark.
const DELBARK: f64 = 0.34;

/// Maximum number of partition bands. A 2048-point analysis at 48 kHz needs
/// about 73 partitions at 1/3 bark, so this is larger than LAME's 64.
const MAX_PARTITIONS: usize = 128;

const LN_TO_LOG10: f64 = LN_10 / 10.0;

const TAB: [f64; 9] = [
    1.0, 0.79433, 0.63096, 0.63096, 0.63096, 0.63096, 0.63096, 0.25119, 0.11749,
];

const MASK_ADD_DELTA: [i32; 9] = [2, 2, 2, 1, 1, 1, 0, 0, -1];

const TABLE2: [f64; 10] = [
    1.33352 * 1.33352,
    1.35879 * 1.35879,
    1.38454 * 1.38454,
    1.39497 * 1.39497,
    1.40548 * 1.40548,
    1.3537 * 1.3537,
    1.30382 * 1.30382,
    1.22321 * 1.22321,
    1.14758 * 1.14758,
    1.0,
];

const MA_MAX_I1: f64 = 3.6517412725483771;
const MA_MAX_I2: f64 = 31.622776601683793;

/// Reference level of a full-scale sine, in dB SPL.
const REFERENCE_SPL: f64 = 96.0;

/// Number of short blocks in an `EIGHT_SHORT` frame.
const SHORT_WINDOWS: usize = 8;

/// Channel roles used by the stateful model: L, R, M, S.
const ROLE_LEFT: usize = 0;
const ROLE_RIGHT: usize = 1;
const ROLE_MID: usize = 2;
const ROLE_SIDE: usize = 3;
const ROLE_COUNT: usize = 4;

/// Long-block temporal pre-echo limits (LAME's `rpelev` / `rpelev2`).
const RPELEV: f64 = 2.0;
const RPELEV2: f64 = 16.0;

/// Short-block pre-echo attenuations (LAME's `NS_PREECHO_ATT*`).
const NS_PREECHO_ATT0: f64 = 0.8;
const NS_PREECHO_ATT1: f64 = 0.6;
const NS_PREECHO_ATT2: f64 = 0.3;
const PCFACT: f64 = 0.6;

/// Default mid/side masking factor (LAME's `NS_MSFIX`).
const NS_MSFIX: f64 = 3.5;

/// Default attack thresholds for the short-block pre-echo control.
const NSATTACKTHRE: f64 = 4.4;
const NSATTACKTHRE_S: f64 = 25.0;

/// Zwicker's analytic bark scale.
fn freq2bark(freq: f64) -> f64 {
    let f = freq.max(0.0) * 0.001;
    13.0 * (0.76 * f).atan() + 3.5 * (f * f / (7.5 * 7.5)).atan()
}

/// Spreading function, normalised so that spreading a flat spectrum keeps it
/// flat.
fn s3_func(bark: f64) -> f64 {
    let mut tempx = bark;
    if tempx >= 0.0 {
        tempx *= 3.0;
    } else {
        tempx *= 1.5;
    }
    let x = if (0.5..=2.5).contains(&tempx) {
        let temp = tempx - 0.5;
        8.0 * (temp * temp - 2.0 * temp)
    } else {
        0.0
    };
    tempx += 0.474;
    let tempy = 15.811389 + 7.5 * tempx - 17.5 * (1.0 + tempx * tempx).sqrt();
    if tempy <= -60.0 {
        return 0.0;
    }
    let mut value = ((x + tempy) * LN_TO_LOG10).exp();
    value /= 0.6609193;
    value
}

/// Absolute threshold of hearing in dB SPL (Bouvigne's fit, as in LAME).
fn ath_db(freq_hz: f64) -> f64 {
    let f = (freq_hz / 1000.0).clamp(0.1, 24.0);
    3.64 * f.powf(-0.8) - 6.8 * (-0.6 * (f - 3.4).powi(2)).exp()
        + 6.0 * (-0.15 * (f - 8.7).powi(2)).exp()
        + 0.0006 * f.powi(4)
}

/// Weight that the mid/side threshold correction uses to move masking
/// between the mid and side channels (LAME's `stereo_demask`).
fn stereo_demask(freq: f64) -> f64 {
    let arg = freq2bark(freq).min(15.5) / 15.5;
    10f64.powf(1.25 * (1.0 - (PI * arg).cos()) - 2.5)
}

/// LAME's `snr_between`: SNR below `bvl_a`, linear to `snr_b` at `bvl_b`.
fn snr_between(bval: f64, snr_a: f64, snr_b: f64, bvl_a: f64, bvl_b: f64) -> f64 {
    if bval >= bvl_a {
        snr_b * (bval - bvl_a) / (bvl_b - bvl_a) + snr_a * (bvl_b - bval) / (bvl_b - bvl_a)
    } else {
        snr_a
    }
}

/// Loudness-based ATH scaling (LAME's `athAdjust`), minus its encoder-scale
/// fixpoint offset so that a factor of 1 leaves the threshold unchanged.
///
/// Only the part of `x` above `floor_db` is reduced. Quiet passages lower
/// the threshold, but never below the hearing minimum.
fn ath_adjust(factor: f64, x: f64, floor_db: f64) -> f64 {
    if factor >= 1.0 {
        return x;
    }
    const O: f64 = 90.30873362;
    let v = factor * factor;
    let mut w = 0.0;
    if v > 1e-20 {
        w = 1.0 + (10.0 / O) * v.log10();
    }
    if w < 0.0 {
        w = 0.0;
    }
    let u = (10.0 * x.log10() - floor_db) * w + floor_db;
    10f64.powf(0.1 * u)
}

/// Geometric interpolation (LAME's `NS_INTERP`).
fn ns_interp(x: f64, y: f64, r: f64) -> f64 {
    if r >= 1.0 {
        x
    } else if r <= 0.0 {
        y
    } else if y > 0.0 {
        (x / y).powf(r) * y
    } else {
        0.0
    }
}

/// Constant tables for one block size (long or short).
#[derive(Debug, Clone)]
struct ModelLayout {
    fft_size: usize,
    mdct_size: usize,
    npart: usize,
    nbands: usize,
    numlines: Vec<usize>,
    s3: Vec<Vec<f64>>,
    s3ind: Vec<(usize, usize)>,
    minval: Vec<f64>,
    masking_lower: Vec<f64>,
    bo: Vec<usize>,
    bo_weight: Vec<f64>,
    /// Base absolute threshold per scalefactor band, in squared MDCT units.
    ath_band: Vec<f64>,
    /// Lowest ATH energy (in dB) for the `athAdjust` curve of each band.
    ath_band_floor_db: Vec<f64>,
    /// Base absolute threshold per partition, in squared MDCT units.
    ath_cb: Vec<f64>,
    mld_cb: Vec<f64>,
    edges: Vec<usize>,
}

impl ModelLayout {
    fn new(
        sample_rate: f64,
        fft_size: usize,
        mdct_size: usize,
        edges: &[usize],
        short: bool,
    ) -> Self {
        let sfreq = sample_rate / fft_size as f64;
        let mut partition = vec![0usize; fft_size / 2 + 1];
        let mut numlines = Vec::with_capacity(MAX_PARTITIONS);
        let mut b_frq = vec![0.0f64; MAX_PARTITIONS + 1];
        let mut j = 0usize;
        let mut ni = 0usize;

        for i in 0..MAX_PARTITIONS {
            let bark1 = freq2bark(sfreq * j as f64);
            b_frq[i] = sfreq * j as f64;
            let mut j2 = j;
            while j2 <= fft_size / 2 && freq2bark(sfreq * j2 as f64) - bark1 < DELBARK {
                j2 += 1;
            }
            let nl = j2 - j;
            numlines.push(nl);
            ni = i + 1;
            while j < j2 && j <= fft_size / 2 {
                partition[j] = i;
                j += 1;
            }
            if j > fft_size / 2 {
                break;
            }
        }
        b_frq[ni] = sfreq * j as f64;
        let npart = ni;
        assert!(npart <= MAX_PARTITIONS, "too many partitions");

        let mut bval = vec![0.0f64; npart];
        let mut bval_width = vec![0.0f64; npart];
        let mut j = 0usize;
        for k in 0..npart {
            let w = numlines[k];
            let bark1 = freq2bark(sfreq * j as f64);
            let bark2 = freq2bark(sfreq * (j + w - 1) as f64);
            bval[k] = 0.5 * (bark1 + bark2);
            let bark1 = freq2bark(sfreq * (j as f64 - 0.5));
            let bark2 = freq2bark(sfreq * (j + w) as f64 - 0.5);
            bval_width[k] = bark2 - bark1;
            j += w;
        }

        // Spreading matrix. The long block is unnormalised (SNR 0); the short
        // block uses LAME's short-block SNR normalisation.
        let mut norm = vec![1.0f64; npart];
        if short {
            for (i, slot) in norm.iter_mut().enumerate() {
                let snr = snr_between(bval[i], -8.25, -4.5, 13.0, 24.0);
                *slot = 10f64.powf(snr / 10.0);
            }
        }
        let mut s3 = vec![vec![0.0f64; npart]; npart];
        for i in 0..npart {
            for j in 0..npart {
                s3[i][j] = s3_func(bval[i] - bval[j]) * bval_width[j] * norm[i];
            }
        }
        let mut s3ind = Vec::with_capacity(npart);
        for row in s3.iter() {
            let first = row.iter().position(|&v| v > 0.0).unwrap_or(0);
            let last = row
                .iter()
                .rposition(|&v| v > 0.0)
                .unwrap_or(npart.saturating_sub(1));
            s3ind.push((first, last));
        }

        // minval: an ISO MPEG-1 low-frequency masking limit (as in LAME).
        let mut minval = vec![0.0f64; npart];
        for i in 0..npart {
            let b = bval[i];
            let mut x = if short {
                let mut x = 7.0 * (b / 12.0 - 1.0);
                if b > 12.0 {
                    x *= 1.0 + (1.0 + x).ln() * 3.1;
                }
                if b < 12.0 {
                    x *= 1.0 + (1.0 - x).ln() * 2.3;
                }
                x
            } else {
                20.0 * (b / 10.0 - 1.0)
            };
            if x > 6.0 {
                x = 30.0;
            }
            if x < 0.0 {
                x = 0.0;
            }
            if sample_rate < 44_000.0 {
                x = 30.0;
            }
            x -= 8.0;
            minval[i] = 10f64.powf(x / 10.0) * numlines[i] as f64;
        }

        // masking_lower: LAME's VBR_q = 4 schedule.
        let mut masking_lower = vec![1.0f64; npart];
        let sk = -7.4;
        for (b, slot) in masking_lower.iter_mut().enumerate() {
            let m = (npart - b) as f64 / npart as f64;
            *slot = 10f64.powf(sk * m * 0.1);
        }

        let mdct_freq_frac = sample_rate / (2.0 * mdct_size as f64);
        let deltafreq = fft_size as f64 / (2.0 * mdct_size as f64);
        let nbands = edges.len() - 1;
        let mut bo = vec![0usize; nbands];
        let mut bo_weight = vec![0.0f64; nbands];
        for (sfb, pair) in edges.windows(2).enumerate() {
            let end = pair[1];
            let mut i2 = (0.5 + deltafreq * (end as f64 - 0.5)).floor() as isize;
            if i2 > (fft_size / 2) as isize {
                i2 = (fft_size / 2) as isize;
            }
            let i2 = i2 as usize;
            let bo_sb = partition[i2.min(fft_size / 2)];
            bo[sfb] = bo_sb;
            let f_tmp = mdct_freq_frac * end as f64;
            let lo = b_frq[bo_sb];
            let hi = b_frq[(bo_sb + 1).min(MAX_PARTITIONS)];
            let w = if hi > lo {
                ((f_tmp - lo) / (hi - lo)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            bo_weight[sfb] = w;
        }
        // The last band runs to Nyquist: give it every remaining partition.
        if nbands > 0 {
            bo[nbands - 1] = npart;
            bo_weight[nbands - 1] = 1.0;
        }

        // Absolute threshold, expressed in squared MDCT units for this block
        // size. The window sum scales with the MDCT length.
        let sum_w: f64 = (0..fft_size)
            .map(|n| (PI / fft_size as f64 * (n as f64 + 0.5)).sin())
            .sum();
        let ath_ref = (32768.0 * sum_w / 2.0).powi(2);
        let bin_hz = sample_rate / fft_size as f64;
        // Hearing minimum (LAME's floor at the minimum of the ATH curve).
        let floor_line_db = 10.0 * ath_ref.log10() + ath_db(3400.0) - REFERENCE_SPL;
        let mut ath_band = vec![0.0f64; nbands];
        let mut ath_band_floor_db = vec![0.0f64; nbands];
        for (b, pair) in edges.windows(2).enumerate() {
            let (start, end) = (pair[0], pair[1]);
            let width = end.saturating_sub(start);
            let mut min_level = f64::MAX;
            for k in start..end {
                let f = k as f64 * bin_hz;
                let level = ath_ref * 10f64.powf((ath_db(f) - REFERENCE_SPL) / 10.0);
                min_level = min_level.min(level);
            }
            if min_level == f64::MAX {
                min_level = 0.0;
            }
            ath_band[b] = min_level * width as f64;
            ath_band_floor_db[b] = floor_line_db + 10.0 * (width.max(1) as f64).log10();
        }

        // Per-partition ATH and stereo demasking weights (M/S correction).
        let mut ath_cb = vec![0.0f64; npart];
        let mut mld_cb = vec![0.0f64; npart];
        let mut j = 0usize;
        for k in 0..npart {
            let nl = numlines[k];
            let center = bin_hz * (j as f64 + nl as f64 / 2.0);
            mld_cb[k] = stereo_demask(center);
            let mut min_level = f64::MAX;
            for _ in 0..nl {
                let f = j as f64 * bin_hz;
                let level = ath_ref * 10f64.powf((ath_db(f) - REFERENCE_SPL) / 10.0);
                min_level = min_level.min(level);
                j += 1;
            }
            if min_level == f64::MAX {
                min_level = 0.0;
            }
            ath_cb[k] = min_level * nl as f64;
        }

        Self {
            fft_size,
            mdct_size,
            npart,
            nbands,
            numlines,
            s3,
            s3ind,
            minval,
            masking_lower,
            bo,
            bo_weight,
            ath_band,
            ath_band_floor_db,
            ath_cb,
            mld_cb,
            edges: edges.to_vec(),
        }
    }

    fn mask_index(&self, max: &[f64], avg: &[f64]) -> Vec<usize> {
        let npart = self.npart;
        let last_tab = TAB.len() - 1;
        let mut idx = vec![0usize; npart];
        let numlines = &self.numlines;

        let mut a = avg[0] + avg[1];
        if a > 0.0 {
            let m = max[0].max(max[1]);
            let denom = (numlines[0] + numlines[1] - 1) as f64;
            a = 20.0 * (m * 2.0 - a) / (a * denom);
            idx[0] = (a as isize).clamp(0, last_tab as isize) as usize;
        }
        for b in 1..npart - 1 {
            let a0 = avg[b - 1] + avg[b] + avg[b + 1];
            if a0 > 0.0 {
                let m = max[b - 1].max(max[b]).max(max[b + 1]);
                let denom = (numlines[b - 1] + numlines[b] + numlines[b + 1] - 1) as f64;
                let a = 20.0 * (m * 3.0 - a0) / (a0 * denom);
                idx[b] = (a as isize).clamp(0, last_tab as isize) as usize;
            }
        }
        let b = npart - 1;
        let a0 = avg[b - 1] + avg[b];
        if a0 > 0.0 {
            let m = max[b - 1].max(max[b]);
            let denom = (numlines[b - 1] + numlines[b] - 1) as f64;
            let a = 20.0 * (m * 2.0 - a0) / (a0 * denom);
            idx[b] = (a as isize).clamp(0, last_tab as isize) as usize;
        }
        idx
    }

    /// Partition energies and raw spread masking energy (before the temporal
    /// pre-echo limit and before `bound_threshold`).
    fn spread_partitions(&self, spectrum: &[f64]) -> SpreadData {
        let mut power = vec![0.0f64; self.fft_size / 2 + 1];
        for (k, &x) in spectrum.iter().take(self.mdct_size).enumerate() {
            power[k] = x * x;
        }

        let mut eb = vec![0.0f64; self.npart];
        let mut max = vec![0.0f64; self.npart];
        let mut avg = vec![0.0f64; self.npart];
        let mut j = 0usize;
        for p in 0..self.npart {
            let mut ebb = 0.0f64;
            let mut peak = 0.0f64;
            for _ in 0..self.numlines[p] {
                let e = power[j];
                ebb += e;
                if e > peak {
                    peak = e;
                }
                j += 1;
            }
            eb[p] = ebb;
            max[p] = peak;
            avg[p] = ebb / self.numlines[p] as f64;
        }

        let mask_idx = self.mask_index(&max, &avg);
        let mut ecb = vec![0.0f64; self.npart];
        let mut avg_mask = vec![0.0f64; self.npart];
        for b in 0..self.npart {
            let (kk0, kk1) = self.s3ind[b];
            let delta = MASK_ADD_DELTA[mask_idx[b]];
            let mut dd = mask_idx[kk0] as i32;
            let mut dd_n = 1i32;
            let mut spread = self.s3[b][kk0] * eb[kk0] * TAB[mask_idx[kk0]];
            for kk in kk0 + 1..=kk1 {
                dd += mask_idx[kk] as i32;
                dd_n += 1;
                let x = self.s3[b][kk] * eb[kk] * TAB[mask_idx[kk]];
                spread = mask_add(spread, x, kk as isize - b as isize, delta);
            }
            let dd = ((1 + 2 * dd) / (2 * dd_n)) as usize;
            let am = TAB[dd.min(TAB.len() - 1)] * 0.5;
            ecb[b] = spread * am;
            avg_mask[b] = am;
        }
        SpreadData {
            eb,
            max,
            ecb,
            avg_mask,
        }
    }

    fn bound(&self, b: usize, thr: f64, max: f64, avg_mask: f64, eb: f64) -> f64 {
        bound_threshold(
            thr,
            max,
            self.minval[b],
            avg_mask,
            self.masking_lower[b],
            eb,
        )
        .max(0.0)
    }

    /// Bound every partition without temporal control (used by the pure,
    /// stateless API and by the short-block analysis before short pre-echo).
    fn bound_all(&self, spread: &SpreadData) -> Vec<f64> {
        (0..self.npart)
            .map(|b| {
                self.bound(
                    b,
                    spread.ecb[b],
                    spread.max[b],
                    spread.avg_mask[b],
                    spread.eb[b],
                )
            })
            .collect()
    }

    fn map_to_bands(&self, eb: &[f64], thr: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let mut enn = vec![0.0f64; self.nbands];
        let mut thm = vec![0.0f64; self.nbands];
        let mut b = 0usize;
        let mut en = 0.0f64;
        let mut th = 0.0f64;
        for sb in 0..self.nbands {
            let bo_sb = self.bo[sb].min(self.npart);
            while b < bo_sb {
                en += eb[b];
                th += thr[b];
                b += 1;
            }
            if b >= self.npart {
                enn[sb] = en;
                thm[sb] = th;
                break;
            }
            let w_curr = self.bo_weight[sb];
            let w_next = 1.0 - w_curr;
            en += w_curr * eb[b];
            th += w_curr * thr[b];
            enn[sb] = en;
            thm[sb] = th;
            en = w_next * eb[b];
            th = w_next * thr[b];
            b += 1;
        }
        (enn, thm)
    }

    fn apply_ath_floor(&self, thresholds: &mut [f64], adjust_factor: f64) {
        for (b, slot) in thresholds.iter_mut().enumerate() {
            let floor = ath_adjust(adjust_factor, self.ath_band[b], self.ath_band_floor_db[b]);
            *slot = slot.max(floor);
        }
    }

    fn bands_with_ath(&self, eb: &[f64], thr: &[f64], adjust_factor: f64) -> (Vec<f64>, Vec<f64>) {
        let (energy, mut threshold) = self.map_to_bands(eb, thr);
        self.apply_ath_floor(&mut threshold, adjust_factor);
        (energy, threshold)
    }
}

struct SpreadData {
    eb: Vec<f64>,
    max: Vec<f64>,
    ecb: Vec<f64>,
    avg_mask: Vec<f64>,
}

/// Constant model tables for one sample rate and band layout.
#[derive(Debug, Clone)]
pub struct PsyConfig {
    sample_rate: u32,
    long: ModelLayout,
    short: ModelLayout,
    eql_w: Vec<f64>,
    vo_scale: f64,
}

/// Per-band energy and masking threshold for one frame.
#[derive(Debug, Clone)]
pub struct PsyFrame {
    /// Band energy, in squared MDCT coefficient units.
    pub energy: Vec<f64>,
    /// Allowed noise, in squared MDCT coefficient units.
    pub threshold: Vec<f64>,
    /// A simple perceptual-entropy estimate, for debugging.
    pub pe: f64,
}

/// Long or short stereo analysis, in both coding views.
#[derive(Debug, Clone)]
pub struct StereoPsy {
    /// Left and right channels.
    pub lr: (PsyFrame, PsyFrame),
    /// Mid and side channels, with the M/S threshold correction applied.
    pub ms: (PsyFrame, PsyFrame),
}

/// Partition-level intermediate result.
#[derive(Debug, Clone)]
struct PartitionAnalysis {
    eb: Vec<f64>,
    thr: Vec<f64>,
}

/// Running history of the stateful psychoacoustic model.
///
/// One instance lives for a whole stream. It holds the temporal pre-echo
/// history, the short-block attack history and the loudness/ATH adjustment
/// state. Call [`PsyState::analyze_frame_mono`] or
/// [`PsyState::analyze_frame_stereo`] once per frame, in frame order.
#[derive(Debug, Clone)]
pub struct PsyState {
    nb_l1: Vec<Vec<f64>>,
    nb_l2: Vec<Vec<f64>>,
    prev_short_thm: Vec<Vec<[f64; 2]>>,
    last_short_attacks: [i32; ROLE_COUNT],
    last_short_amp: [f64; ROLE_COUNT],
    last_sequence: WindowSequence,
    loudness_prev: [f64; 2],
    ath_adjust_factor: f64,
    ath_adjust_limit: f64,
}

const SHORT_EDGES_44100: [usize; 15] = [0, 2, 3, 4, 5, 7, 8, 11, 14, 19, 25, 34, 46, 66, 128];
const SHORT_EDGES_48000: [usize; 15] = [0, 1, 2, 4, 5, 6, 8, 10, 13, 18, 24, 32, 43, 63, 128];

fn perceptual_entropy(energy: &[f64], threshold: &[f64]) -> f64 {
    energy
        .iter()
        .zip(threshold)
        .map(|(&e, &t)| {
            if e > t && t > 0.0 {
                (e / t).log2()
            } else {
                0.0
            }
        })
        .sum()
}

fn psycho_loudness_approx(spectrum: &[f64], eql_w: &[f64], vo_scale: f64) -> f64 {
    let mut loudness_power = 0.0;
    for (&value, &weight) in spectrum.iter().zip(eql_w) {
        loudness_power += value * value * weight;
    }
    loudness_power * vo_scale
}

fn make_frame(
    layout: &ModelLayout,
    eb: &[f64],
    thr: &[f64],
    adjust_factor: f64,
    keep_original_threshold: bool,
) -> PsyFrame {
    let (energy, threshold) = layout.bands_with_ath(eb, thr, adjust_factor);
    let pe = if keep_original_threshold {
        perceptual_entropy(&energy, &threshold)
    } else {
        0.0
    };
    PsyFrame {
        pe,
        energy,
        threshold,
    }
}

impl PsyConfig {
    /// Build the model for `sample_rate` and long-block `edges`, using the
    /// standard short-block band layout.
    pub fn new(sample_rate: u32, edges: &[usize]) -> Self {
        let short_edges = match sample_rate {
            44_100 => &SHORT_EDGES_44100[..],
            48_000 => &SHORT_EDGES_48000[..],
            _ => &SHORT_EDGES_44100[..],
        };
        Self::new_with_short(sample_rate, edges, short_edges)
    }

    /// Build the model with explicit long- and short-block band layouts.
    pub fn new_with_short(sample_rate: u32, edges: &[usize], short_edges: &[usize]) -> Self {
        let long = ModelLayout::new(sample_rate as f64, 2048, 1024, edges, false);
        let short = ModelLayout::new(sample_rate as f64, 256, 128, short_edges, true);

        // Equal-loudness weights based on the ATH curve (LAME's eql_w).
        let mut eql_w = Vec::with_capacity(long.mdct_size);
        let freq_inc = sample_rate as f64 / long.fft_size as f64;
        let mut balance = 0.0;
        for k in 0..long.mdct_size {
            let freq = k as f64 * freq_inc;
            let w = 1.0 / 10f64.powf(ath_db(freq) / 10.0);
            eql_w.push(w);
            balance += w;
        }
        if balance > 0.0 {
            for w in eql_w.iter_mut() {
                *w /= balance;
            }
        }
        // Calibrate the loudness approximation so that full-scale white
        // noise gives about 1.0, like LAME's VO_SCALE.
        let noise_variance = 32768.0 * 32768.0 / 3.0;
        let vo_scale = 1.0 / (noise_variance * (long.mdct_size as f64 / 2.0));

        Self {
            sample_rate,
            long,
            short,
            eql_w,
            vo_scale,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn bands(&self) -> usize {
        self.long.nbands
    }

    pub fn edges(&self) -> &[usize] {
        &self.long.edges
    }

    pub fn short_bands(&self) -> usize {
        self.short.nbands
    }

    pub fn short_edges(&self) -> &[usize] {
        &self.short.edges
    }

    /// Stateless long-block analysis (no temporal pre-echo, no loudness ATH
    /// adjustment). Kept for analysis tools and for callers that do not need
    /// frame-to-frame history; the encoder uses [`PsyState`].
    pub fn analyze(&self, spectrum: &[f64]) -> PsyFrame {
        let parts = self.analyze_partitions_stateless(&self.long, spectrum);
        make_frame(&self.long, &parts.eb, &parts.thr, 1.0, true)
    }

    /// Stateless stereo analysis, returning the two coded-channel thresholds
    /// for the given M/S split: bands below `ms_start_band` use the corrected
    /// M/S thresholds, bands from `ms_start_band` on use L/R.
    pub fn analyze_stereo(
        &self,
        left: &[f64],
        right: &[f64],
        mid: &[f64],
        side: &[f64],
        ms_start_band: Option<u8>,
    ) -> (PsyFrame, PsyFrame) {
        let pl = self.analyze_partitions_stateless(&self.long, left);
        let pr = self.analyze_partitions_stateless(&self.long, right);
        let pm = self.analyze_partitions_stateless(&self.long, mid);
        let ps = self.analyze_partitions_stateless(&self.long, side);
        let (thr_m, thr_s) = ms_thresholds(&self.long, &pl, &pr, &pm, &ps, 1.0);

        let (eb_l, thm_l) = self.long.bands_with_ath(&pl.eb, &pl.thr, 1.0);
        let (eb_r, thm_r) = self.long.bands_with_ath(&pr.eb, &pr.thr, 1.0);
        let (eb_m, thm_m) = self.long.bands_with_ath(&pm.eb, &thr_m, 1.0);
        let (eb_s, thm_s) = self.long.bands_with_ath(&ps.eb, &thr_s, 1.0);

        let split = ms_start_band.map(usize::from).unwrap_or(0);
        let use_ms = |b: usize| ms_start_band.is_some() && b < split;

        let mut e0 = Vec::with_capacity(self.long.nbands);
        let mut t0 = Vec::with_capacity(self.long.nbands);
        let mut e1 = Vec::with_capacity(self.long.nbands);
        let mut t1 = Vec::with_capacity(self.long.nbands);
        for b in 0..self.long.nbands {
            let ms = use_ms(b);
            e0.push(if ms { eb_m[b] } else { eb_l[b] });
            t0.push(if ms { thm_m[b] } else { thm_l[b] });
            e1.push(if ms { eb_s[b] } else { eb_r[b] });
            t1.push(if ms { thm_s[b] } else { thm_r[b] });
        }

        (
            PsyFrame {
                pe: perceptual_entropy(&e0, &t0),
                energy: e0,
                threshold: t0,
            },
            PsyFrame {
                pe: perceptual_entropy(&e1, &t1),
                energy: e1,
                threshold: t1,
            },
        )
    }

    fn analyze_partitions_stateless(
        &self,
        layout: &ModelLayout,
        spectrum: &[f64],
    ) -> PartitionAnalysis {
        let spread = layout.spread_partitions(spectrum);
        let thr = layout.bound_all(&spread);
        PartitionAnalysis { eb: spread.eb, thr }
    }
}

impl PsyState {
    /// Create a fresh model state for `config`.
    pub fn new(config: &PsyConfig) -> Self {
        let npart = config.long.npart;
        let nshort = config.short.nbands;
        Self {
            nb_l1: vec![vec![1e20f64; npart]; ROLE_COUNT],
            nb_l2: vec![vec![1e20f64; npart]; ROLE_COUNT],
            prev_short_thm: vec![vec![[1e20f64; 2]; nshort]; ROLE_COUNT],
            last_short_attacks: [0; ROLE_COUNT],
            last_short_amp: [0.0; ROLE_COUNT],
            last_sequence: WindowSequence::OnlyLong,
            loudness_prev: [0.0; 2],
            ath_adjust_factor: 0.01,
            ath_adjust_limit: 1.0,
        }
    }

    /// Current loudness-based ATH factor (1.0 = no reduction).
    pub fn ath_adjust_factor(&self) -> f64 {
        self.ath_adjust_factor
    }

    /// Analyse one mono frame. `long_spectrum` is always required: it updates
    /// the long-block history and the loudness/ATH state. When `short_spectra`
    /// is `Some`, the eight short spectra are analysed and the returned frame
    /// is the aggregated short-block result.
    pub fn analyze_frame_mono(
        &mut self,
        config: &PsyConfig,
        long_spectrum: &[f64],
        short_spectra: Option<&[Vec<f64>]>,
        sequence: WindowSequence,
    ) -> PsyFrame {
        let previous = self.last_sequence;
        self.update_ath(config, &[long_spectrum]);
        // Keep the long-block history up to date even on short frames.
        let long_part = self.analyze_long_role(&config.long, ROLE_LEFT, long_spectrum, previous);
        let result = if let Some(short) = short_spectra {
            self.analyze_short_mono_inner(config, short, previous)
        } else {
            make_frame(
                &config.long,
                &long_part.eb,
                &long_part.thr,
                self.ath_adjust_factor,
                true,
            )
        };
        self.last_sequence = sequence;
        result
    }

    /// Analyse one stereo frame. Mid and side spectra are derived from the
    /// left/right spectra. The state advances once per frame, independently
    /// of the coding mode chosen afterwards.
    pub fn analyze_frame_stereo(
        &mut self,
        config: &PsyConfig,
        left_long: &[f64],
        right_long: &[f64],
        short_spectra: Option<(&[Vec<f64>], &[Vec<f64>])>,
        sequence: WindowSequence,
    ) -> StereoPsy {
        let previous = self.last_sequence;
        self.update_ath(config, &[left_long, right_long]);
        let mid_long: Vec<f64> = left_long
            .iter()
            .zip(right_long)
            .map(|(&l, &r)| (l + r) * std::f64::consts::FRAC_1_SQRT_2)
            .collect();
        let side_long: Vec<f64> = left_long
            .iter()
            .zip(right_long)
            .map(|(&l, &r)| (l - r) * std::f64::consts::FRAC_1_SQRT_2)
            .collect();
        let pl = self.analyze_long_role(&config.long, ROLE_LEFT, left_long, previous);
        let pr = self.analyze_long_role(&config.long, ROLE_RIGHT, right_long, previous);
        let pm = self.analyze_long_role(&config.long, ROLE_MID, &mid_long, previous);
        let ps = self.analyze_long_role(&config.long, ROLE_SIDE, &side_long, previous);

        let result = if let Some((l_short, r_short)) = short_spectra {
            let mid_short = combine_short(l_short, r_short, 1.0);
            let side_short = combine_short(l_short, r_short, -1.0);
            self.analyze_short_stereo_inner(
                config,
                [l_short, r_short, &mid_short, &side_short],
                previous,
            )
        } else {
            let (thr_m, thr_s) =
                ms_thresholds(&config.long, &pl, &pr, &pm, &ps, self.ath_adjust_factor);
            let lr = (
                make_frame(&config.long, &pl.eb, &pl.thr, self.ath_adjust_factor, true),
                make_frame(&config.long, &pr.eb, &pr.thr, self.ath_adjust_factor, true),
            );
            let ms = (
                make_frame(&config.long, &pm.eb, &thr_m, self.ath_adjust_factor, true),
                make_frame(&config.long, &ps.eb, &thr_s, self.ath_adjust_factor, true),
            );
            StereoPsy { lr, ms }
        };
        self.last_sequence = sequence;
        result
    }

    fn update_ath(&mut self, config: &PsyConfig, long_spectra: &[&[f64]]) {
        let mut current = [0.0f64; 2];
        for (ch, spectrum) in long_spectra.iter().take(2).enumerate() {
            current[ch] = psycho_loudness_approx(spectrum, &config.eql_w, config.vo_scale);
        }
        let stereo = long_spectra.len() >= 2;
        let prev_sum = if stereo {
            self.loudness_prev[0] + self.loudness_prev[1]
        } else {
            2.0 * self.loudness_prev[0]
        };
        let curr_sum = if stereo {
            current[0] + current[1]
        } else {
            2.0 * current[0]
        };
        let max_pow = prev_sum.max(curr_sum) * 0.5;

        if max_pow > 0.03125 {
            if self.ath_adjust_factor >= 1.0 {
                self.ath_adjust_factor = 1.0;
            } else if self.ath_adjust_factor < self.ath_adjust_limit {
                self.ath_adjust_factor = self.ath_adjust_limit;
            }
            self.ath_adjust_limit = 1.0;
        } else {
            let adj_lim_new = 31.98 * max_pow + 0.000625;
            if self.ath_adjust_factor >= adj_lim_new {
                self.ath_adjust_factor *= adj_lim_new * 0.075 + 0.925;
                if self.ath_adjust_factor < adj_lim_new {
                    self.ath_adjust_factor = adj_lim_new;
                }
            } else if self.ath_adjust_limit >= adj_lim_new {
                self.ath_adjust_factor = adj_lim_new;
            } else if self.ath_adjust_factor < self.ath_adjust_limit {
                self.ath_adjust_factor = self.ath_adjust_limit;
            }
            self.ath_adjust_limit = adj_lim_new;
        }
        self.loudness_prev = current;
    }

    fn analyze_long_role(
        &mut self,
        layout: &ModelLayout,
        role: usize,
        spectrum: &[f64],
        previous: WindowSequence,
    ) -> PartitionAnalysis {
        let spread = layout.spread_partitions(spectrum);
        let mut thr = vec![0.0f64; layout.npart];
        for b in 0..layout.npart {
            let ecb = spread.ecb[b];
            let limited = match previous {
                WindowSequence::EightShort => {
                    let limit = RPELEV * self.nb_l1[role][b];
                    if limit > 0.0 {
                        ecb.min(limit)
                    } else {
                        ecb.min(spread.eb[b] * NS_PREECHO_ATT2)
                    }
                }
                _ => {
                    let mut limit2 = RPELEV2 * self.nb_l2[role][b];
                    let mut limit1 = RPELEV * self.nb_l1[role][b];
                    if limit2 <= 0.0 {
                        limit2 = ecb;
                    }
                    if limit1 <= 0.0 {
                        limit1 = ecb;
                    }
                    let limit = if previous == WindowSequence::OnlyLong {
                        limit1.min(limit2)
                    } else {
                        limit1
                    };
                    ecb.min(limit)
                }
            };
            self.nb_l2[role][b] = self.nb_l1[role][b];
            self.nb_l1[role][b] = ecb;
            thr[b] = layout.bound(b, limited, spread.max[b], spread.avg_mask[b], spread.eb[b]);
        }
        PartitionAnalysis { eb: spread.eb, thr }
    }

    fn analyze_short_mono_inner(
        &mut self,
        config: &PsyConfig,
        short: &[Vec<f64>],
        previous: WindowSequence,
    ) -> PsyFrame {
        let layout = &config.short;
        assert_eq!(short.len(), SHORT_WINDOWS);
        let mut parts = Vec::with_capacity(1);
        let mut role_parts = Vec::with_capacity(SHORT_WINDOWS);
        for spectrum in short {
            let spread = layout.spread_partitions(spectrum);
            let thr = layout.bound_all(&spread);
            role_parts.push(PartitionAnalysis { eb: spread.eb, thr });
        }
        parts.push(role_parts);
        let frames = self.finish_short_roles(config, &parts, &[short], 1, previous);
        frames.into_iter().next().unwrap()
    }

    fn analyze_short_stereo_inner(
        &mut self,
        config: &PsyConfig,
        spectra: [&[Vec<f64>]; 4],
        previous: WindowSequence,
    ) -> StereoPsy {
        let layout = &config.short;
        for spectra_set in spectra {
            assert_eq!(spectra_set.len(), SHORT_WINDOWS);
        }
        let mut parts: Vec<Vec<PartitionAnalysis>> = Vec::with_capacity(ROLE_COUNT);
        for role in 0..ROLE_COUNT {
            let mut role_parts = Vec::with_capacity(SHORT_WINDOWS);
            for spectrum in spectra[role] {
                let spread = layout.spread_partitions(spectrum);
                let thr = layout.bound_all(&spread);
                role_parts.push(PartitionAnalysis { eb: spread.eb, thr });
            }
            parts.push(role_parts);
        }
        // M/S threshold correction for each of the eight short blocks.
        for w in 0..SHORT_WINDOWS {
            let (thr_m, thr_s) = ms_thresholds(
                layout,
                &parts[ROLE_LEFT][w],
                &parts[ROLE_RIGHT][w],
                &parts[ROLE_MID][w],
                &parts[ROLE_SIDE][w],
                self.ath_adjust_factor,
            );
            parts[ROLE_MID][w].thr = thr_m;
            parts[ROLE_SIDE][w].thr = thr_s;
        }
        let frames = self.finish_short_roles(config, &parts, &spectra, ROLE_COUNT, previous);
        let mut iter = frames.into_iter();
        StereoPsy {
            lr: (iter.next().unwrap(), iter.next().unwrap()),
            ms: (iter.next().unwrap(), iter.next().unwrap()),
        }
    }

    fn finish_short_roles(
        &mut self,
        config: &PsyConfig,
        parts: &[Vec<PartitionAnalysis>],
        spectra: &[&[Vec<f64>]],
        roles: usize,
        previous: WindowSequence,
    ) -> Vec<PsyFrame> {
        let layout = &config.short;
        let cutoff = layout.fft_size / 4;
        let mut frames = Vec::with_capacity(roles);
        let have_history = previous == WindowSequence::EightShort;
        for role in 0..roles {
            let spec_set = spectra[role];
            let mut band_eb = vec![vec![0.0f64; layout.nbands]; SHORT_WINDOWS];
            let mut band_thr = vec![vec![0.0f64; layout.nbands]; SHORT_WINDOWS];
            for w in 0..SHORT_WINDOWS {
                let (eb, thr) = layout.map_to_bands(&parts[role][w].eb, &parts[role][w].thr);
                band_eb[w] = eb;
                band_thr[w] = thr;
            }

            // Attack detection from the high-passed energy of each short
            // block (the MDCT-domain equivalent of LAME's fs/4 HPF).
            let mut amps = [0.0f64; SHORT_WINDOWS];
            for w in 0..SHORT_WINDOWS {
                let spectrum = &spec_set[w];
                let mut energy = 0.0f64;
                for &x in spectrum.iter().skip(cutoff).take(layout.mdct_size - cutoff) {
                    energy += x * x;
                }
                amps[w] = energy.sqrt();
            }
            let prev_amp = if have_history {
                self.last_short_amp[role]
            } else {
                0.0
            };
            let threshold = if role == ROLE_SIDE {
                NSATTACKTHRE_S
            } else {
                NSATTACKTHRE
            };
            let mut attacks = [0i32; SHORT_WINDOWS];
            for w in 0..SHORT_WINDOWS {
                let p = amps[w];
                let prev = if w == 0 { prev_amp } else { amps[w - 1] };
                let intensity = if prev <= 0.0 {
                    if p > 0.0 {
                        f64::INFINITY
                    } else {
                        0.0
                    }
                } else if p > prev {
                    p / prev
                } else if prev > p * 10.0 && p > 0.0 {
                    prev / (p * 10.0)
                } else {
                    0.0
                };
                if intensity > threshold {
                    attacks[w] = 1;
                }
            }

            let mut final_energy = vec![0.0f64; layout.nbands];
            let mut final_threshold = vec![0.0f64; layout.nbands];
            for b in 0..layout.nbands {
                let floor = SHORT_WINDOWS as f64
                    * ath_adjust(
                        self.ath_adjust_factor,
                        layout.ath_band[b],
                        layout.ath_band_floor_db[b],
                    );
                let prev_last = if have_history {
                    self.prev_short_thm[role][b][1]
                } else {
                    1e20
                };
                let prev_second_last = if have_history {
                    self.prev_short_thm[role][b][0]
                } else {
                    1e20
                };
                let last_attacks = if have_history {
                    self.last_short_attacks[role]
                } else {
                    0
                };
                let mut new_thm = [0.0f64; SHORT_WINDOWS];
                for w in 0..SHORT_WINDOWS {
                    let mut thmm = band_thr[w][b] * NS_PREECHO_ATT0;
                    let mut t1 = thmm;
                    let mut t2 = thmm;
                    let prev_thm = if w > 0 { new_thm[w - 1] } else { prev_last };
                    if attacks[w] >= 2 || (w + 1 < SHORT_WINDOWS && attacks[w + 1] == 1) {
                        t1 = ns_interp(prev_thm, thmm, NS_PREECHO_ATT1 * PCFACT);
                    }
                    thmm = thmm.min(t1);
                    if attacks[w] == 1 {
                        t2 = ns_interp(prev_thm, thmm, NS_PREECHO_ATT2 * PCFACT);
                    } else if (w == 0 && last_attacks == 3) || (w > 0 && attacks[w - 1] == 3) {
                        let prev2 = match w {
                            0 => prev_second_last,
                            1 => prev_last,
                            _ => new_thm[w - 2],
                        };
                        t2 = ns_interp(prev2, thmm, NS_PREECHO_ATT2 * PCFACT);
                    }
                    thmm = thmm.min(t2);
                    new_thm[w] = thmm;
                    final_energy[b] += band_eb[w][b];
                    final_threshold[b] += thmm;
                }
                final_threshold[b] = final_threshold[b].max(floor);
                self.prev_short_thm[role][b][0] = new_thm[SHORT_WINDOWS - 2];
                self.prev_short_thm[role][b][1] = new_thm[SHORT_WINDOWS - 1];
            }
            self.last_short_attacks[role] = attacks[SHORT_WINDOWS - 1];
            self.last_short_amp[role] = amps[SHORT_WINDOWS - 1];
            frames.push(PsyFrame {
                pe: perceptual_entropy(&final_energy, &final_threshold),
                energy: final_energy,
                threshold: final_threshold,
            });
        }
        frames
    }
}

fn combine_short(left: &[Vec<f64>], right: &[Vec<f64>], sign: f64) -> Vec<Vec<f64>> {
    left.iter()
        .zip(right)
        .map(|(l, r)| {
            l.iter()
                .zip(r)
                .map(|(&a, &b)| (a + sign * b) * std::f64::consts::FRAC_1_SQRT_2)
                .collect()
        })
        .collect()
}

/// LAME's `vbrpsy_compute_MS_thresholds`, at partition resolution.
fn ms_thresholds(
    layout: &ModelLayout,
    pl: &PartitionAnalysis,
    pr: &PartitionAnalysis,
    pm: &PartitionAnalysis,
    ps: &PartitionAnalysis,
    ath_adjust_factor: f64,
) -> (Vec<f64>, Vec<f64>) {
    let n = layout.npart;
    let msfix = NS_MSFIX;
    let msfix2 = msfix * 2.0;
    let mut out_m = vec![0.0f64; n];
    let mut out_s = vec![0.0f64; n];
    for b in 0..n {
        let eb_m = pm.eb[b];
        let eb_s = ps.eb[b];
        let thm_l = pl.thr[b];
        let thm_r = pr.thr[b];
        let mut thm_m = pm.thr[b];
        let mut thm_s = ps.thr[b];

        let (mut rmid, mut rside);
        if thm_l <= 1.58 * thm_r && thm_r <= 1.58 * thm_l {
            let mld_m = layout.mld_cb[b] * eb_s;
            let mld_s = layout.mld_cb[b] * eb_m;
            let tmp_m = thm_s.min(mld_m);
            let tmp_s = thm_m.min(mld_s);
            rmid = thm_m.max(tmp_m);
            rside = thm_s.max(tmp_s);
        } else {
            rmid = thm_m;
            rside = thm_s;
        }

        if msfix > 0.0 {
            let ath = layout.ath_cb[b] * ath_adjust_factor;
            let tmp_l = thm_l.max(ath);
            let tmp_r = thm_r.max(ath);
            let thm_lr = tmp_l.min(tmp_r);
            thm_m = rmid.max(ath);
            thm_s = rside.max(ath);
            let thm_ms = thm_m + thm_s;
            if thm_ms > 0.0 && thm_lr * msfix2 < thm_ms {
                let f = thm_lr * msfix2 / thm_ms;
                thm_m *= f;
                thm_s *= f;
            }
            rmid = thm_m.min(rmid);
            rside = thm_s.min(rside);
        }

        if rmid > eb_m {
            rmid = eb_m;
        }
        if rside > eb_s {
            rside = eb_s;
        }
        out_m[b] = rmid;
        out_s[b] = rside;
    }
    (out_m, out_s)
}

/// Non-linear addition of two maskers (Shibata, 2000).
fn mask_add(m1: f64, m2: f64, distance: isize, delta: i32) -> f64 {
    let m1 = m1.max(0.0);
    let m2 = m2.max(0.0);
    if m1 <= 0.0 {
        return m2;
    }
    if m2 <= 0.0 {
        return m1;
    }
    let ratio = if m2 > m1 { m2 / m1 } else { m1 / m2 };
    if distance.unsigned_abs() as i32 <= delta {
        if ratio >= MA_MAX_I1 {
            return m1 + m2;
        }
        let i = ((ratio.log10() * 16.0) as usize).min(TABLE2.len() - 1);
        return (m1 + m2) * TABLE2[i];
    }
    if ratio < MA_MAX_I2 {
        return m1 + m2;
    }
    m1.max(m2)
}

/// Two limits on the masking threshold (LAME's `bound_threshold`).
fn bound_threshold(
    thr: f64,
    max: f64,
    minval: f64,
    avg_mask: f64,
    masking_lower: f64,
    eb: f64,
) -> f64 {
    let mut thr = thr;
    let x = max * minval * avg_mask;
    if thr > x {
        thr = x;
    }
    if masking_lower > 1.0 {
        thr *= masking_lower;
    }
    if thr > eb {
        thr = eb;
    }
    if masking_lower < 1.0 {
        thr *= masking_lower;
    }
    thr
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES_44100: [usize; 50] = [
        0, 3, 5, 8, 10, 12, 15, 17, 20, 23, 25, 28, 31, 34, 37, 40, 44, 47, 51, 55, 60, 64, 69, 75,
        80, 87, 94, 101, 110, 119, 130, 141, 154, 168, 183, 200, 219, 238, 260, 283, 308, 336, 367,
        403, 445, 496, 562, 652, 788, 1024,
    ];

    #[test]
    fn layout_covers_the_spectrum() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let sum: usize = config.long.numlines.iter().sum();
        assert_eq!(sum, 1025);
        assert_eq!(config.long.bo.len(), 49);
        assert_eq!(config.long.ath_band.len(), 49);
        let short_sum: usize = config.short.numlines.iter().sum();
        assert_eq!(short_sum, 129);
        assert_eq!(config.short.bo.len(), 14);
        assert_eq!(config.short.ath_band.len(), 14);
    }

    #[test]
    fn silence_gives_the_absolute_threshold() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let spectrum = vec![0.0f64; 1024];
        let frame = config.analyze(&spectrum);
        assert!(frame.energy.iter().all(|&e| e == 0.0));
        for b in 0..frame.threshold.len() {
            assert!(frame.threshold[b] > 0.0, "band {b}");
            assert!(
                (frame.threshold[b] - config.long.ath_band[b]).abs() < 1e-12,
                "band {b}"
            );
        }
    }

    #[test]
    fn energy_mapping_preserves_total_energy() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let spectrum: Vec<f64> = (0..1024)
            .map(|k| ((k as f64 * 0.037).sin() * 1000.0).powi(2).sqrt())
            .collect();
        let total: f64 = spectrum.iter().map(|x| x * x).sum();
        let frame = config.analyze(&spectrum);
        let mapped: f64 = frame.energy.iter().sum();
        assert!((total - mapped).abs() < total * 1e-9, "{total} vs {mapped}");
    }

    #[test]
    fn a_tone_raises_the_threshold_near_its_band() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let mut spectrum = vec![0.0f64; 1024];
        let bin = 100; // ~4.3 kHz
        spectrum[bin] = 1.0e6;
        let frame = config.analyze(&spectrum);
        let tone_band = config
            .long
            .edges
            .windows(2)
            .position(|w| bin >= w[0] && bin < w[1])
            .expect("band");
        let far_band = 0;
        assert!(
            frame.threshold[tone_band] > frame.threshold[far_band] * 10.0,
            "tone {} vs far {}",
            frame.threshold[tone_band],
            frame.threshold[far_band]
        );
    }

    const EDGES_48000: [usize; 50] = [
        0, 3, 5, 7, 9, 12, 14, 16, 19, 21, 24, 26, 29, 32, 34, 37, 41, 44, 47, 51, 55, 60, 64, 69,
        75, 81, 87, 94, 102, 111, 121, 131, 143, 156, 171, 187, 204, 223, 243, 265, 288, 315, 344,
        378, 419, 469, 533, 624, 765, 1024,
    ];

    #[test]
    fn rates_are_supported() {
        for (fs, edges) in [(44_100u32, &EDGES_44100[..]), (48_000u32, &EDGES_48000[..])] {
            let config = PsyConfig::new(fs, edges);
            assert_eq!(config.bands(), 49);
            assert_eq!(config.long.numlines.iter().sum::<usize>(), 1025);
            assert!(config.long.ath_band.iter().all(|&t| t > 0.0));
            assert_eq!(config.short_bands(), 14);
            assert!(config.short.ath_band.iter().all(|&t| t > 0.0));
        }
    }

    #[test]
    fn stereo_thresholds_are_positive_and_finite() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let mut left = vec![0.0f64; 1024];
        let mut right = vec![0.0f64; 1024];
        left[100] = 1.0e6;
        right[100] = 9.0e5;
        let mut mid = vec![0.0f64; 1024];
        let mut side = vec![0.0f64; 1024];
        for k in 0..1024 {
            mid[k] = (left[k] + right[k]) * std::f64::consts::FRAC_1_SQRT_2;
            side[k] = (left[k] - right[k]) * std::f64::consts::FRAC_1_SQRT_2;
        }
        for ms in [None, Some(0), Some(24), Some(49)] {
            let (p0, p1) = config.analyze_stereo(&left, &right, &mid, &side, ms);
            assert_eq!(p0.energy.len(), config.bands());
            for frame in [&p0, &p1] {
                for b in 0..config.bands() {
                    assert!(frame.threshold[b] > 0.0, "ms={ms:?} band={b}");
                    assert!(frame.threshold[b].is_finite());
                }
            }
        }
    }

    #[test]
    fn long_preecho_limits_threshold_rise() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let quiet = vec![1.0f64; 1024];
        let mut loud = vec![0.0f64; 1024];
        for (k, slot) in loud.iter_mut().enumerate() {
            *slot = ((k as f64 * 0.13).sin() * 1.0e5).abs() + 1.0e4;
        }
        let stateless = config.analyze(&loud);
        let mut state = PsyState::new(&config);
        for _ in 0..2 {
            let _ = state.analyze_frame_mono(&config, &quiet, None, WindowSequence::OnlyLong);
        }
        let first = state.analyze_frame_mono(&config, &loud, None, WindowSequence::OnlyLong);
        let second = state.analyze_frame_mono(&config, &loud, None, WindowSequence::OnlyLong);
        let sum = |f: &PsyFrame| f.threshold.iter().sum::<f64>();
        assert!(
            sum(&first) < sum(&stateless) * 0.9,
            "first loud after silence: {} vs {}",
            sum(&first),
            sum(&stateless)
        );
        assert!(
            sum(&second) < sum(&stateless) * 0.9,
            "second loud after silence: {} vs {}",
            sum(&second),
            sum(&stateless)
        );
    }

    #[test]
    fn quiet_frames_lower_the_ath() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let silence = vec![0.0f64; 1024];
        let mut state = PsyState::new(&config);
        let mut threshold = 0.0;
        for _ in 0..8 {
            let frame = state.analyze_frame_mono(&config, &silence, None, WindowSequence::OnlyLong);
            threshold = frame.threshold[40];
        }
        assert!(state.ath_adjust_factor() < 0.01);
        assert!(threshold < config.long.ath_band[40]);

        let mut loud = vec![0.0f64; 1024];
        for (k, slot) in loud.iter_mut().enumerate() {
            *slot = if k % 2 == 0 { 1.0e5 } else { -1.0e5 };
        }
        for _ in 0..3 {
            let _ = state.analyze_frame_mono(&config, &loud, None, WindowSequence::OnlyLong);
        }
        assert!((state.ath_adjust_factor() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn short_blocks_analyze_eight_windows_and_stereo() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let mut state = PsyState::new(&config);
        let long_quiet = vec![0.0f64; 1024];
        let mut left_short: Vec<Vec<f64>> = (0..8).map(|_| vec![0.0f64; 128]).collect();
        let mut right_short: Vec<Vec<f64>> = (0..8).map(|_| vec![0.0f64; 128]).collect();
        for w in 0..8 {
            for k in 0..128 {
                left_short[w][k] = ((w * 128 + k) as f64 * 0.1).sin() * 1000.0;
                right_short[w][k] = ((w * 128 + k) as f64 * 0.07).cos() * 900.0;
            }
        }
        let mono = state.analyze_frame_mono(
            &config,
            &long_quiet,
            Some(&left_short),
            WindowSequence::EightShort,
        );
        assert_eq!(mono.energy.len(), 14);
        assert!(mono.energy.iter().sum::<f64>() > 0.0);
        assert!(mono.threshold.iter().all(|&t| t > 0.0 && t.is_finite()));

        let mut state = PsyState::new(&config);
        let stereo = state.analyze_frame_stereo(
            &config,
            &long_quiet,
            &long_quiet,
            Some((&left_short, &right_short)),
            WindowSequence::EightShort,
        );
        for frame in [&stereo.lr.0, &stereo.lr.1, &stereo.ms.0, &stereo.ms.1] {
            assert_eq!(frame.threshold.len(), 14);
            assert!(frame.threshold.iter().all(|&t| t > 0.0 && t.is_finite()));
        }
    }

    #[test]
    fn ms_threshold_correction_changes_the_mid_side_view() {
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let mut left = vec![0.0f64; 1024];
        let mut right = vec![0.0f64; 1024];
        for k in 0..1024 {
            let v = ((k as f64 * 0.09).sin() * 500.0) + 20.0;
            left[k] = v;
            right[k] = v * 0.9 + 10.0;
        }
        let mut state = PsyState::new(&config);
        let l_only = config.analyze(&left);
        let _ = state.analyze_frame_stereo(&config, &left, &right, None, WindowSequence::OnlyLong);
        let stereo =
            state.analyze_frame_stereo(&config, &left, &right, None, WindowSequence::OnlyLong);
        assert_eq!(stereo.lr.0.threshold.len(), 49);
        assert_eq!(stereo.ms.0.threshold.len(), 49);
        assert!(l_only.threshold.iter().all(|&t| t > 0.0));
        // Full-band M/S and L/R differ when the stereo image is not identical.
        assert!(stereo
            .lr
            .0
            .threshold
            .iter()
            .zip(&stereo.ms.0.threshold)
            .any(|(a, b)| (a - b).abs() > 1e-9));
    }

    #[test]
    fn loudness_calibration_is_sane() {
        use crate::mdct::{long_window, mdct, WindowSequence};
        let config = PsyConfig::new(44_100, &EDGES_44100);
        let window = long_window(WindowSequence::OnlyLong, 1024);
        let mut state = 0x1234_5678u64;
        let mut buf = vec![0.0f64; 2048];
        for slot in buf.iter_mut() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let v = if (state >> 63) == 0 {
                32767.0
            } else {
                -32768.0
            };
            *slot = v;
        }
        let windowed: Vec<f64> = buf
            .iter()
            .zip(window.iter())
            .map(|(&x, &w)| x * w)
            .collect();
        let spectrum = mdct(&windowed);
        let loudness = psycho_loudness_approx(&spectrum, &config.eql_w, config.vo_scale);
        assert!(loudness > 0.2 && loudness < 5.0, "loudness {loudness}");
    }
}
