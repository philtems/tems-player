//! EBU R128 / ITU-R BS.1770 integrated loudness measurement.
//!
//! This is a small pure-Rust implementation used for per-track normalization.
//! Samples are interleaved `f32` PCM.  The result is the integrated loudness
//! in LUFS and the sample peak of the original signal (before K-weighting).

use std::f64::consts::PI;

/// Integrated loudness target for music playback.  This is close to the
/// traditional ReplayGain reference and leaves sensible headroom.
pub const TARGET_LUFS: f64 = -18.0;
/// Maximum allowed sample peak after gain, in dBFS.
pub const PEAK_CEILING_DBFS: f64 = -1.0;
/// Upper bound for positive gain to avoid amplifying noise excessively.
pub const MAX_GAIN_DB: f64 = 20.0;

const ABSOLUTE_GATE_LUFS: f64 = -70.0;
const RELATIVE_GATE_LU: f64 = 10.0;
const LOUDNESS_OFFSET: f64 = -0.691;

#[derive(Clone, Copy, Debug, Default)]
pub struct Analysis {
    pub integrated_lufs: Option<f64>,
    pub peak: f32,
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Clone, Copy, Default)]
struct KWeighting {
    shelf: Biquad,
    high_pass: Biquad,
}

impl KWeighting {
    fn new(sample_rate: f64) -> Self {
        // Coefficients from the BS.1770 pre-filter and RLB high-pass, using
        // the same analog prototypes as libebur128 so they work at any rate.
        let shelf_f0 = 1681.974_450_955_533;
        let shelf_gain_db = 3.999_843_853_973_347;
        let shelf_q = 0.707_175_236_955_419_6;
        let k = (PI * shelf_f0 / sample_rate).tan();
        let vh = (10.0f64).powf(shelf_gain_db / 20.0);
        let vb = vh.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / shelf_q + k * k;
        let shelf = Biquad {
            b0: (vh + vb * k / shelf_q + k * k) / a0,
            b1: 2.0 * (k * k - vh) / a0,
            b2: (vh - vb * k / shelf_q + k * k) / a0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / shelf_q + k * k) / a0,
            z1: 0.0,
            z2: 0.0,
        };

        let high_pass_f0 = 38.135_470_876_024_44;
        let high_pass_q = 0.500_327_037_323_877_3;
        let k = (PI * high_pass_f0 / sample_rate).tan();
        let a0 = 1.0 + k / high_pass_q + k * k;
        let high_pass = Biquad {
            b0: 1.0,
            b1: -2.0,
            b2: 1.0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / high_pass_q + k * k) / a0,
            z1: 0.0,
            z2: 0.0,
        };

        Self { shelf, high_pass }
    }

    fn process(&mut self, x: f64) -> f64 {
        let x = self.shelf.process(x);
        self.high_pass.process(x)
    }
}

struct Meter {
    channels: usize,
    block_frames: usize,
    step_frames: usize,
    weights: Vec<f64>,
    filters: Vec<KWeighting>,
    ring: Vec<Vec<f64>>,
    window_sums: Vec<f64>,
    ring_pos: usize,
    window_frames: usize,
    frames_since_block: usize,
    total_sums: Vec<f64>,
    total_frames: usize,
    blocks: Vec<f64>,
    peak: f32,
}

impl Meter {
    fn new(sample_rate: u32, channels: usize) -> Self {
        let sample_rate = sample_rate.max(1) as f64;
        let block_frames = (sample_rate * 0.400).round().max(1.0) as usize;
        let step_frames = (sample_rate * 0.100).round().max(1.0) as usize;
        let weights = channel_weights(channels);
        Self {
            channels,
            block_frames,
            step_frames,
            weights,
            filters: vec![KWeighting::new(sample_rate); channels],
            ring: vec![vec![0.0; block_frames]; channels],
            window_sums: vec![0.0; channels],
            ring_pos: 0,
            window_frames: 0,
            frames_since_block: 0,
            total_sums: vec![0.0; channels],
            total_frames: 0,
            blocks: Vec::new(),
            peak: 0.0,
        }
    }

