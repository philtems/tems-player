//! Automatic window switching (Lot 7).
//!
//! Faithful port of `ntt_mchkat48` from the MPEG-4 reference software
//! (`refsoft990809/src_tf_enc/ntt_tf_pre_process.c`).  The detector analyses
//! the current frame and the lookahead block: the measure starts at 5/8 of
//! the frame and spans one full block, so an attack that lands at the start
//! of the next frame is already visible when the current frame is encoded.
//! The resulting flag drives [`crate::encoder::WindowSelector`], which mirrors
//! the reference `ntt_get_wty` state machine.
//!
//! The reference keeps a short sliding history per channel.  Each analysis
//! frame is cut into eight `block/8` chunks.  For every chunk it computes the
//! long-term power of the last block, a first-order LPC residual
//! (Hamming-windowed autocorrelation, lag window 0.02) and the power of that
//! residual on the last `block/8` samples, then combines the per-chunk powers
//! into `product`, `recip`, `sum`, `ratio` and `ratior`.  An attack is
//! flagged when the residual energy concentrates at the end of the analysis
//! span, which is exactly what a transient does, while a steady tone does
//! not.

/// Order of the analysis LPC, fixed to one in the reference.
const N_LPC: usize = 1;
/// The analysis is cut into this many sub-blocks per frame.
const N_DIV: usize = 8;
/// The reference encoder is fed 16-bit PCM samples (`short`) as doubles, and
/// its magic constants (`+0.1` on the long-term power, `+1e-4` on the residual
/// power) assume that scale.  Scale our `[-1, 1]` planes the same way so the
/// detector thresholds behave as intended.
const REFERENCE_SCALE: f64 = 32768.0;

pub(crate) struct AttackDetector {
    frame_size: usize,
    channels: usize,
    /// The encoder works on mid/side planes for stereo input; the reference
    /// detector runs on L/R.  Reconstruct L/R while reading.
    mid_side: bool,
    /// Sliding history, `N_LPC + frame_size` samples per channel.
    history: Vec<Vec<f64>>,
    /// Previous reflection coefficient per channel (`alf[1]`).
    prev_alf: Vec<f64>,
    window: Vec<f64>,
    lag: f64,
    band: f64,
    modulus: f64,
    product_p: f64,
    product_pp: f64,
    ref_p: f64,
}

impl AttackDetector {
    /// Clears the per-stream state so the encoder can be reused.
    pub(crate) fn reset(&mut self) {
        for history in &mut self.history {
            history.fill(0.0);
        }
        self.prev_alf.fill(0.0);
        self.product_p = 0.0;
        self.product_pp = 0.0;
        self.ref_p = 0.0;
    }

    pub(crate) fn new(
        frame_size: usize,
        sample_rate: u32,
        channels: usize,
        mid_side: bool,
    ) -> Self {
        let frame_size = frame_size.max(N_DIV);
        let window: Vec<f64> = (0..frame_size)
            .map(|i| {
                // ntt_hamwdw: 0.54 - 0.46 cos(2 pi i / n)
                let phase = 2.0 * std::f64::consts::PI * i as f64 / frame_size as f64;
                0.54 - 0.46 * phase.cos()
            })
            .collect();

        // ntt_lagwdw(wlag, 1, 0.02): only the first tap is needed.
        let lag = {
            let h = 0.02f64;
            let a = 0.5 * 0.5f64.ln() / (0.5 * std::f64::consts::PI * h).cos().ln();
            let a = a.trunc();
            // wdw[0] = 1, wdw[1] = a / (a + 1)
            a / (a + 1.0)
        };

        // `band` and `mod` follow the reference; `mod` is 0.85 whenever the
        // long power window is eight short windows, which is always the case
        // for the VQF frame sizes.
        let isampf = (sample_rate + 500) / 1000;
        let band = if isampf < 16 {
            0.5
        } else if isampf < 44 {
            0.75
        } else {
            1.0
        };
        let short = frame_size / N_DIV;
        let modulus = if frame_size == 8 * short { 0.85 } else { 1.0 };

        Self {
            frame_size,
            channels,
            mid_side,
            history: vec![vec![0.0; N_LPC + frame_size]; channels],
            prev_alf: vec![0.0; channels],
            window,
            lag,
            band,
            modulus,
            product_p: 0.0,
            product_pp: 0.0,
            ref_p: 0.0,
        }
    }