    fn push_frame(&mut self, frame: &[f32]) {
        for channel in 0..self.channels {
            let sample = frame[channel];
            if sample.is_finite() {
                self.peak = self.peak.max(sample.abs());
            }
            let input = if sample.is_finite() {
                sample as f64
            } else {
                0.0
            };
            let weighted = self.filters[channel].process(input);
            let square = weighted * weighted;
            self.total_sums[channel] += square;
            if self.window_frames == self.block_frames {
                self.window_sums[channel] -= self.ring[channel][self.ring_pos];
            }
            self.window_sums[channel] += square;
            self.ring[channel][self.ring_pos] = square;
        }

        self.ring_pos = (self.ring_pos + 1) % self.block_frames;
        if self.window_frames < self.block_frames {
            self.window_frames += 1;
        }
        self.total_frames += 1;
        self.frames_since_block += 1;

        if self.window_frames == self.block_frames && self.frames_since_block >= self.step_frames {
            self.blocks
                .push(self.weighted_mean_square(&self.window_sums));
            self.frames_since_block = 0;
        }
    }

    fn weighted_mean_square(&self, sums: &[f64]) -> f64 {
        sums.iter()
            .zip(&self.weights)
            .map(|(sum, weight)| *weight * (sum / self.block_frames as f64))
            .sum()
    }

    fn finish(self) -> Analysis {
        if self.total_frames == 0 {
            return Analysis {
                integrated_lufs: None,
                peak: self.peak,
            };
        }

        // Tracks shorter than one 400 ms block: use the whole track as a
        // single ungated block.
        let integrated_lufs = if self.blocks.is_empty() {
            let mean = self.weighted_mean_square(&self.total_sums) * self.block_frames as f64
                / self.total_frames as f64;
            loudness_from_mean_square(mean)
        } else {
            self.gated_loudness()
        };

        Analysis {
            integrated_lufs,
            peak: self.peak,
        }
    }

    fn gated_loudness(&self) -> Option<f64> {
        let mut absolute_sum = 0.0;
        let mut absolute_count = 0usize;
        for &mean_square in &self.blocks {
            if let Some(loudness) = loudness_from_mean_square(mean_square) {
                if loudness > ABSOLUTE_GATE_LUFS {
                    absolute_sum += mean_square;
                    absolute_count += 1;
                }
            }
        }
        if absolute_count == 0 {
            return None;
        }

        let absolute_mean = absolute_sum / absolute_count as f64;
        let relative_gate = loudness_from_mean_square(absolute_mean)? - RELATIVE_GATE_LU;
        let gate = ABSOLUTE_GATE_LUFS.max(relative_gate);

        let mut gated_sum = 0.0;
        let mut gated_count = 0usize;
        for &mean_square in &self.blocks {
            if let Some(loudness) = loudness_from_mean_square(mean_square) {
                if loudness > gate {
                    gated_sum += mean_square;
                    gated_count += 1;
                }
            }
        }
        if gated_count == 0 {
            return None;
        }
        loudness_from_mean_square(gated_sum / gated_count as f64)
    }
}

fn loudness_from_mean_square(mean_square: f64) -> Option<f64> {
    if mean_square > 0.0 && mean_square.is_finite() {
        Some(LOUDNESS_OFFSET + 10.0 * mean_square.log10())
    } else {
        None
    }
}

fn channel_weights(channels: usize) -> Vec<f64> {
    match channels {
        1 | 2 => vec![1.0; channels],
        3 => vec![1.0; 3],
        4 => vec![1.0, 1.0, 1.41, 1.41],
        5 => vec![1.0, 1.0, 1.0, 1.41, 1.41],
        // L, R, C, LFE, Ls, Rs
        6 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41],
        _ => vec![1.0; channels],
    }
}

/// Measures integrated loudness and sample peak over interleaved chunks.
pub fn analyze<'a, I>(chunks: I, sample_rate: u32, channels: u16) -> Analysis
where
    I: IntoIterator<Item = &'a [f32]>,
{
    let channels = channels.max(1) as usize;
    let mut meter = Meter::new(sample_rate, channels);
    let mut frame = vec![0.0f32; channels];
    let mut filled = 0usize;

    for chunk in chunks {
        let mut offset = 0usize;
        while offset < chunk.len() {
            let take = (channels - filled).min(chunk.len() - offset);
            frame[filled..filled + take].copy_from_slice(&chunk[offset..offset + take]);
            filled += take;
            offset += take;
            if filled == channels {
                meter.push_frame(&frame);
                filled = 0;
            }
        }
    }

    meter.finish()
}

/// Converts an analysis into a linear playback gain.
///
/// With `boost_only`, the gain is never below unity: quiet tracks are raised
/// but loud tracks are left untouched.
pub fn normalization_gain(analysis: Analysis, boost_only: bool) -> f32 {
    let Some(loudness) = analysis.integrated_lufs else {
        return 1.0;
    };
    if !loudness.is_finite() {
        return 1.0;
    }

    let mut gain_db = TARGET_LUFS - loudness;
    if analysis.peak.is_finite() && analysis.peak > 0.0 {
        let peak_db = 20.0 * (analysis.peak as f64).log10();
        gain_db = gain_db.min(PEAK_CEILING_DBFS - peak_db);
    }
    gain_db = if boost_only {
        gain_db.clamp(0.0, MAX_GAIN_DB)
    } else {
        gain_db.clamp(-60.0, MAX_GAIN_DB)
    };
    (10.0f64).powf(gain_db / 20.0) as f32
}

/// Maximum gain applied by peak ("Max") normalization, in dB.  This keeps
/// near-silent tracks or noise floors from being amplified to extreme levels.
pub const MAX_PEAK_GAIN_DB: f64 = 60.0;
/// Minimum gain applied by peak ("Max") normalization, in dB.
pub const MIN_PEAK_GAIN_DB: f64 = -60.0;