    /// Returns `true` when an attack should start a short sequence.
    ///
    /// `start` is the sample offset of the current block in `planes`.  The
    /// detector reads up to 5/8 of a block past it (the lookahead), and
    /// out-of-range samples are treated as silence.
    pub(crate) fn detect(&mut self, planes: &[Vec<f32>], start: usize) -> bool {
        let block = self.frame_size;
        let short = (block / N_DIV).max(1);
        let n_div = block / short;
        let cut_start = block / 2 + block / 8;
        let mut sum = 0.0f64;
        let mut product = 1.0f64;
        let mut recip = 0.0f64;
        let mut sum_i = 0.1f64;
        let mut sum_d = 0.1f64;
        // Last reflection coefficient seen by the reference (`ref[1]`).
        let mut last_ref = 0.0f64;

        for ch in 0..self.channels {
            for iblk in 0..n_div {
                let history = &mut self.history[ch];
                history.copy_within(N_LPC + short.., N_LPC);
                let frame_start = start + cut_start + iblk * short;
                for i in 0..short {
                    history[N_LPC + block - short + i] =
                        read_sample(planes, ch, frame_start + i, self.mid_side);
                }

                // Long-term power: ntt_dotdd on sig[0..block].
                let long_power =
                    ((dot(&history[..block], &history[..block]) + 0.1) / block as f64).sqrt();

                // Hamming-windowed autocorrelation, order 1.
                let mut power = 0.0f64;
                let mut cross = 0.0f64;
                for i in 0..block {
                    let value = history[N_LPC + i] * self.window[i];
                    power += value * value;
                }
                power += 1e-35;
                for i in 0..block - 1 {
                    let current = history[N_LPC + i] * self.window[i];
                    let next = history[N_LPC + i + 1] * self.window[i + 1];
                    cross += current * next;
                }

                // ntt_corref for p = 1: reflection coefficient, predictor and
                // residual.  `lag` is the lag-window multiplier, and the
                // reference residual is not otherwise used.
                let last_ref_coef = self.lag * (cross / power);
                last_ref = last_ref_coef;
                let alf = -last_ref_coef;

                // Residual power over the last short block, normalized by the
                // long-term power.
                let prev_alf = self.prev_alf[ch];
                let mut resid2 = 0.0f64;
                for ismp in block - short..block {
                    let residual = history[ismp] + prev_alf * history[ismp - 1];
                    resid2 += residual * residual;
                }
                resid2 = (resid2 / long_power).sqrt();

                recip += 1.0 / (resid2 + 0.0001);
                sum += resid2 + 0.0001;
                product *= resid2 + 0.0001;
                sum_i += resid2 * (iblk + 1) as f64;
                sum_d += resid2 * (n_div - iblk) as f64;
                self.prev_alf[ch] = alf;
            }
        }

        let total = (n_div * self.channels) as f64;
        let product = product.powf(1.0 / total);
        let recip = 1.0 / (recip / total);
        let sum = sum / total;
        let ratior = product / recip;
        let mut ratio = sum / product;
        if ratior > 1.15
            && product > 2.0 * self.product_p
            && product > 2.0 * self.product_pp
            && self.ref_p * last_ref.abs() < 0.4
        {
            ratio *= ratior * ratior;
        }
        self.product_pp = self.product_p;
        self.product_p = product;
        self.ref_p = last_ref.abs();

        let mut flag = ratio > 1.8 * self.modulus
            || (ratio > 1.4 * self.modulus
                && ratio > 0.5 / self.band / (1.0 - last_ref * last_ref));

        // The reference vetoes attacks for very tonal signals and for
        // attacks that are not concentrated at the end of the span.
        if last_ref > 0.95 {
            flag = false;
        }
        if sum_i / sum_d < 0.25 {
            flag = false;
        }
        flag
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Reads a sample from one channel, reconstructing L/R when the planes hold
/// mid/side.  Out-of-range samples read as silence.
fn read_sample(planes: &[Vec<f32>], channel: usize, index: usize, mid_side: bool) -> f64 {
    let sample = if mid_side {
        let mid = plane_value(planes, 0, index);
        let side = plane_value(planes, 1, index);
        if channel == 0 {
            mid + side
        } else {
            mid - side
        }
    } else {
        plane_value(planes, channel, index)
    };
    sample * REFERENCE_SCALE
}

fn plane_value(planes: &[Vec<f32>], channel: usize, index: usize) -> f64 {
    planes
        .get(channel)
        .and_then(|plane| plane.get(index))
        .map_or(0.0, |value| *value as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 2048;

    fn detector(channels: usize, mid_side: bool) -> AttackDetector {
        AttackDetector::new(FRAME, 44_100, channels, mid_side)
    }

    fn tone(frequency: f64, amplitude: f64, length: usize) -> Vec<f32> {
        (0..length)
            .map(|i| {
                let phase = 2.0 * std::f64::consts::PI * frequency * i as f64 / 44_100.0;
                (amplitude * phase.sin()) as f32
            })
            .collect()
    }

    fn constant(value: f32, length: usize) -> Vec<f32> {
        vec![value; length]
    }

    /// Feeds whole frames through the detector and returns the flags.
    fn run(
        detector: &mut AttackDetector,
        signal: &[f32],
        channels: usize,
        frames: usize,
    ) -> Vec<bool> {
        let planes: Vec<Vec<f32>> = if channels == 1 {
            vec![signal.to_vec()]
        } else {
            let left: Vec<f32> = signal.iter().step_by(2).copied().collect();
            let right: Vec<f32> = signal.iter().skip(1).step_by(2).copied().collect();
            // The encoder hands mid/side planes to the detector.
            let mid: Vec<f32> = left
                .iter()
                .zip(&right)
                .map(|(l, r)| (l + r) * 0.5)
                .collect();
            let side: Vec<f32> = left
                .iter()
                .zip(&right)
                .map(|(l, r)| (l - r) * 0.5)
                .collect();
            vec![mid, side]
        };
        (0..frames)
            .map(|frame| detector.detect(&planes, frame * FRAME))
            .collect()
    }

    #[test]
    fn silence_is_not_an_attack() {
        let mut detector = detector(1, false);
        let flags = run(&mut detector, &constant(0.0, FRAME * 6), 1, 6);
        assert!(flags.iter().all(|flag| !flag));
    }

    #[test]
    fn steady_tone_is_not_an_attack() {
        for frequency in [82.0, 440.0, 1_760.0] {
            let mut detector = detector(1, false);
            let flags = run(&mut detector, &tone(frequency, 0.4, FRAME * 8), 1, 8);
            assert!(
                flags.iter().all(|flag| !flag),
                "steady {frequency} Hz tone flagged: {flags:?}"
            );
        }
    }

    /// Broadband burst with a fast decay, the kind of transient the
    /// reference detector targets (a pure tone does not need short windows).
    fn burst(signal: &mut [f32], start: usize, length: usize, amplitude: f32) {
        let mut state = 0x1234_5678u32;
        for i in 0..length {
            if start + i >= signal.len() {
                break;
            }
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((state >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
            let envelope = (-(i as f32) / (length as f32 * 0.1)).exp();
            signal[start + i] = amplitude * noise * envelope;
        }
    }

    #[test]
    fn burst_at_the_next_frame_is_an_attack() {
        // The analysis span is [5/8, 13/8] of the current frame, so a burst
        // at the start of the next frame must raise the flag now: it becomes
        // a LONG_START followed by a short sequence over the burst.
        let mut signal = constant(0.0, FRAME * 6);
        burst(&mut signal, FRAME, FRAME / 2, 0.6);
        let mut detector = detector(1, false);
        let flags = run(&mut detector, &signal, 1, 6);
        assert!(flags[0], "frame boundary burst not flagged: {flags:?}");
    }

    #[test]
    fn tonal_onset_is_not_an_attack() {
        // The reference vetoes very tonal frames (`ref[1] > 0.95`): a
        // stationary sine onset has no pre-echo problem worth switching for.
        let mut signal = constant(0.0, FRAME * 8);
        let onset = FRAME * 3;
        for i in onset..signal.len() {
            let phase = 2.0 * std::f64::consts::PI * 440.0 * (i - onset) as f64 / 44_100.0;
            signal[i] = (0.5 * phase.sin()) as f32;
        }
        let mut detector = detector(1, false);
        let flags = run(&mut detector, &signal, 1, 8);
        assert!(
            flags.iter().all(|flag| !flag),
            "tonal onset flagged: {flags:?}"
        );
    }

    #[test]
    fn broadband_onset_after_silence_is_an_attack() {
        let mut signal = constant(0.0, FRAME * 8);
        let onset = FRAME * 3;
        burst(&mut signal, onset, FRAME / 2, 0.6);
        let mut detector = detector(1, false);
        let flags = run(&mut detector, &signal, 1, 8);
        assert!(
            flags[onset / FRAME - 1],
            "onset not flagged one frame ahead: {flags:?}"
        );
        assert!(!flags[0], "silence flagged before the onset: {flags:?}");
    }

    #[test]
    fn stereo_attack_in_one_channel_is_detected() {
        // Interleaved L/R: hard-left burst at the next frame boundary.  The
        // detector reconstructs L/R from the encoder's mid/side planes.
        let mut signal = constant(0.0, FRAME * 6 * 2);
        let mut left = constant(0.0, FRAME * 6);
        burst(&mut left, FRAME, FRAME / 2, 0.6);
        for (i, value) in left.iter().enumerate() {
            signal[2 * i] = *value;
        }
        let mut detector = detector(2, true);
        let flags = run(&mut detector, &signal, 2, 6);
        assert!(flags[0], "left-only attack missed: {flags:?}");
    }
}