/// Converts an analysis into a linear playback gain that brings the sample
/// peak as close as possible to [`PEAK_CEILING_DBFS`], just below clipping.
///
/// Unlike loudness normalization this ignores integrated loudness: quiet
/// tracks are amplified up to the peak ceiling and tracks whose peak already
/// exceeds it are attenuated so they do not saturate.
pub fn peak_normalization_gain(analysis: Analysis) -> f32 {
    let peak = analysis.peak;
    if !peak.is_finite() || peak <= 0.0 {
        return 1.0;
    }
    let peak_db = 20.0 * (peak as f64).log10();
    let gain_db = (PEAK_CEILING_DBFS - peak_db).clamp(MIN_PEAK_GAIN_DB, MAX_PEAK_GAIN_DB);
    (10.0f64).powf(gain_db / 20.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sample_rate: u32, channels: u16, seconds: f32, amplitude: f32) -> Vec<f32> {
        let frames = (sample_rate as f32 * seconds) as usize;
        let mut samples = Vec::with_capacity(frames * channels as usize);
        for frame in 0..frames {
            let value = (2.0 * std::f32::consts::PI * 1000.0 * frame as f32 / sample_rate as f32)
                .sin()
                * amplitude;
            for _ in 0..channels {
                samples.push(value);
            }
        }
        samples
    }

    #[test]
    fn k_weighting_matches_the_bs1770_48khz_coefficients() {
        let filter = KWeighting::new(48000.0);
        assert!((filter.shelf.b0 - 1.53512485958697).abs() < 1e-12);
        assert!((filter.shelf.b1 + 2.69169618940638).abs() < 1e-12);
        assert!((filter.shelf.b2 - 1.19839281085285).abs() < 1e-12);
        assert!((filter.shelf.a1 + 1.69065929318241).abs() < 1e-12);
        assert!((filter.shelf.a2 - 0.73248077421585).abs() < 1e-12);
        assert_eq!(filter.high_pass.b0, 1.0);
        assert_eq!(filter.high_pass.b1, -2.0);
        assert_eq!(filter.high_pass.b2, 1.0);
        assert!((filter.high_pass.a1 + 1.99004745483398).abs() < 1e-12);
        assert!((filter.high_pass.a2 - 0.99007225036621).abs() < 1e-12);
    }

    #[test]
    fn matches_ebu_tech_3341_test_1() {
        let amplitude = 10.0f32.powf(-23.0 / 20.0);
        let samples = sine(48000, 2, 20.0, amplitude);
        let analysis = analyze([samples.as_slice()], 48000, 2);
        let loudness = analysis.integrated_lufs.unwrap();
        assert!((loudness + 23.0).abs() < 0.1, "measured {loudness} LUFS");
    }

    #[test]
    fn silence_has_no_integrated_loudness() {
        let samples = vec![0.0f32; 48000 * 2];
        let analysis = analyze([samples.as_slice()], 48000, 2);
        assert!(analysis.integrated_lufs.is_none());
        assert_eq!(normalization_gain(analysis, false), 1.0);
        assert_eq!(normalization_gain(analysis, true), 1.0);
    }

    #[test]
    fn louder_sine_gets_less_positive_gain_than_a_quiet_one() {
        let quiet = sine(48000, 2, 2.0, 0.02);
        let loud = sine(48000, 2, 2.0, 0.2);
        let quiet_analysis = analyze([quiet.as_slice()], 48000, 2);
        let loud_analysis = analyze([loud.as_slice()], 48000, 2);
        assert!(quiet_analysis.integrated_lufs.unwrap() < loud_analysis.integrated_lufs.unwrap());
        assert!(
            normalization_gain(quiet_analysis, false) > normalization_gain(loud_analysis, false)
        );
        assert!(normalization_gain(quiet_analysis, true) > 1.0);
        assert_eq!(normalization_gain(loud_analysis, true), 1.0);
    }

    #[test]
    fn gating_ignores_long_silence() {
        let mut samples = vec![0.0f32; 48000 * 2];
        samples.extend(sine(48000, 2, 2.0, 0.1));
        let analysis = analyze([samples.as_slice()], 48000, 2);
        let only_signal = sine(48000, 2, 2.0, 0.1);
        let signal_analysis = analyze([only_signal.as_slice()], 48000, 2);
        let with_silence = analysis.integrated_lufs.unwrap();
        let without_silence = signal_analysis.integrated_lufs.unwrap();
        assert!((with_silence - without_silence).abs() < 1.0);
    }

    #[test]
    fn peak_ceiling_limits_gain() {
        let analysis = Analysis {
            integrated_lufs: Some(-40.0),
            peak: 0.9,
        };
        let gain = normalization_gain(analysis, false);
        assert!(gain < 1.0);
        assert!(gain > 0.9);
        assert_eq!(normalization_gain(analysis, true), 1.0);
    }

    #[test]
    fn target_loudness_gives_unity_gain_when_peak_allows_it() {
        let analysis = Analysis {
            integrated_lufs: Some(TARGET_LUFS),
            peak: 0.1,
        };
        assert!((normalization_gain(analysis, false) - 1.0).abs() < 0.001);
        assert!((normalization_gain(analysis, true) - 1.0).abs() < 0.001);
    }

    #[test]
    fn max_mode_puts_the_peak_at_the_ceiling() {
        let ceiling = 10.0f64.powf(PEAK_CEILING_DBFS / 20.0) as f32;
        let quiet = Analysis {
            integrated_lufs: None,
            peak: 0.1,
        };
        let quiet_gain = peak_normalization_gain(quiet);
        assert!((quiet_gain * quiet.peak - ceiling).abs() < 1e-5);
        assert!(quiet_gain > 1.0);

        let loud = Analysis {
            integrated_lufs: None,
            peak: 1.0,
        };
        let loud_gain = peak_normalization_gain(loud);
        assert!((loud_gain * loud.peak - ceiling).abs() < 1e-5);
        assert!(loud_gain < 1.0);
    }

    #[test]
    fn max_mode_handles_silence_and_extreme_peaks() {
        assert_eq!(
            peak_normalization_gain(Analysis {
                integrated_lufs: None,
                peak: 0.0,
            }),
            1.0
        );
        assert_eq!(
            peak_normalization_gain(Analysis {
                integrated_lufs: None,
                peak: f32::NAN,
            }),
            1.0
        );
        let tiny = peak_normalization_gain(Analysis {
            integrated_lufs: None,
            peak: 1e-9,
        });
        assert!((tiny - 10.0f32.powf(MAX_PEAK_GAIN_DB as f32 / 20.0)).abs() < 1.0);
        let huge = peak_normalization_gain(Analysis {
            integrated_lufs: None,
            peak: 1e6,
        });
        assert!((huge - 10.0f32.powf(MIN_PEAK_GAIN_DB as f32 / 20.0)).abs() < 1e-5);
    }

    #[test]
    fn max_mode_boosts_quiet_sine_to_the_ceiling() {
        let samples = sine(48000, 2, 1.0, 0.05);
        let analysis = analyze([samples.as_slice()], 48000, 2);
        let gain = peak_normalization_gain(analysis);
        let ceiling = 10.0f64.powf(PEAK_CEILING_DBFS / 20.0) as f32;
        assert!((analysis.peak * gain - ceiling).abs() < 1e-4);
    }
}
