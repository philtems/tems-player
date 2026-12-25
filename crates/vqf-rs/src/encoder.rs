use std::io::Write;

use rayon::prelude::*;

use crate::attack::AttackDetector;
use crate::bitwriter::BitWriter;
use crate::decoder::{
    dequant, ppc_shape_indices, rearrange_lsp, sort_nearly_sorted_floats, BitstreamParams,
    FrameType, TwinVqConfig, TwinVqDecoder, GAIN_BITS, LSP_COEFS_MAX,
};
use crate::error::{Error, Result};
use crate::mdct::Dct4;
use crate::vqf::{VqfInfo, VqfMetadata};
use crate::window_analysis::TransitionAnalyzer;

const LONG: usize = FrameType::Long as usize;
const SHORT: usize = FrameType::Short as usize;
const MEDIUM: usize = FrameType::Medium as usize;

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowSequence {
    OnlyLong,
    LongStart,
    EightShort,
    LongStop,
}

impl WindowSequence {
    fn wtype(self) -> u8 {
        match self {
            WindowSequence::OnlyLong => 0,
            WindowSequence::LongStart => 1,
            WindowSequence::EightShort => 2,
            WindowSequence::LongStop => 3,
        }
    }
}

/// Window-type state machine, a port of `ntt_get_wty`.
///
/// The reference has no hangover of its own: the lookahead in
/// [`AttackDetector`] already places the attack inside the short sequence.
/// `hangover_limit` is kept as an experiment knob (default 0) so that a run
/// of short frames can be extended past the reference behaviour.
struct WindowSelector {
    previous: WindowSequence,
    previous_flag: bool,
    hangover: u8,
    hangover_limit: u8,
}

impl WindowSelector {
    fn new() -> Self {
        Self {
            previous: WindowSequence::OnlyLong,
            previous_flag: false,
            hangover: 0,
            hangover_limit: 0,
        }
    }

    fn next(&mut self, flag: bool) -> WindowSequence {
        let flag = if flag {
            self.hangover = self.hangover_limit;
            true
        } else if self.hangover > 0 {
            self.hangover -= 1;
            true
        } else {
            false
        };

        let sequence = match self.previous {
            WindowSequence::OnlyLong => {
                if flag {
                    WindowSequence::LongStart
                } else {
                    WindowSequence::OnlyLong
                }
            }
            WindowSequence::LongStart => WindowSequence::EightShort,
            WindowSequence::LongStop => {
                if flag {
                    WindowSequence::LongStart
                } else {
                    WindowSequence::OnlyLong
                }
            }
            WindowSequence::EightShort => {
                if flag || self.previous_flag {
                    WindowSequence::EightShort
                } else {
                    WindowSequence::LongStop
                }
            }
        };

        self.previous_flag = flag;
        self.previous = sequence;
        sequence
    }
}
const PPC: usize = FrameType::Ppc as usize;

/// Codebooks and the division plan for one TwinVQ frame type.
///
/// The plan only depends on the mode's bit allocation, and the codebooks are
/// fixed by the mode.  Both are built once when the encoder is created instead
/// of once per frame.  The codebooks are stored as `f32` so the hot search
/// loop does not convert `i16` values for every candidate.
struct FrameCodebooks {
    cb0: Vec<f32>,
    cb1: Vec<f32>,
    code_len: usize,
    plan: Vec<DivisionPlan>,
}

/// Precomputed PPC shape sampling positions, one row per period code.
///
/// `ppc_extract_shape` was called for every period code on every frame.  The
/// positions only depend on the mode, so the encoder now builds them once and
/// reuses the table for extraction and placement.
struct PpcPlan {
    indices: Vec<i32>,
}

/// Configuration for a VQF encoder.
///
/// The bitrate is expressed per channel, matching the `COMM` chunk and the
/// way TwinVQ modes are selected.  Use [`VqfEncoderConfig::total_bit_rate`]
/// when you need the value stored in `TwinVqConfig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VqfEncoderConfig {
    /// Output sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels (1 or 2).
    pub channels: u8,
    /// Bitrate per channel in kbit/s.
    ///
    /// All nine standard VQF bitrates are accepted.  At 44.1 kHz, 64 and
    /// 80 kbit/s/channel are also available as crate-specific, non-standard
    /// extensions that reuse the 44.1 kHz/48 kbit/s tables.
    pub bit_rate_per_channel: u32,
}

impl VqfEncoderConfig {
    pub const fn new(sample_rate: u32, channels: u8, bit_rate_per_channel: u32) -> Self {
        Self {
            sample_rate,
            channels,
            bit_rate_per_channel,
        }
    }

    /// Total bitrate in bits per second, as used by `TwinVqConfig`.
    pub fn total_bit_rate(&self) -> u32 {
        self.bit_rate_per_channel
            .saturating_mul(self.channels as u32)
            .saturating_mul(1000)
    }

    /// The value stored in the `COMM` sample-rate field.
    pub fn rate_flag(&self) -> u32 {
        match self.sample_rate {
            44_100 => 44,
            22_050 => 22,
            11_025 => 11,
            _ => self.sample_rate / 1000,
        }
    }
}

/// Phase of an encoding run, as reported by [`EncodeProgress`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodePhase {
    /// Input validation, channel conversion and padding.
    Preparing,
    /// Frame analysis, quantisation and bitstream writing.
    Encoding,
    /// Header construction and final assembly.
    Finalizing,
}

/// Snapshot of an encoder's progress, passed to the callback of
/// [`VqfEncoder::encode_interleaved_with_progress`] and its siblings.
///
/// The callback runs after every encoded frame.  `frames_done` and
/// `frames_total` include the two priming frames, while
/// `audio_frames_done` and `audio_frames_total` only count frames that carry
/// input audio.  Use [`Self::fraction`] for a monotonic progress bar and
/// [`Self::samples_done`] for a sample-accurate count.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct EncodeProgress {
    /// Current phase of the encoding run.
    pub phase: EncodePhase,
    /// Frames completed so far, including the two priming frames.
    pub frames_done: usize,
    /// Total number of frames that will be written, including priming.
    pub frames_total: usize,
    /// Input frames completed so far, excluding priming frames.
    pub audio_frames_done: usize,
    /// Total number of input frames, excluding priming frames.
    pub audio_frames_total: usize,
    /// Samples per channel in one frame.
    pub frame_size: usize,
    /// Input samples per channel, before zero-padding to a whole frame.
    pub input_samples: u64,
}

impl EncodeProgress {
    fn new(
        phase: EncodePhase,
        frames_done: usize,
        frames_total: usize,
        audio_frames_total: usize,
        frame_size: usize,
        input_samples: u64,
    ) -> Self {
        Self {
            phase,
            frames_done,
            frames_total,
            audio_frames_done: frames_done.saturating_sub(2).min(audio_frames_total),
            audio_frames_total,
            frame_size,
            input_samples,
        }
    }

    /// Overall progress in `[0, 1]`, including the priming frames.
    ///
    /// This value is monotonic.  It is `1.0` once encoding has finished, and
    /// also for an empty input.
    pub fn fraction(&self) -> f64 {
        if self.frames_total == 0 {
            1.0
        } else {
            (self.frames_done as f64 / self.frames_total as f64).clamp(0.0, 1.0)
        }
    }

    /// Progress over the input audio only, in `[0, 1]`, ignoring priming.
    ///
    /// This is `1.0` when the input is empty and when only priming frames
    /// remain.
    pub fn audio_fraction(&self) -> f64 {
        if self.audio_frames_total == 0 {
            1.0
        } else {
            (self.audio_frames_done as f64 / self.audio_frames_total as f64).clamp(0.0, 1.0)
        }
    }

    /// Input samples per channel encoded so far, clamped to
    /// [`Self::input_samples`].
    ///
    /// The final frame may encode slightly more samples than the input because
    /// the input is zero-padded to a whole frame; this method never reports
    /// more than the real input length.
    pub fn samples_done(&self) -> u64 {
        (self.audio_frames_done as u64)
            .saturating_mul(self.frame_size as u64)
            .min(self.input_samples)
    }
}

/// VQF encoder.
///
/// The encoder emits long TwinVQ frames (window type 0).  Long frames are
/// valid in every supported mode and keep the analysis/synthesis path
/// identical for all bitrates.  Input is analysed with a lapped MDCT-like
/// transform, a per-frame LPC envelope, a bark-band envelope and a rudimentary
/// periodic-component (PPC) stage, then quantised with the codebooks used by
/// the decoder.
///
/// Like the decoder, VQF needs two priming frames.  They are written
/// automatically, so a decoded file contains `frame_size`-aligned audio with
/// the input length rounded up to a whole frame.
pub struct VqfEncoder {
    config: VqfEncoderConfig,
    decoder: TwinVqDecoder,
    info: VqfInfo,
    frame_size: usize,
    frame_bits: u64,
    channels: usize,

    dct: Dct4,
    dct_scale: f32,
    short_dct: Dct4,
    short_dct_scale: f32,
    medium_dct: Dct4,
    medium_dct_scale: f32,
    transition: TransitionAnalyzer,

    codebooks: [FrameCodebooks; 4],
    ppc_plan: PpcPlan,
    ppc_gains: Vec<f32>,

    lsp_hist: [[f32; LSP_COEFS_MAX]; 2],
    short_bark_hist: [[f32; 40]; 2],
    global_residual: Vec<f32>,
    global_weight: Vec<f32>,

    gain_bits: [f32; 256],
    short_gain_bits: [f32; 256],
    bark_st: Vec<Vec<f32>>,
    bark_n_coef: usize,
    bark_fw: usize,
    bark_n_codes: usize,
    residual_reference: f32,
    short_residual_reference: f32,
    medium_residual_reference: f32,
    force_short: bool,
    force_medium: bool,
    auto_medium: bool,
    legacy_long_lpc: bool,
    forced_wtypes: Vec<u8>,
    window_selector: WindowSelector,
    attack: AttackDetector,
    auto_window: bool,
    window_hangover: u8,
    window_types: Vec<u8>,

    vq_preselect: usize,
    long_lpc_gamma: f64,
    long_bark_floor: f32,
    side_weight: f32,
    hf_weight: f32,
    hf_start_hz: f32,
    input_gain: f32,

    metadata: VqfMetadata,
}

impl VqfEncoder {
    /// Creates an encoder for one fixed mode.
    pub fn new(config: VqfEncoderConfig) -> Result<Self> {
        let channels = config.channels as usize;
        if channels == 0 || channels > 2 {
            return Err(Error::UnsupportedMode(format!(
                "unsupported number of channels: {channels}"
            )));
        }
        if config.bit_rate_per_channel == 0 {
            return Err(Error::InvalidData("bitrate is zero".into()));
        }
        let total_bit_rate = config.bit_rate_per_channel.checked_mul(channels as u32);
        let total_bit_rate = total_bit_rate
            .and_then(|value| value.checked_mul(1000))
            .ok_or_else(|| Error::InvalidData("bitrate is out of range".into()))?;

        let decoder = TwinVqDecoder::new(TwinVqConfig::new(
            config.sample_rate,
            config.channels,
            total_bit_rate,
        ))?;
        let mode = decoder.mode_tab();
        let frame_size = mode.size;
        let frame_bits = total_bit_rate as u64 * frame_size as u64 / config.sample_rate as u64;
        if frame_bits == 0 {
            return Err(Error::InvalidData("frame size in bits is zero".into()));
        }

        let fmode = mode.fmode[LONG];
        if fmode.bark_n_coef == 0 || fmode.bark_env_size % fmode.bark_n_coef != 0 {
            return Err(Error::InvalidData("invalid bark envelope layout".into()));
        }
        let bark_fw = fmode.bark_env_size / fmode.bark_n_coef;
        let bark_n_codes = 1usize << fmode.bark_n_bit;
        let mut bark_st = Vec::with_capacity(bark_n_codes);
        for code in 0..bark_n_codes {
            let mut values = Vec::with_capacity(bark_fw);
            for i in 0..bark_fw {
                let index = code * bark_fw + i;
                let raw = fmode.bark_cb.get(index).copied().unwrap_or(0) as f32;
                let mut value = raw * (1.0 / 4096.0) + 1.0;
                if value < -1.0 {
                    value = 1.0;
                }
                values.push(value);
            }
            bark_st.push(values);
        }

        let mut gain_bits = [0.0f32; 256];
        let mut short_gain_bits = [0.0f32; 256];
        for (i, (value, short_value)) in gain_bits
            .iter_mut()
            .zip(short_gain_bits.iter_mut())
            .enumerate()
        {
            *value = TwinVqDecoder::long_gain_from_bits(i as u8);
            *short_value = TwinVqDecoder::short_gain_from_bits(i as u8);
        }

        let rms0 = codebook_rms(fmode.cb0, fmode.cb_len_read, 64);
        let rms1 = codebook_rms(fmode.cb1, fmode.cb_len_read, 64);
        let residual_reference = (rms0 * rms0 + rms1 * rms1).sqrt().max(1.0);

        let sfmode = mode.fmode[SHORT];
        let srms0 = codebook_rms(sfmode.cb0, sfmode.cb_len_read, 64);
        let srms1 = codebook_rms(sfmode.cb1, sfmode.cb_len_read, 64);
        let short_residual_reference = (srms0 * srms0 + srms1 * srms1).sqrt().max(1.0);

        let norm = if channels == 1 { 2.0f32 } else { 1.0f32 };
        let scale = -(norm / frame_size as f32).sqrt() / (1 << 15) as f32;
        let dct_scale = 2.0 / (frame_size as f32 * scale);

        // Short blocks use a 128-point transform on this mode, with the
        // decoder's 64-sample short window.  The forward transform is a
        // lifting analysis, not a plain MDCT; see `analyze_short_frame`.
        let short_block = frame_size / mode.fmode[SHORT].sub.max(1);
        let short_scale = -(norm / short_block as f32).sqrt() / (1 << 15) as f32;
        let short_dct_scale = 2.0 / (short_block as f32 * short_scale);
        let short_dct = Dct4::new(short_block);

        let mfmode = mode.fmode[MEDIUM];
        let medium_block = frame_size / mfmode.sub.max(1);
        let medium_scale = -(norm / medium_block as f32).sqrt() / (1 << 15) as f32;
        let medium_dct_scale = 2.0 / (medium_block as f32 * medium_scale);
        let medium_dct = Dct4::new(medium_block);
        let mrms0 = codebook_rms(mfmode.cb0, mfmode.cb_len_read, 64);
        let mrms1 = codebook_rms(mfmode.cb1, mfmode.cb_len_read, 64);
        let medium_residual_reference = (mrms0 * mrms0 + mrms1 * mrms1).sqrt().max(1.0);

        let transition =
            TransitionAnalyzer::new(frame_size, mode.fmode[SHORT].sub.max(1), medium_block);

        // The codebooks and the per-frame-type division plans are invariant
        // for a given mode.  Build them once here instead of rebuilding the
        // plan and converting the codebooks on every frame.
        let params = decoder.bitstream_params();
        let codebooks: [FrameCodebooks; 4] = std::array::from_fn(|ft| {
            let (cb0, cb1, code_len) = if ft == PPC {
                let ppc_len = mode.ppc_shape_len;
                let ppc_divisions = params.n_div[PPC].max(1);
                let cb_len_p = (ppc_divisions + ppc_len * channels - 1).max(1) / ppc_divisions;
                let cb1_offset = cb_len_p * 64;
                (
                    codebook_f32(mode.ppc_shape_cb.get(..cb1_offset).unwrap_or(&[])),
                    codebook_f32(mode.ppc_shape_cb.get(cb1_offset..).unwrap_or(&[])),
                    cb_len_p,
                )
            } else {
                let fmode_ft = &mode.fmode[ft];
                (
                    codebook_f32(fmode_ft.cb0),
                    codebook_f32(fmode_ft.cb1),
                    fmode_ft.cb_len_read,
                )
            };
            FrameCodebooks {
                cb0,
                cb1,
                code_len,
                plan: build_division_plan(params, ft),
            }
        });

        let ppc_period_codes = ((1usize << mode.ppc_period_bit) - 1).max(1) + 1;
        let ppc_shape_len = mode.ppc_shape_len;
        let mut ppc_indices = vec![-1i32; ppc_period_codes * ppc_shape_len];
        for code in 0..ppc_period_codes {
            let start = code * ppc_shape_len;
            ppc_shape_indices(
                mode,
                config.sample_rate,
                total_bit_rate,
                channels,
                code as i32,
                &mut ppc_indices[start..start + ppc_shape_len],
            );
        }
        let ppc_plan = PpcPlan {
            indices: ppc_indices,
        };
        let ppc_gains = (0..(1usize << mode.pgain_bit))
            .map(|code| crate::decoder::ppc_gain_from_bits(mode, code as i32))
            .collect();

        let info = VqfInfo {
            channels: config.channels,
            sample_rate: config.sample_rate,
            bit_rate: total_bit_rate,
            bit_rate_per_channel: config.bit_rate_per_channel,
            rate_flag: config.rate_flag(),
            frame_bits,
            frame_size,
            extradata: comm_bytes(
                config.channels,
                config.bit_rate_per_channel,
                config.rate_flag(),
            ),
        };

        // The 44.1 kHz / 64 and 80 kbit/s/channel modes spend most of their
        // budget on the main VQ.  They benefit from a slightly higher bark
        // floor, a flatter LPC envelope and an exhaustive long-frame VQ
        // search; the standard modes keep the reference-derived defaults.
        let extended = config.sample_rate == 44_100
            && (config.bit_rate_per_channel == 64 || config.bit_rate_per_channel == 80);
        // At 44.1 kHz / 40-48 kbit/s/channel, the side channel and the HF
        // bands are the weakest part of the reconstruction.  A mild weight on
        // both improves them at the cost of a few hundredths of a dB of
        // global segSNR.  Other modes keep the reference weighting.
        let standard_44 = config.sample_rate == 44_100
            && (config.bit_rate_per_channel == 40 || config.bit_rate_per_channel == 48);

        Ok(Self {
            config,
            decoder,
            info,
            frame_size,
            frame_bits,
            channels,
            dct: Dct4::new(frame_size),
            dct_scale,
            short_dct,
            short_dct_scale,
            medium_dct,
            medium_dct_scale,
            transition,
            codebooks,
            ppc_plan,
            ppc_gains,
            lsp_hist: [[0.0; LSP_COEFS_MAX]; 2],
            short_bark_hist: initial_short_bark_hist(),
            global_residual: vec![0.0; frame_size * channels],
            global_weight: vec![1.0; frame_size * channels],
            gain_bits,
            short_gain_bits,
            bark_st,
            bark_n_coef: fmode.bark_n_coef,
            bark_fw,
            bark_n_codes,
            residual_reference,
            short_residual_reference,
            medium_residual_reference,
            force_short: false,
            force_medium: false,
            auto_medium: false,
            legacy_long_lpc: false,
            forced_wtypes: Vec::new(),
            window_selector: WindowSelector::new(),
            attack: AttackDetector::new(frame_size, config.sample_rate, channels, channels == 2),
            auto_window: false,
            window_hangover: 0,
            window_types: Vec::new(),
            vq_preselect: if extended { 64 } else { 48 },
            long_lpc_gamma: if extended { 0.90 } else { 0.95 },
            long_bark_floor: if extended { 0.40 } else { 0.30 },
            side_weight: if standard_44 { 1.5 } else { 1.0 },
            hf_weight: if standard_44 { 1.5 } else { 1.0 },
            hf_start_hz: 2000.0,
            input_gain: 1.0,
            metadata: VqfMetadata::default(),
        })
    }

    /// Encoder configuration.
    pub fn config(&self) -> VqfEncoderConfig {
        self.config
    }

    /// Information that will be written to the VQF header.
    pub fn info(&self) -> &VqfInfo {
        &self.info
    }

    /// Metadata that will be written to the header.
    pub fn metadata(&self) -> &VqfMetadata {
        &self.metadata
    }

    /// Mutable access to the metadata written to the header.
    pub fn metadata_mut(&mut self) -> &mut VqfMetadata {
        &mut self.metadata
    }

    /// Samples per channel in one frame.
    pub fn frame_size(&self) -> usize {
        self.frame_size
    }

    /// Number of channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Forces short frames for every packet.
    ///
    /// The short analysis is a lifting transform that inverts the decoder's
    /// short synthesis, so forced short frames now round-trip at high SNR.
    /// This is still an experimental switch: the automatic window decision
    /// (mchkat48) is a separate, unfinished piece.
    pub fn set_force_short_frames(&mut self, force: bool) {
        self.force_short = force;
        if force {
            self.force_medium = false;
        }
    }

    /// Forces Medium frames (`wtype` 8) for every packet.
    ///
    /// Medium frames use two or four sub-blocks instead of a full long frame
    /// or eight short blocks.  This is the natural compromise for low bit
    /// rates such as 8 kHz/8 kb/s, where short-frame side information is a
    /// large fraction of the frame budget.
    pub fn set_force_medium_frames(&mut self, force: bool) {
        self.force_medium = force;
        if force {
            self.force_short = false;
        }
    }

    /// Enables automatic Medium selection for low-rate modes.
    ///
    /// The current decoder's Medium transition windows (4/5/6/7) are still
    /// experimental and degrade quality, so the automatic choice is
    /// mode-level: at sample rates up to 16 kHz with at most 16 kb/s/channel
    /// (8/11/16 kHz modes), the whole stream is encoded as Medium.  This
    /// avoids a transition and gives the large Medium gain measured at 8 kHz.
    /// Forced window types and `set_force_short_frames` take precedence.
    pub fn set_auto_medium(&mut self, enable: bool) {
        self.auto_medium = enable;
    }

    /// Selects the legacy time-domain LPC for long frames.
    ///
    /// validation only: this restores the pre-reference behaviour so that
    /// real-music A/B tests can compare the old and new long LPC on the same
    /// binary.  The default is the spectral LPC.
    #[doc(hidden)]
    pub fn set_legacy_long_lpc(&mut self, enable: bool) {
        self.legacy_long_lpc = enable;
    }

    /// Applies a static gain to the input before encoding.
    ///
    /// The default is `1.0`.  Values below `1.0` add headroom and reduce the
    /// risk of decoded peaks above full scale; the decoder does not restore
    /// the level, so the caller should compensate during playback if needed.
    pub fn set_input_gain(&mut self, gain: f32) {
        if gain.is_finite() && gain > 0.0 {
            self.input_gain = gain;
        }
    }

    /// Convenience wrapper around [`Self::set_input_gain`].
    pub fn set_headroom_db(&mut self, db: f32) {
        if db.is_finite() {
            self.set_input_gain(10.0f32.powf(-db / 20.0));
        }
    }

    /// Experimental perceptual weighting for long frames.
    ///
    /// `side_weight` multiplies the VQ weight of the side channel and
    /// `hf_weight` multiplies the weight of coefficients above `hf_start_hz`.
    /// The defaults are mode-dependent: 1.5/1.5 above 2 kHz for the standard
    /// 44.1 kHz / 40-48 kbit/s/channel modes, and 1.0 elsewhere.  Not part of
    /// the stable API.
    #[doc(hidden)]
    pub fn set_perceptual_weights(&mut self, side_weight: f32, hf_weight: f32, hf_start_hz: f32) {
        if side_weight.is_finite() && side_weight > 0.0 {
            self.side_weight = side_weight;
        }
        if hf_weight.is_finite() && hf_weight > 0.0 {
            self.hf_weight = hf_weight;
        }
        if hf_start_hz.is_finite() && hf_start_hz >= 0.0 {
            self.hf_start_hz = hf_start_hz;
        }
    }

    /// Forces a window type for each packet (0 long, 1 long-start, 2 short,
    /// 3 long-stop).  Experimental helper for transition calibration.
    ///
    /// The implemented types are long (0), long-start (1), short (2),
    /// long-stop (3), long-medium (4), medium-short (7) and only-medium (8).
    pub fn set_forced_wtypes(&mut self, wtypes: Vec<u8>) {
        self.forced_wtypes = wtypes;
    }

    /// Enables transient-driven window switching (long/start/short/stop).
    ///
    /// The detector is a port of the reference `ntt_mchkat48`: it analyses the
    /// current block plus a 5/8-block lookahead and feeds `ntt_get_wty`'s
    /// state machine, so an attack at the start of the next block produces a
    /// LONG_START here and short frames from the next block on.  Default
    /// false.
    pub fn set_auto_window_switching(&mut self, enable: bool) {
        self.auto_window = enable;
    }

    /// Window types chosen for the last encoded stream.
    ///
    /// One entry per packet, including the two priming frames: `0` long,
    /// `1` long-start, `2` short, `3` long-stop, `4`..`7` Medium transitions
    /// and `8` only-Medium.  Useful to check what automatic switching did.
    pub fn window_types(&self) -> &[u8] {
        &self.window_types
    }

    /// Extends a detected attack by `frames` extra short frames.
    ///
    /// The reference state machine has no hangover, so `0` (the default) is
    /// the faithful behaviour.  Larger values are experimental and help only
    /// with unusually long transients; they cost bits, because short frames
    /// carry more side information than long ones.
    pub fn set_window_hangover(&mut self, frames: u8) {
        self.window_hangover = frames;
        self.window_selector.hangover_limit = frames;
    }

    /// Encodes interleaved PCM (`L, R, L, R, ...` for stereo).
    ///
    /// The returned buffer is a complete `.vqf` file.  The final frame is
    /// zero-padded, so decoding yields a multiple of [`Self::frame_size`]
    /// samples.
    pub fn encode_interleaved(&mut self, samples: &[f32]) -> Result<Vec<u8>> {
        self.encode_interleaved_with_progress(samples, |_| {})
    }

    /// Like [`Self::encode_interleaved`], but calls `progress` after every
    /// encoded frame and at phase changes.
    ///
    /// The callback runs on the thread that calls this method; it is never
    /// invoked from Rayon workers.  Keep it cheap: forwarding the snapshot over
    /// a channel or storing it in an atomic for a UI thread is usually the
    /// right approach.
    pub fn encode_interleaved_with_progress<F>(
        &mut self,
        samples: &[f32],
        mut progress: F,
    ) -> Result<Vec<u8>>
    where
        F: FnMut(EncodeProgress),
    {
        let channels = self.channels;
        if samples.len() % channels != 0 {
            return Err(Error::InvalidData(format!(
                "interleaved sample count {} is not divisible by {channels}",
                samples.len()
            )));
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(Error::InvalidData("non-finite PCM sample".into()));
        }
        let frames = samples.len() / channels;
        let blocks = (frames + self.frame_size - 1) / self.frame_size;
        let total_frames = blocks + 2;
        progress(EncodeProgress::new(
            EncodePhase::Preparing,
            0,
            total_frames,
            blocks,
            self.frame_size,
            frames as u64,
        ));
        let mut planes: Vec<Vec<f32>> = (0..channels).map(|_| Vec::with_capacity(frames)).collect();
        for frame in samples.chunks_exact(channels) {
            for (ch, sample) in frame.iter().enumerate() {
                planes[ch].push(*sample);
            }
        }
        if channels == 2 {
            mid_side(&mut planes);
        }
        self.encode_planes_with_progress(&planes, progress)
    }

    /// Encodes planar PCM, one slice per channel.
    pub fn encode_planar(&mut self, planes: &[&[f32]]) -> Result<Vec<u8>> {
        self.encode_planar_with_progress(planes, |_| {})
    }

    /// Like [`Self::encode_planar`], but reports progress through `progress`.
    pub fn encode_planar_with_progress<F>(
        &mut self,
        planes: &[&[f32]],
        mut progress: F,
    ) -> Result<Vec<u8>>
    where
        F: FnMut(EncodeProgress),
    {
        if planes.len() != self.channels {
            return Err(Error::InvalidData(format!(
                "expected {} channel planes, got {}",
                self.channels,
                planes.len()
            )));
        }
        let length = planes.first().map_or(0, |plane| plane.len());
        if planes.iter().any(|plane| plane.len() != length) {
            return Err(Error::InvalidData(
                "all channel planes must have the same length".into(),
            ));
        }
        if planes
            .iter()
            .any(|plane| plane.iter().any(|sample| !sample.is_finite()))
        {
            return Err(Error::InvalidData("non-finite PCM sample".into()));
        }
        let blocks = (length + self.frame_size - 1) / self.frame_size;
        let total_frames = blocks + 2;
        progress(EncodeProgress::new(
            EncodePhase::Preparing,
            0,
            total_frames,
            blocks,
            self.frame_size,
            length as u64,
        ));
        let mut owned: Vec<Vec<f32>> = planes.iter().map(|plane| plane.to_vec()).collect();
        if self.channels == 2 {
            mid_side(&mut owned);
        }
        self.encode_planes_with_progress(&owned, progress)
    }

    /// Encodes interleaved PCM and writes the complete file to `writer`.
    pub fn encode_interleaved_to<W: Write>(&mut self, samples: &[f32], writer: W) -> Result<()> {
        self.encode_interleaved_to_with_progress(samples, writer, |_| {})
    }

    /// Like [`Self::encode_interleaved_to`], but reports progress.
    pub fn encode_interleaved_to_with_progress<W: Write, F>(
        &mut self,
        samples: &[f32],
        mut writer: W,
        progress: F,
    ) -> Result<()>
    where
        F: FnMut(EncodeProgress),
    {
        let data = self.encode_interleaved_with_progress(samples, progress)?;
        writer.write_all(&data)?;
        Ok(())
    }

    fn encode_planes_with_progress<F>(
        &mut self,
        planes: &[Vec<f32>],
        mut progress: F,
    ) -> Result<Vec<u8>>
    where
        F: FnMut(EncodeProgress),
    {
        let frame_size = self.frame_size;
        let length = planes.first().map_or(0, |plane| plane.len());
        let blocks = (length + frame_size - 1) / frame_size;
        let input_samples = length as u64;
        // Two silent frames prime the decoder, exactly like a real VQF file.
        let total_frames = blocks + 2;
        progress(EncodeProgress::new(
            EncodePhase::Encoding,
            0,
            total_frames,
            blocks,
            frame_size,
            input_samples,
        ));
        let mut padded: Vec<Vec<f32>> = planes
            .iter()
            .map(|plane| {
                let mut output = plane.clone();
                output.resize(blocks * frame_size, 0.0);
                output
            })
            .collect();
        if self.input_gain != 1.0 {
            for plane in &mut padded {
                for sample in plane.iter_mut() {
                    *sample *= self.input_gain;
                }
            }
        }

        self.lsp_hist = [[0.0; LSP_COEFS_MAX]; 2];
        self.short_bark_hist = initial_short_bark_hist();
        self.window_selector = WindowSelector::new();
        self.window_selector.hangover_limit = self.window_hangover;
        self.attack.reset();
        self.window_types.clear();
        let auto_medium = self.auto_medium
            && self.forced_wtypes.is_empty()
            && !self.force_short
            && !self.force_medium
            && self.config.sample_rate <= 16_000
            && self.config.bit_rate_per_channel <= 16;
        let mut bits = BitWriter::new();
        for n in 0..total_frames {
            let wtype = if let Some(&forced) = self.forced_wtypes.get(n) {
                forced
            } else if self.force_short {
                2
            } else if self.force_medium || auto_medium {
                8
            } else if self.auto_window && n >= 2 {
                // The detector sees the current block plus a 5/8-block
                // lookahead, and its flag is consumed by the same frame:
                // an attack that starts the next block becomes a
                // LONG_START here and a short sequence from the next frame.
                let flag = self.attack.detect(&padded, (n - 2) * frame_size);
                self.window_selector.next(flag).wtype()
            } else {
                0
            };
            self.window_types.push(wtype);
            if wtype > 8 {
                return Err(Error::InvalidData(format!(
                    "unsupported window type {wtype}; implemented types are 0..8"
                )));
            }
            let frame = match wtype {
                1 => self.analyze_start_frame(&padded, n, blocks)?,
                2 => self.analyze_short_frame(&padded, n, blocks)?,
                3 => self.analyze_stop_frame(&padded, n, blocks)?,
                4 | 7 | 8 => self.analyze_medium_frame(&padded, n, blocks, wtype)?,
                5 | 6 => self.analyze_long_medium_frame(&padded, n, blocks, wtype)?,
                _ => self.analyze_frame(&padded, n, blocks, wtype, None)?,
            };
            let start = bits.bit_len();
            self.write_frame(&frame, &mut bits)?;
            let written = bits.bit_len() - start;
            if written != self.frame_bits as usize {
                return Err(Error::InvalidData(format!(
                    "internal error: wrote {written} bits, expected {}",
                    self.frame_bits
                )));
            }
            progress(EncodeProgress::new(
                EncodePhase::Encoding,
                n + 1,
                total_frames,
                blocks,
                frame_size,
                input_samples,
            ));
        }
        let audio = bits.into_bytes();
        let mut output = self.build_header(audio.len())?;
        output.extend_from_slice(&audio);
        progress(EncodeProgress::new(
            EncodePhase::Finalizing,
            total_frames,
            total_frames,
            blocks,
            frame_size,
            input_samples,
        ));
        Ok(output)
    }

    fn analyze_short_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        _blocks: usize,
    ) -> Result<FrameParams> {
        let mode = self.decoder.mode_tab();
        let fmode = mode.fmode[SHORT];
        let frame_size = self.frame_size;
        let sub = fmode.sub.max(1);
        let bsize = frame_size / sub;
        let sub_gains: Vec<f32> = (0..(1usize << 5))
            .map(|code| TwinVqDecoder::sub_gain_from_bits(code as u8))
            .collect();

        let mut frame = FrameParams {
            wtype: 2, // EIGHT_SHORT_SEQUENCE
            ..FrameParams::default()
        };
        frame.bark_codes.reserve(self.channels * sub);
        frame.bark_use_hist.reserve(self.channels * sub);
        frame.gain_codes.reserve(self.channels);
        frame.sub_gain_codes.reserve(self.channels * sub);
        frame.lsp.reserve(self.channels);

        // The decoder's short synthesis is a 128-point IMDCT whose first
        // half is windowed with a 64-sample sine and whose second half is
        // copied flat; consecutive blocks overlap by 32 samples.  A plain
        // 256-sample MDCT is not its inverse.  Instead, build the desired
        // IMDCT output `y` with a lifting analysis: the head and tail come
        // from the 2x2 window rotation, the middle is copied, and the
        // forward DCT-IV then produces the coefficients.
        let nshort = bsize;
        debug_assert!(nshort >= 4 && nshort % 4 == 0);
        let window_len = nshort / 2;
        let half = nshort / 4;
        let offset = (frame_size - window_len) / 2;
        let short_window: Vec<f32> = (0..window_len)
            .map(|i| ((i as f32 + 0.5) * std::f32::consts::PI / (2.0 * window_len as f32)).sin())
            .collect();

        for ch in 0..self.channels {
            let mut spectrum = vec![0.0f32; frame_size];
            let mut y = vec![0.0f32; nshort];
            let mut reversed = vec![0.0f32; nshort];
            let mut coeffs = vec![0.0f32; nshort];

            for j in 0..sub {
                let start = (frame_index as isize - 2) * frame_size as isize
                    + offset as isize
                    + (j * nshort) as isize;
                let current = block_from(planes, ch, start, nshort);
                let next = block_from(planes, ch, start + nshort as isize, nshort);

                for q in 0..half {
                    y[q] = -current[half - 1 - q] * short_window[half - 1 - q]
                        + current[half + q] * short_window[half + q];
                }
                for m in 0..(nshort - 2 * half) {
                    y[half + m] = current[2 * half + m];
                }
                for m in 0..half {
                    y[nshort - half + m] = next[m] * short_window[2 * half - 1 - m]
                        + next[2 * half - 1 - m] * short_window[m];
                }

                for i in 0..nshort {
                    reversed[i] = y[nshort - 1 - i];
                }
                self.short_dct.process(&reversed, &mut coeffs);
                let base = j * nshort;
                for i in 0..nshort {
                    spectrum[base + i] = coeffs[i] * self.short_dct_scale;
                }
            }

            let mut target_lsf = [0.0f32; LSP_COEFS_MAX];
            if !lpc_lsf_from_spectrum(
                &spectrum,
                bsize,
                sub,
                mode.n_lsp,
                &mut target_lsf[..mode.n_lsp],
            ) {
                default_lsf(mode.n_lsp, &mut target_lsf[..mode.n_lsp]);
            }
            // A short block is only a few hundred samples, so the spectral
            // LPC can be slightly over-fitted.  Pull it 10% toward the flat
            // envelope; this is a mild regulariser, not a mode-specific
            // special case.
            const SHORT_LPC_BLEND: f32 = 0.10;
            let lpc_blend = SHORT_LPC_BLEND;
            if lpc_blend > 0.0 {
                let mut flat = [0.0f32; LSP_COEFS_MAX];
                default_lsf(mode.n_lsp, &mut flat[..mode.n_lsp]);
                for (value, &flat_value) in
                    target_lsf[..mode.n_lsp].iter_mut().zip(&flat[..mode.n_lsp])
                {
                    *value = *value * (1.0 - lpc_blend) + flat_value * lpc_blend;
                }
            }
            let (lsp, final_lsp) = self.quantize_lsp(ch, &target_lsf[..mode.n_lsp]);

            let mut lpc_sub = vec![0.0f32; bsize];
            self.decoder
                .lpc_envelope(&final_lsp[..mode.n_lsp], FrameType::Short, &mut lpc_sub);
            let mut lpc_env = vec![0.0f32; frame_size];
            for j in 0..sub {
                lpc_env[j * bsize..(j + 1) * bsize].copy_from_slice(&lpc_sub);
            }

            let bark_codes_count = 1usize << fmode.bark_n_bit;
            let bark_bands = fmode.bark_env_size / fmode.bark_n_coef.max(1);
            let mut bark_raw = vec![vec![0.0f32; bark_bands]; bark_codes_count];
            for (code, values) in bark_raw.iter_mut().enumerate() {
                for (band, value) in values.iter_mut().enumerate() {
                    let raw = fmode
                        .bark_cb
                        .get(code * bark_bands + band)
                        .copied()
                        .unwrap_or(0) as f32;
                    *value = raw / 4096.0;
                }
            }
            let mut bark_history = self.short_bark_hist[ch];

            // The short codebooks expect residuals at their own RMS scale,
            // just like the long path normalises by `residual_reference`.
            // Without this, the bark fit saturates the gain range and the
            // main codebooks receive values far outside their range.
            let mut shaped = vec![0.0f32; frame_size];
            for i in 0..frame_size {
                shaped[i] = spectrum[i] / safe_gain(lpc_env[i]);
            }

            // First pass: pick a bark code per sub-block by its
            // gain-normalised shape and remember the gain that code wants.
            // The frame-wide global gain is then chosen so that the loudest
            // sub-block lands near the top of the sub-gain range, leaving
            // headroom instead of clipping at code 31.
            // The short frames have fewer main bits than long frames, so a
            // slightly higher bark floor keeps quiet bands represented and
            // avoids spending all of them on the loudest peak.  Re-evaluate
            // on real speech/music before treating this as final.
            const SHORT_BARK_FLOOR: f32 = 0.60;
            // Leave a little more room in the bark envelope so the main
            // codebooks use their dynamic range instead of sitting at ~70%
            // of their RMS.  Measured optimum is broad around 1.2.
            const SHORT_TARGET_SCALE: f32 = 1.2;
            let mut sub_gain_targets = vec![0.0f32; sub];
            let mut target = vec![0.0f32; bark_bands];
            let mut weights = vec![0.0f32; bark_bands];
            for j in 0..sub {
                let start = j * bsize;
                target.fill(0.0);
                let mut max_target = 0.0f32;
                let mut pos = 0usize;
                for (band, &count) in fmode.bark_tab.iter().enumerate() {
                    let count = (count as usize).min(bsize - pos);
                    if count > 0 {
                        let mut energy = 0.0f32;
                        for &value in &shaped[start + pos..start + pos + count] {
                            energy += value * value;
                        }
                        let amplitude = (energy / count as f32).sqrt()
                            / (self.short_residual_reference * SHORT_TARGET_SCALE);
                        target[band] = amplitude;
                        max_target = max_target.max(amplitude);
                    }
                    pos += count;
                    if pos >= bsize {
                        break;
                    }
                }

                let floor = max_target * SHORT_BARK_FLOOR;
                let mut target_energy = 0.0f32;
                for band in 0..bark_bands {
                    let weight = target[band] * target[band] + floor * floor;
                    weights[band] = weight;
                    target_energy += weight * target[band] * target[band];
                }

                let mut best_shape_error = f32::MAX;
                let mut best_gain = 0.0f32;
                for values in &bark_raw {
                    let mut dot = 0.0f32;
                    let mut energy = 0.0f32;
                    for band in 0..bark_bands {
                        let value = values[band] + 1.0;
                        dot += weights[band] * target[band] * value;
                        energy += weights[band] * value * value;
                    }
                    if energy <= 1e-12 {
                        continue;
                    }
                    let gain = dot / energy;
                    let error = target_energy - dot * dot / energy;
                    if error < best_shape_error {
                        best_shape_error = error;
                        best_gain = gain;
                    }
                }
                sub_gain_targets[j] = best_gain.max(0.0);
            }

            let max_gain = sub_gain_targets.iter().cloned().fold(0.0f32, f32::max);
            let global_code = if max_gain <= 1e-12 {
                0u8
            } else {
                // Leave headroom above the loudest sub-block.
                let headroom_slot = sub_gains.len().saturating_sub(8);
                let wanted = max_gain / sub_gains[headroom_slot].max(1e-12);
                closest_log_gain_code(&self.short_gain_bits, wanted)
            };
            let global_gain = self.short_gain_bits[global_code as usize];

            for j in 0..sub {
                let start = j * bsize;
                target.fill(0.0);
                let mut max_target = 0.0f32;
                let mut pos = 0usize;
                for (band, &count) in fmode.bark_tab.iter().enumerate() {
                    let count = (count as usize).min(bsize - pos);
                    if count > 0 {
                        let mut energy = 0.0f32;
                        for &value in &shaped[start + pos..start + pos + count] {
                            energy += value * value;
                        }
                        let amplitude = (energy / count as f32).sqrt()
                            / (self.short_residual_reference * SHORT_TARGET_SCALE);
                        target[band] = amplitude;
                        max_target = max_target.max(amplitude);
                    }
                    pos += count;
                    if pos >= bsize {
                        break;
                    }
                }

                let floor = max_target * SHORT_BARK_FLOOR;
                let mut target_energy = 0.0f32;
                for band in 0..bark_bands {
                    let weight = target[band] * target[band] + floor * floor;
                    weights[band] = weight;
                    target_energy += weight * target[band] * target[band];
                }

                let mut best_code = 0usize;
                let mut best_sub = 0usize;
                let mut best_error = f32::MAX;
                let mut best_use_hist = false;
                for (code, values) in bark_raw.iter().enumerate() {
                    for use_hist in [false, true] {
                        let mut dot = 0.0f32;
                        let mut energy = 0.0f32;
                        for band in 0..bark_bands {
                            let value = if use_hist {
                                0.6 * values[band] + 0.4 * bark_history[band] + 1.0
                            } else {
                                values[band] + 1.0
                            };
                            dot += weights[band] * target[band] * value;
                            energy += weights[band] * value * value;
                        }
                        if energy <= 1e-12 {
                            continue;
                        }
                        // The weighted error is quadratic in the gain, so
                        // the exact discrete sub-gain search is cheap.
                        for (sub_code, &sub_gain) in sub_gains.iter().enumerate() {
                            let gain = global_gain * sub_gain;
                            let error = target_energy - 2.0 * gain * dot + gain * gain * energy;
                            if error < best_error {
                                best_error = error;
                                best_code = code;
                                best_sub = sub_code;
                                best_use_hist = use_hist;
                            }
                        }
                    }
                }

                let gain = global_gain * sub_gains[best_sub];
                let mut bark_env = vec![0.0f32; bsize];
                let mut pos = 0usize;
                for (band, &count) in fmode.bark_tab.iter().enumerate() {
                    let count = (count as usize).min(bsize - pos);
                    let raw = bark_raw[best_code][band];
                    let value = if best_use_hist {
                        0.6 * raw + 0.4 * bark_history[band] + 1.0
                    } else {
                        raw + 1.0
                    };
                    let value = gain * value;
                    for v in &mut bark_env[pos..pos + count] {
                        *v = value;
                    }
                    pos += count;
                    if pos >= bsize {
                        break;
                    }
                }
                // The decoder stores the raw (pre-prediction) coefficient,
                // whether or not the history bit was set.
                bark_history[..bark_bands].copy_from_slice(&bark_raw[best_code][..bark_bands]);

                frame.sub_gain_codes.push(best_sub as u8);
                frame.bark_codes.push(best_code as u8);
                frame.bark_use_hist.push(best_use_hist);
                let base = ch * frame_size;
                for i in 0..bsize {
                    let lpc = safe_gain(lpc_env[start + i]);
                    let bark = safe_gain(bark_env[i]);
                    self.global_residual[base + start + i] = spectrum[start + i] / (bark * lpc);
                    let weight = (bark * lpc).abs();
                    self.global_weight[base + start + i] = weight * weight;
                }
            }

            self.short_bark_hist[ch] = bark_history;
            frame.gain_codes.push(global_code);
            frame.lsp.push(lsp);
        }

        let permutation = self.decoder.permutation(FrameType::Short);
        let codebooks = &self.codebooks[SHORT];
        // Short and Medium frames are not on the 44.1 kHz long-only hot path;
        // keep their VQ exhaustive so their quality does not regress.
        frame.main_codes = quantize_subvectors_preselect(
            &codebooks.plan,
            permutation,
            &codebooks.cb0,
            &codebooks.cb1,
            codebooks.code_len,
            &self.global_residual,
            Some(&self.global_weight),
            64,
        )?;

        Ok(frame)
    }

    fn analyze_long_medium_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        blocks: usize,
        wtype: u8,
    ) -> Result<FrameParams> {
        if wtype == 6 {
            // MEDIUM_LONG uses the normal long synthesis window in the
            // decoder, so the standard long analysis is its inverse.
            return self.analyze_frame(planes, frame_index, blocks, 6, None);
        }
        debug_assert_eq!(wtype, 5);
        let frame_size = self.frame_size;
        let norm = if self.channels == 1 { 2.0f32 } else { 1.0f32 };
        let scale = -(norm / frame_size as f32).sqrt() / (1 << 15) as f32;
        let factor = -2.0 / scale;
        let shift = -(frame_size as isize);

        let channels = self.channels;
        let mut spectra = Vec::with_capacity(channels);
        for ch in 0..channels {
            let current_start = frame_index as isize * frame_size as isize + shift;
            let previous_start = current_start - frame_size as isize;
            let current = block_from(planes, ch, current_start, frame_size);
            let previous = block_from(planes, ch, previous_start, frame_size);
            let mut spectrum = vec![0.0f32; frame_size];
            self.transition
                .long_medium(&previous, &current, &mut spectrum);
            for value in &mut spectrum {
                *value *= factor;
            }
            spectra.push(spectrum);
        }
        self.analyze_frame(planes, frame_index, blocks, 5, Some(&spectra))
    }

    fn analyze_medium_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        _blocks: usize,
        wtype: u8,
    ) -> Result<FrameParams> {
        let mode = self.decoder.mode_tab();
        let fmode = mode.fmode[MEDIUM];
        let frame_size = self.frame_size;
        let sub = fmode.sub.max(1);
        let bsize = frame_size / sub;
        let n_coef = fmode.bark_n_coef.max(1);
        let fw = fmode.bark_env_size / n_coef;
        let bands = fmode.bark_env_size;
        let n_codes = 1usize << fmode.bark_n_bit;
        let total_combos = n_codes.pow(n_coef as u32);
        let offset = (frame_size - bsize) / 2;
        // wtype 4 is a long -> medium transition: the first medium
        // sub-block uses the short window size, the following ones use the
        // normal medium window.
        let short_wsize = frame_size / (mode.fmode[SHORT].sub.max(1) * 2);
        let short_half = short_wsize / 2;
        let transition_offset = (frame_size - short_wsize) / 2;
        let transition_advance = short_half + bsize / 2;
        let short_window: Vec<f32> = (0..short_wsize)
            .map(|i| ((i as f32 + 0.5) * std::f32::consts::PI / (2.0 * short_wsize as f32)).sin())
            .collect();
        let sub_gains: Vec<f32> = (0..(1usize << 5))
            .map(|code| TwinVqDecoder::sub_gain_from_bits(code as u8))
            .collect();

        let mut frame = FrameParams {
            wtype,
            ..FrameParams::default()
        };
        frame.bark_codes.reserve(self.channels * sub * n_coef);
        frame.bark_use_hist.reserve(self.channels * sub);
        frame.gain_codes.reserve(self.channels);
        frame.sub_gain_codes.reserve(self.channels * sub);
        frame.lsp.reserve(self.channels);

        // Decoder layout: cb_index = fw * code[coefficient] + band.
        let mut bark_raw = vec![vec![0.0f32; fw]; n_coef * n_codes];
        for c in 0..n_coef {
            for code in 0..n_codes {
                for i in 0..fw {
                    let raw = fmode.bark_cb.get(code * fw + i).copied().unwrap_or(0) as f32;
                    bark_raw[c * n_codes + code][i] = raw / 4096.0;
                }
            }
        }

        for ch in 0..self.channels {
            let mut spectrum = vec![0.0f32; frame_size];
            let mut target_t = vec![0.0f32; bsize];
            let mut reversed = vec![0.0f32; bsize];
            let mut coeffs = vec![0.0f32; bsize];
            let frame_start = (frame_index as isize - 2) * frame_size as isize;
            let mut sb = 0usize;
            if wtype == 4 {
                // First medium sub-block: short window at the start, then
                // a flat copy.  This is the inverse of the decoder's
                // long-medium synthesis.
                let start = frame_start + transition_offset as isize;
                let x = block_from(planes, ch, start, bsize + short_half);
                let mut y = vec![0.0f32; bsize];
                for q in 0..short_half {
                    y[q] = -x[short_half - 1 - q] * short_window[short_half - 1 - q]
                        + x[short_half + q] * short_window[short_half + q];
                }
                for m in 0..(bsize - short_half) {
                    y[short_half + m] = x[2 * short_half + m];
                }
                for i in 0..bsize {
                    reversed[i] = y[bsize - 1 - i];
                }
                self.medium_dct.process(&reversed, &mut coeffs);
                for i in 0..bsize {
                    spectrum[i] = coeffs[i] * self.medium_dct_scale;
                }
                sb = 1;
            }
            for current_sb in sb..sub {
                let start = if wtype == 4 {
                    frame_start
                        + transition_offset as isize
                        + transition_advance as isize
                        + ((current_sb - 1) * bsize) as isize
                } else {
                    frame_start + offset as isize + (current_sb * bsize) as isize
                };
                let current = block_from(planes, ch, start, bsize);
                let next = block_from(planes, ch, start + bsize as isize, bsize);
                target_time_buffer(&current, &next, &mut target_t);
                for i in 0..bsize {
                    reversed[i] = target_t[bsize - 1 - i];
                }
                self.medium_dct.process(&reversed, &mut coeffs);
                let base = current_sb * bsize;
                for i in 0..bsize {
                    spectrum[base + i] = coeffs[i] * self.medium_dct_scale;
                }
            }

            let mut target_lsf = [0.0f32; LSP_COEFS_MAX];
            if !lpc_lsf_from_spectrum(
                &spectrum,
                bsize,
                sub,
                mode.n_lsp,
                &mut target_lsf[..mode.n_lsp],
            ) {
                default_lsf(mode.n_lsp, &mut target_lsf[..mode.n_lsp]);
            }
            let (lsp, final_lsp) = self.quantize_lsp(ch, &target_lsf[..mode.n_lsp]);

            let mut lpc_sub = vec![0.0f32; bsize];
            self.decoder
                .lpc_envelope(&final_lsp[..mode.n_lsp], FrameType::Medium, &mut lpc_sub);
            let mut lpc_env = vec![0.0f32; frame_size];
            for sb in 0..sub {
                lpc_env[sb * bsize..(sb + 1) * bsize].copy_from_slice(&lpc_sub);
            }

            let mut shaped = vec![0.0f32; frame_size];
            for i in 0..frame_size {
                shaped[i] = spectrum[i] / safe_gain(lpc_env[i]);
            }

            // Medium frames have more main bits than short frames but fewer
            // than long frames; these are the measured trade-offs for that
            // budget (see docs/encoder-improvements.txt).
            const MEDIUM_BARK_FLOOR: f32 = 0.30;
            const MEDIUM_TARGET_SCALE: f32 = 1.20;
            let medium_bark_floor = MEDIUM_BARK_FLOOR;
            let medium_target_scale = MEDIUM_TARGET_SCALE;
            let mut sub_targets = vec![vec![0.0f32; bands]; sub];
            let mut sub_weights = vec![vec![0.0f32; bands]; sub];
            for sb in 0..sub {
                let start = sb * bsize;
                let target = &mut sub_targets[sb];
                let weights = &mut sub_weights[sb];
                let mut max_target = 0.0f32;
                let mut pos = 0usize;
                for band in 0..bands {
                    let count = (fmode.bark_tab[band] as usize).min(bsize - pos);
                    if count > 0 {
                        let mut energy = 0.0f32;
                        for &value in &shaped[start + pos..start + pos + count] {
                            energy += value * value;
                        }
                        let amplitude = (energy / count as f32).sqrt()
                            / (self.medium_residual_reference * medium_target_scale);
                        target[band] = amplitude;
                        max_target = max_target.max(amplitude);
                    }
                    pos += count;
                    if pos >= bsize {
                        break;
                    }
                }
                let floor = max_target * medium_bark_floor;
                for band in 0..bands {
                    weights[band] = target[band] * target[band] + floor * floor;
                }
            }

            let mut sub_gain_targets = vec![0.0f32; sub];
            let mut values = vec![0.0f32; bands];
            let mut codes = [0usize; 4];
            for sb in 0..sub {
                let target = &sub_targets[sb];
                let weights = &sub_weights[sb];
                let target_energy: f32 = (0..bands)
                    .map(|band| weights[band] * target[band] * target[band])
                    .sum();
                let mut best_shape_error = f32::MAX;
                let mut best_gain = 0.0f32;
                for combo in 0..total_combos {
                    let mut remainder = combo;
                    for code in codes.iter_mut().take(n_coef) {
                        *code = remainder % n_codes;
                        remainder /= n_codes;
                    }
                    let mut band_idx = 0usize;
                    for i in 0..fw {
                        for (c, &code) in codes.iter().enumerate().take(n_coef) {
                            values[band_idx] = bark_raw[c * n_codes + code][i] + 1.0;
                            band_idx += 1;
                        }
                    }
                    let mut dot = 0.0f32;
                    let mut energy = 0.0f32;
                    for band in 0..bands {
                        dot += weights[band] * target[band] * values[band];
                        energy += weights[band] * values[band] * values[band];
                    }
                    if energy <= 1e-12 {
                        continue;
                    }
                    let gain = dot / energy;
                    let error = target_energy - dot * dot / energy;
                    if error < best_shape_error {
                        best_shape_error = error;
                        best_gain = gain;
                    }
                }
                sub_gain_targets[sb] = best_gain.max(0.0);
            }

            let max_gain = sub_gain_targets.iter().cloned().fold(0.0f32, f32::max);
            let global_code = if max_gain <= 1e-12 {
                0u8
            } else {
                let headroom_slot = sub_gains.len().saturating_sub(8);
                let wanted = max_gain / sub_gains[headroom_slot].max(1e-12);
                closest_log_gain_code(&self.short_gain_bits, wanted)
            };
            let global_gain = self.short_gain_bits[global_code as usize];

            for sb in 0..sub {
                let target = &sub_targets[sb];
                let weights = &sub_weights[sb];
                let target_energy: f32 = (0..bands)
                    .map(|band| weights[band] * target[band] * target[band])
                    .sum();
                let mut best_sub = 0usize;
                let mut best_error = f32::MAX;
                let mut best_codes = [0usize; 4];
                for combo in 0..total_combos {
                    let mut remainder = combo;
                    for code in codes.iter_mut().take(n_coef) {
                        *code = remainder % n_codes;
                        remainder /= n_codes;
                    }
                    let mut band_idx = 0usize;
                    for i in 0..fw {
                        for (c, &code) in codes.iter().enumerate().take(n_coef) {
                            values[band_idx] = bark_raw[c * n_codes + code][i] + 1.0;
                            band_idx += 1;
                        }
                    }
                    let mut dot = 0.0f32;
                    let mut energy = 0.0f32;
                    for band in 0..bands {
                        dot += weights[band] * target[band] * values[band];
                        energy += weights[band] * values[band] * values[band];
                    }
                    if energy <= 1e-12 {
                        continue;
                    }
                    for (sub_code, &sub_gain) in sub_gains.iter().enumerate() {
                        let gain = global_gain * sub_gain;
                        let error = target_energy - 2.0 * gain * dot + gain * gain * energy;
                        if error < best_error {
                            best_error = error;
                            best_sub = sub_code;
                            best_codes.copy_from_slice(&codes);
                        }
                    }
                }
                let gain = global_gain * sub_gains[best_sub];
                let mut bark_env = vec![0.0f32; bsize];
                let mut pos = 0usize;
                let mut band_idx = 0usize;
                for i in 0..fw {
                    for (c, &code) in best_codes.iter().enumerate().take(n_coef) {
                        let value = gain * (bark_raw[c * n_codes + code][i] + 1.0);
                        let count = (fmode.bark_tab[band_idx] as usize).min(bsize - pos);
                        for slot in &mut bark_env[pos..pos + count] {
                            *slot = value;
                        }
                        pos += count;
                        band_idx += 1;
                        if pos >= bsize {
                            break;
                        }
                    }
                    if pos >= bsize {
                        break;
                    }
                }

                for &code in best_codes.iter().take(n_coef) {
                    frame.bark_codes.push(code as u8);
                }
                frame.bark_use_hist.push(false);
                frame.sub_gain_codes.push(best_sub as u8);
                let base = ch * frame_size;
                let start = sb * bsize;
                for i in 0..bsize {
                    let lpc = safe_gain(lpc_env[start + i]);
                    let bark = safe_gain(bark_env[i]);
                    self.global_residual[base + start + i] = spectrum[start + i] / (bark * lpc);
                    let weight = (bark * lpc).abs();
                    self.global_weight[base + start + i] = weight * weight;
                }
            }

            frame.gain_codes.push(global_code);
            frame.lsp.push(lsp);
        }

        let permutation = self.decoder.permutation(FrameType::Medium);
        let codebooks = &self.codebooks[MEDIUM];
        frame.main_codes = quantize_subvectors_preselect(
            &codebooks.plan,
            permutation,
            &codebooks.cb0,
            &codebooks.cb1,
            codebooks.code_len,
            &self.global_residual,
            Some(&self.global_weight),
            64,
        )?;
        Ok(frame)
    }

    fn analyze_start_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        blocks: usize,
    ) -> Result<FrameParams> {
        self.analyze_transition_frame(planes, frame_index, blocks, 1)
    }

    fn analyze_stop_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        blocks: usize,
    ) -> Result<FrameParams> {
        self.analyze_transition_frame(planes, frame_index, blocks, 3)
    }

    fn analyze_transition_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        blocks: usize,
        wtype: u8,
    ) -> Result<FrameParams> {
        debug_assert!(matches!(wtype, 1 | 3));
        let frame_size = self.frame_size;
        let shift = -(frame_size as isize);
        let norm = if self.channels == 1 { 2.0f32 } else { 1.0f32 };
        let scale = -(norm / frame_size as f32).sqrt() / (1 << 15) as f32;
        let factor = -2.0 / scale;

        let channels = self.channels;
        let mut spectra = Vec::with_capacity(channels);
        for ch in 0..channels {
            let current_start = frame_index as isize * frame_size as isize + shift;
            let previous_start = current_start - frame_size as isize;
            let current = block_from(planes, ch, current_start, frame_size);
            let previous = block_from(planes, ch, previous_start, frame_size);
            let mut spectrum = vec![0.0f32; frame_size];
            if wtype == 1 {
                self.transition
                    .long_start(&previous, &current, &mut spectrum);
            } else {
                self.transition
                    .long_stop(&previous, &current, &mut spectrum);
            }
            for value in &mut spectrum {
                *value *= factor;
            }
            spectra.push(spectrum);
        }

        self.analyze_frame(planes, frame_index, blocks, wtype, Some(&spectra))
    }

    fn analyze_frame(
        &mut self,
        planes: &[Vec<f32>],
        frame_index: usize,
        blocks: usize,
        wtype: u8,
        spectra: Option<&[Vec<f32>]>,
    ) -> Result<FrameParams> {
        let mode = self.decoder.mode_tab();
        let fmode = mode.fmode[LONG];
        let frame_size = self.frame_size;
        let zero = vec![0.0f32; frame_size];

        let mut frame = FrameParams {
            wtype,
            ..FrameParams::default()
        };
        frame.bark_codes.reserve(self.channels * self.bark_n_coef);
        frame.gain_codes.reserve(self.channels);
        frame.lsp.reserve(self.channels);
        frame.p_coef = vec![0u16; self.channels];
        frame.g_coef = vec![0u8; self.channels];

        let mut shaped_channels = Vec::with_capacity(self.channels);
        let mut lpc_channels = Vec::with_capacity(self.channels);
        let mut lsp_codings = Vec::with_capacity(self.channels);

        // First pass: transform and LPC envelope.
        for ch in 0..self.channels {
            let current = block_for(planes, ch, frame_index, blocks, frame_size).unwrap_or(&zero);
            let next = block_for(planes, ch, frame_index + 1, blocks, frame_size).unwrap_or(&zero);

            let mut target_t = vec![0.0f32; frame_size];
            target_time_buffer(current, next, &mut target_t);

            let mut reversed = vec![0.0f32; frame_size];
            for i in 0..frame_size {
                reversed[i] = target_t[frame_size - 1 - i];
            }
            let mut spectrum = vec![0.0f32; frame_size];
            self.dct.process(&reversed, &mut spectrum);
            for value in &mut spectrum {
                *value *= self.dct_scale;
            }
            if let Some(spectra) = spectra {
                if let Some(override_spectrum) = spectra.get(ch) {
                    spectrum.copy_from_slice(&override_spectrum[..frame_size]);
                }
            }

            let mut target_lsf = [0.0f32; LSP_COEFS_MAX];
            // Start/stop frames use their own analysis spectrum, not the
            // normal long overlap buffer, so the LPC envelope must be derived
            // from that same spectrum.  Otherwise the whitening filter and the
            // quantised spectrum describe different signals.
            let lpc_ok = if spectra.is_some() {
                lpc_lsf_from_spectrum(
                    &spectrum,
                    frame_size,
                    1,
                    mode.n_lsp,
                    &mut target_lsf[..mode.n_lsp],
                )
            } else if self.legacy_long_lpc {
                lpc_lsf(&target_t, mode.n_lsp, &mut target_lsf[..mode.n_lsp])
            } else {
                // Reference long-frame LPC: analyse the MDCT power spectrum,
                // not the time-domain overlap buffer.  The mild gamma is a
                // stability/bandwidth-expansion term from the reference.
                lpc_lsf_from_spectrum_mode(
                    &spectrum,
                    frame_size,
                    1,
                    mode.n_lsp,
                    &mut target_lsf[..mode.n_lsp],
                    false,
                    self.long_lpc_gamma,
                )
            };
            if !lpc_ok {
                default_lsf(mode.n_lsp, &mut target_lsf[..mode.n_lsp]);
            }
            let (lsp, final_lsp) = self.quantize_lsp(ch, &target_lsf[..mode.n_lsp]);

            let mut lpc_env = vec![0.0f32; frame_size];
            self.decoder
                .lpc_envelope(&final_lsp[..mode.n_lsp], FrameType::Long, &mut lpc_env);

            let mut shaped = vec![0.0f32; frame_size];
            for i in 0..frame_size {
                let gain = lpc_env[i];
                let gain = if gain.is_finite() && gain.abs() > 1e-7 {
                    gain
                } else {
                    if gain.is_sign_negative() {
                        -1e-7
                    } else {
                        1e-7
                    }
                };
                shaped[i] = spectrum[i] / gain;
            }

            shaped_channels.push(shaped);
            lpc_channels.push(lpc_env);
            lsp_codings.push(lsp);
        }

        // Periodic-component (PPC) stage.  TwinVQ's main codebooks are
        // sparse; subtracting the harmonic series first makes the remaining
        // residual representable.  The period is found by a comb search over
        // every value representable in the bitstream, like the reference
        // encoder, instead of clamping the strongest spectral peak.
        let ppc_len = mode.ppc_shape_len;
        if ppc_len > 0 {
            let period_codes = ((1i32 << mode.ppc_period_bit) - 1).max(1);
            let mut ppc_target = vec![0.0f32; self.channels * ppc_len];
            let mut trial = vec![0.0f32; ppc_len];
            let mut best_shape = vec![0.0f32; ppc_len];

            for ch in 0..self.channels {
                let shaped = &shaped_channels[ch];
                // Reference `ntt_sear_pitch` weights the comb by
                // `(lpc_spectrum + 0.001)^-0.1`.  The reference's
                // `lpc_spectrum` is the whitening filter (1 / our envelope),
                // so the weight is `(lpc_env + 0.001)^0.1` here: harmonic
                // energy in formant bands counts more.
                let weights: Vec<f32> = lpc_channels[ch]
                    .iter()
                    .map(|&value| (value.max(0.0) + 0.001).powf(0.1))
                    .collect();
                let mut best_energy = -1.0f32;
                let mut best_p = 0i32;
                for p_coef in 0..=period_codes {
                    let indices = &self.ppc_plan.indices[p_coef as usize * ppc_len..][..ppc_len];
                    let mut energy = 0.0f32;
                    for (slot, &index) in trial.iter_mut().zip(indices) {
                        let value = if index >= 0 && (index as usize) < shaped.len() {
                            shaped[index as usize]
                        } else {
                            0.0
                        };
                        *slot = value;
                        let weight = weights.get(index.max(0) as usize).copied().unwrap_or(0.0);
                        energy += value * value * weight * weight;
                    }
                    if energy > best_energy {
                        best_energy = energy;
                        best_p = p_coef;
                        best_shape.copy_from_slice(&trial);
                    }
                }
                let norm = best_shape
                    .iter()
                    .fold(0.0f32, |maximum, value| maximum.max(value.abs()));
                if norm <= 1e-6 {
                    continue;
                }
                for j in 0..ppc_len {
                    ppc_target[ch * ppc_len + j] = best_shape[j] / norm * 10000.0;
                }
                frame.p_coef[ch] = best_p as u16;
            }

            let params = self.decoder.bitstream_params();
            let permutation = self.decoder.permutation(FrameType::Ppc);
            let ppc_cb0 = mode.ppc_shape_cb;
            let cb_len_p = self.codebooks[PPC].code_len;
            let cb1_offset = cb_len_p * 64;
            let ppc_cb1 = ppc_cb0.get(cb1_offset..).unwrap_or(&[]);
            let ppc_codebooks = &self.codebooks[PPC];
            frame.ppc_codes = quantize_subvectors_preselect(
                &ppc_codebooks.plan,
                permutation,
                &ppc_codebooks.cb0,
                &ppc_codebooks.cb1,
                ppc_codebooks.code_len,
                &ppc_target,
                None,
                64,
            )?;

            let mut ppc_shape = vec![0.0f32; self.channels * ppc_len];
            let mut ppc_codes = Vec::with_capacity(frame.ppc_codes.len() * 2);
            for &(code0, code1) in &frame.ppc_codes {
                ppc_codes.push(code0);
                ppc_codes.push(code1);
            }
            dequant(
                &ppc_codes,
                &mut ppc_shape,
                FrameType::Ppc,
                ppc_cb0,
                ppc_cb1,
                cb_len_p,
                params,
                permutation,
            )?;

            for ch in 0..self.channels {
                let shape = &ppc_shape[ch * ppc_len..(ch + 1) * ppc_len];
                let shaped = &shaped_channels[ch];

                // Place the harmonic series once with unit gain.  Every
                // candidate gain then only scales this buffer, so its error
                // is the quadratic `scale^2 * energy - 2 * scale * dot`.
                let mut base = vec![0.0f32; frame_size];
                let indices =
                    &self.ppc_plan.indices[frame.p_coef[ch] as usize * ppc_len..][..ppc_len];
                for (pos, &index) in indices.iter().enumerate() {
                    if index >= 0 && (index as usize) < base.len() {
                        base[index as usize] += shape[pos];
                    }
                }

                let max_base = base.iter().map(|value| value.abs()).fold(0.0f32, f32::max);
                let mut dot = 0.0f32;
                let mut energy = 0.0f32;
                if max_base > 1e-9 {
                    for (i, &value) in base.iter().enumerate() {
                        if value.abs() > max_base * 0.01 {
                            dot += shaped[i] * value;
                            energy += value * value;
                        }
                    }
                }

                let mut best_error = f32::MAX;
                let mut best_gain = 0usize;
                let mut best_scale = 0.0f32;
                for g_coef in 0..self.ppc_gains.len() {
                    let scale = self.ppc_gains[g_coef];
                    let error = scale * scale * energy - 2.0 * scale * dot;
                    if error < best_error {
                        best_error = error;
                        best_gain = g_coef;
                        best_scale = scale;
                    }
                }
                frame.g_coef[ch] = best_gain as u8;
                for (value, &correction) in shaped_channels[ch].iter_mut().zip(base.iter()) {
                    *value -= best_scale * correction;
                }
            }
        }

        // Second pass: bark envelope and gain for the remaining residual.
        let mut bark_envs: Vec<Vec<f32>> = Vec::with_capacity(self.channels);
        for ch in 0..self.channels {
            let shaped = &shaped_channels[ch];
            let mut band_target = vec![0.0f32; fmode.bark_env_size];
            let mut pos = 0usize;
            for (idx, &count) in fmode.bark_tab.iter().enumerate() {
                let count = count as usize;
                let end = (pos + count).min(frame_size);
                if end > pos {
                    let mut energy = 0.0f32;
                    for &value in &shaped[pos..end] {
                        energy += value * value;
                    }
                    let amplitude = (energy / (end - pos) as f32).sqrt() / self.residual_reference;
                    band_target[idx] = amplitude.max(1e-6);
                } else {
                    band_target[idx] = 1e-6;
                }
                pos = end;
            }

            let (gain_code, bark_codes, bark_bands) = self.choose_bark(&band_target);
            let mut bark_env = vec![0.0f32; frame_size];
            let mut pos = 0usize;
            for (idx, &count) in fmode.bark_tab.iter().enumerate() {
                let end = (pos + count as usize).min(frame_size);
                for value in &mut bark_env[pos..end] {
                    *value = bark_bands[idx];
                }
                pos = end;
            }
            for i in 0..frame_size {
                let gain = bark_env[i];
                let gain = if gain.is_finite() && gain.abs() > 1e-7 {
                    gain
                } else {
                    1e-7
                };
                self.global_residual[ch * frame_size + i] = shaped[i] / gain;
                let weight = (gain * lpc_channels[ch][i]).abs();
                let perceptual = self.long_perceptual_weight(ch, i);
                self.global_weight[ch * frame_size + i] = weight * weight * perceptual;
            }

            bark_envs.push(bark_env);
            frame.bark_codes.extend_from_slice(&bark_codes);
            frame.gain_codes.push(gain_code);
            frame.lsp.push(lsp_codings[ch]);
        }

        let permutation = self.decoder.permutation(FrameType::Long);
        let codebooks = &self.codebooks[LONG];
        frame.main_codes = quantize_subvectors_preselect(
            &codebooks.plan,
            permutation,
            &codebooks.cb0,
            &codebooks.cb1,
            codebooks.code_len,
            &self.global_residual,
            Some(&self.global_weight),
            self.vq_preselect,
        )?;

        // Re-quantise the global gain against the residual that was actually
        // coded, like the reference's "requntize gain" block in
        // ntt_tf_quantize_spectrum.c.  The pre-VQ fit minimises the band
        // amplitude error; once the sparse main codebooks have rounded the
        // residual, the optimal scale can move.  Keeping the bark codes and
        // re-fitting only the gain is cheap and never increases the weighted
        // reconstruction error.
        let params = self.decoder.bitstream_params();
        let mut flat = Vec::with_capacity(frame.main_codes.len() * 2);
        for &(code0, code1) in &frame.main_codes {
            flat.push(code0);
            flat.push(code1);
        }
        let mut quantised = vec![0.0f32; self.channels * frame_size];
        dequant(
            &flat,
            &mut quantised,
            FrameType::Long,
            fmode.cb0,
            fmode.cb1,
            fmode.cb_len_read,
            params,
            permutation,
        )?;
        for ch in 0..self.channels {
            let old_gain = self.gain_bits[frame.gain_codes[ch] as usize] as f64;
            if old_gain.abs() <= 1e-12 {
                continue;
            }
            let mut energy = 0.0f64;
            let mut cross = 0.0f64;
            for i in 0..frame_size {
                // Reconstructed shaped-domain contribution of the coded
                // residual for a unit global gain.
                let base =
                    quantised[ch * frame_size + i] as f64 * bark_envs[ch][i] as f64 / old_gain;
                let lpc = lpc_channels[ch][i] as f64;
                let weight = lpc * lpc * self.long_perceptual_weight(ch, i) as f64;
                energy += weight * base * base;
                cross += weight * base * shaped_channels[ch][i] as f64;
            }
            if energy <= 1e-20 {
                continue;
            }
            let mut best_code = frame.gain_codes[ch];
            let mut best_error = f64::MAX;
            for code in 0..256usize {
                let gain = self.gain_bits[code] as f64;
                // Constant term omitted: it does not depend on the code.
                let error = gain * gain * energy - 2.0 * gain * cross;
                if error < best_error {
                    best_error = error;
                    best_code = code as u8;
                }
            }
            frame.gain_codes[ch] = best_code;
        }
        Ok(frame)
    }

    /// Per-coefficient perceptual weight for long frames.
    ///
    /// The side channel and the high frequencies are the two places where the
    /// standard 80/96 kbit/s modes lose the most energy relative to the mid
    /// channel.  The factors are multiplicative and default to 1.0, so the
    /// reference-derived weighting is unchanged unless explicitly enabled.
    fn long_perceptual_weight(&self, channel: usize, index: usize) -> f32 {
        let mut factor = 1.0f32;
        if self.channels == 2 && channel == 1 {
            factor *= self.side_weight;
        }
        if self.hf_weight != 1.0 {
            let nyquist = self.config.sample_rate as f32 * 0.5;
            let frequency = index as f32 * nyquist / self.frame_size as f32;
            if frequency >= self.hf_start_hz {
                factor *= self.hf_weight;
            }
        }
        factor
    }

    fn quantize_lsp(&mut self, ch: usize, target: &[f32]) -> (LspCoding, [f32; LSP_COEFS_MAX]) {
        let mode = self.decoder.mode_tab();
        let n = mode.n_lsp;
        let split = mode.lsp_split;
        let base_count = 1usize << mode.lsp_bit1;
        let split_count = 1usize << mode.lsp_bit2;
        let cb = mode.lspcodebook;
        let cb2_off = base_count * n;
        let cb3_off = cb2_off + split_count * n;
        let hist = self.lsp_hist[ch];

        let mut ends = [0usize; 4];
        let funny = [
            -2i32,
            if split == 4 { -2 } else { 1 },
            if split == 4 { -2 } else { 1 },
            0,
        ];
        for (i, end) in ends.iter_mut().enumerate().take(split) {
            *end = ((((i + 1) * n) as i32 + funny[i]) / split as i32).max(0) as usize;
        }

        // `target` is the desired pre-blend LSF vector.  The decoder applies
        // the history blend *after* the codebooks, so quantising the pre
        // vector directly keeps the filter stable across the two priming
        // frames and avoids inverting a poorly conditioned blend.
        let mut best_error = f32::MAX;
        let mut best_coding = LspCoding::default();
        let mut best_final = [0.0f32; LSP_COEFS_MAX];
        let mut best_hist = hist;

        for h in 0..(1usize << mode.lsp_bit0) {
            for base in 0..base_count {
                let mut idx2 = [0u8; 4];
                let mut pre_q = [0.0f32; LSP_COEFS_MAX];
                for j in 0..n {
                    pre_q[j] = cb[base * n + j];
                }

                let mut start = 0usize;
                for (i, &end) in ends.iter().enumerate().take(split) {
                    let end = end.min(n);
                    if end <= start {
                        continue;
                    }
                    let mut best_split = 0usize;
                    let mut best_split_error = f32::MAX;
                    for s in 0..split_count {
                        let mut error = 0.0f32;
                        for j in start..end {
                            let value = cb[base * n + j] + cb[cb2_off + s * n + j];
                            let diff = value - target[j];
                            error += diff * diff;
                        }
                        if error < best_split_error {
                            best_split_error = error;
                            best_split = s;
                        }
                    }
                    idx2[i] = best_split as u8;
                    for j in start..end {
                        pre_q[j] += cb[cb2_off + best_split * n + j];
                    }
                    start = end;
                }

                let mut history = pre_q;
                rearrange_lsp(n, &mut history[..n], 0.0001);

                let mut final_lsp = history;
                for j in 0..n {
                    let weight = cb[cb3_off + h * n + j];
                    final_lsp[j] = history[j] * (1.0 - weight) + hist[j] * weight;
                }
                rearrange_lsp(n, &mut final_lsp[..n], 0.0001);
                rearrange_lsp(n, &mut final_lsp[..n], 0.000095);
                sort_nearly_sorted_floats(&mut final_lsp[..n]);

                let mut error = 0.0f32;
                for j in 0..n {
                    let diff = history[j] - target[j];
                    error += diff * diff;
                    let diff = final_lsp[j] - target[j];
                    error += 0.25 * diff * diff;
                }
                if error < best_error {
                    best_error = error;
                    best_coding = LspCoding {
                        hist_idx: h as u8,
                        idx1: base as u8,
                        idx2,
                    };
                    best_final = final_lsp;
                    best_hist = history;
                }
            }
        }

        self.lsp_hist[ch] = best_hist;
        (best_coding, best_final)
    }

    fn choose_bark(&self, target: &[f32]) -> (u8, Vec<u8>, Vec<f32>) {
        // Fit the bark envelope in the amplitude domain, weighted by band
        // energy.  Loud bands matter most: the sparse main codebooks can
        // leave quiet bands inaccurate without much audible effect.
        let max_target = target.iter().cloned().fold(0.0f32, f32::max);
        let floor = max_target * self.long_bark_floor.max(0.0);
        let mut weights = Vec::with_capacity(target.len());
        let mut total_weight = 0.0f32;
        for &value in target {
            let weight = value * value + floor * floor;
            weights.push(weight);
            total_weight += weight;
        }
        if total_weight <= 1e-20 {
            total_weight = 1.0;
        }
        for weight in &mut weights {
            *weight /= total_weight;
        }

        let mut gain_code = 128usize;
        let mut codes = vec![0u8; self.bark_n_coef];

        // Alternate between codebook selection and gain refinement.  This is
        // much faster than a full 256-gain search and converges in a couple
        // of iterations.
        for _ in 0..4 {
            let gain = self.gain_bits[gain_code];
            for j in 0..self.bark_n_coef {
                let mut best_code = 0usize;
                let mut best_code_error = f32::MAX;
                for code in 0..self.bark_n_codes {
                    let mut error = 0.0f32;
                    for i in 0..self.bark_fw {
                        let index = i * self.bark_n_coef + j;
                        let predicted = gain * self.bark_st[code][i];
                        if predicted <= 0.0 {
                            error += weights[index] * target[index] * target[index] + 1e6;
                            continue;
                        }
                        let diff = target[index] - predicted;
                        error += weights[index] * diff * diff;
                    }
                    if error < best_code_error {
                        best_code_error = error;
                        best_code = code;
                    }
                }
                codes[j] = best_code as u8;
            }

            let mut best_gain = gain_code;
            let mut best_error = f32::MAX;
            for candidate in 0..256usize {
                let gain = self.gain_bits[candidate];
                let mut error = 0.0f32;
                for i in 0..self.bark_fw {
                    for j in 0..self.bark_n_coef {
                        let index = i * self.bark_n_coef + j;
                        let predicted = gain * self.bark_st[codes[j] as usize][i];
                        if predicted <= 0.0 {
                            error += weights[index] * target[index] * target[index] + 1e6;
                            continue;
                        }
                        let diff = target[index] - predicted;
                        error += weights[index] * diff * diff;
                    }
                }
                if error < best_error {
                    best_error = error;
                    best_gain = candidate;
                }
            }
            if best_gain == gain_code {
                break;
            }
            gain_code = best_gain;
        }

        let mut bands = vec![0.0f32; target.len()];
        let gain = self.gain_bits[gain_code];
        for i in 0..self.bark_fw {
            for j in 0..self.bark_n_coef {
                let index = i * self.bark_n_coef + j;
                bands[index] = gain * self.bark_st[codes[j] as usize][i];
            }
        }

        (gain_code as u8, codes, bands)
    }

    fn write_frame(&self, frame: &FrameParams, bits: &mut BitWriter) -> Result<()> {
        if frame.wtype == 2 {
            return self.write_non_long_frame(frame, bits, SHORT, 2);
        }
        if matches!(frame.wtype, 4 | 7 | 8) {
            return self.write_non_long_frame(frame, bits, MEDIUM, frame.wtype);
        }
        if !matches!(frame.wtype, 0 | 1 | 3 | 5 | 6) {
            return Err(Error::InvalidData(format!(
                "cannot write window type {} with the long layout",
                frame.wtype
            )));
        }

        let mode = self.decoder.mode_tab();
        let fmode = mode.fmode[LONG];
        let params = self.decoder.bitstream_params();

        bits.write(frame.wtype as u32, 4); // long frame (window type 0)

        for i in 0..params.n_div[LONG] {
            let second = usize::from(i >= params.bits_main_spec_change[LONG]);
            let bits0 = params.bits_main_spec[0][LONG][second];
            let bits1 = params.bits_main_spec[1][LONG][second];
            let (code0, code1) = frame
                .main_codes
                .get(i)
                .copied()
                .ok_or_else(|| Error::InvalidData("missing main code".into()))?;
            bits.write(code0 as u32, bits0 as u32);
            bits.write(code1 as u32, bits1 as u32);
        }

        for ch in 0..self.channels {
            for j in 0..self.bark_n_coef {
                let code = frame
                    .bark_codes
                    .get(ch * self.bark_n_coef + j)
                    .copied()
                    .unwrap_or(0);
                bits.write(code as u32, fmode.bark_n_bit);
            }
        }

        // One "use history" bit per channel and subblock.  Long frames have
        // one subblock; the encoder always starts from the codebook value.
        for _ in 0..self.channels {
            bits.write_bit(false);
        }

        for &code in &frame.gain_codes {
            bits.write(code as u32, GAIN_BITS);
        }

        for coding in &frame.lsp {
            bits.write(coding.hist_idx as u32, mode.lsp_bit0);
            bits.write(coding.idx1 as u32, mode.lsp_bit1);
            for j in 0..mode.lsp_split {
                bits.write(coding.idx2[j] as u32, mode.lsp_bit2);
            }
        }

        for i in 0..params.n_div[PPC] {
            let second = usize::from(i >= params.bits_main_spec_change[PPC]);
            let bits0 = params.bits_main_spec[0][PPC][second];
            let bits1 = params.bits_main_spec[1][PPC][second];
            let (code0, code1) = frame.ppc_codes.get(i).copied().unwrap_or((0, 0));
            bits.write(code0 as u32, bits0 as u32);
            bits.write(code1 as u32, bits1 as u32);
        }

        for ch in 0..self.channels {
            bits.write(
                frame.p_coef.get(ch).copied().unwrap_or(0) as u32,
                mode.ppc_period_bit,
            );
            bits.write(
                frame.g_coef.get(ch).copied().unwrap_or(0) as u32,
                mode.pgain_bit,
            );
        }

        Ok(())
    }

    fn write_non_long_frame(
        &self,
        frame: &FrameParams,
        bits: &mut BitWriter,
        ftype: usize,
        wtype: u8,
    ) -> Result<()> {
        let mode = self.decoder.mode_tab();
        let fmode = mode.fmode[ftype];
        let params = self.decoder.bitstream_params();

        bits.write(wtype as u32, 4);

        for i in 0..params.n_div[ftype] {
            let second = usize::from(i >= params.bits_main_spec_change[ftype]);
            let bits0 = params.bits_main_spec[0][ftype][second];
            let bits1 = params.bits_main_spec[1][ftype][second];
            let (code0, code1) = frame
                .main_codes
                .get(i)
                .copied()
                .ok_or_else(|| Error::InvalidData("missing non-long main code".into()))?;
            bits.write(code0 as u32, bits0 as u32);
            bits.write(code1 as u32, bits1 as u32);
        }

        let sub = fmode.sub;
        for ch in 0..self.channels {
            for j in 0..sub {
                for k in 0..fmode.bark_n_coef {
                    let index = (ch * sub + j) * fmode.bark_n_coef + k;
                    let code = frame.bark_codes.get(index).copied().unwrap_or(0);
                    bits.write(code as u32, fmode.bark_n_bit);
                }
            }
        }

        for ch in 0..self.channels {
            for j in 0..sub {
                let use_hist = frame
                    .bark_use_hist
                    .get(ch * sub + j)
                    .copied()
                    .unwrap_or(false);
                bits.write_bit(use_hist);
            }
        }

        for ch in 0..self.channels {
            let code = frame.gain_codes.get(ch).copied().unwrap_or(0);
            bits.write(code as u32, GAIN_BITS);
            for j in 0..sub {
                let index = ch * sub + j;
                let code = frame.sub_gain_codes.get(index).copied().unwrap_or(0);
                bits.write(code as u32, 5);
            }
        }

        for coding in &frame.lsp {
            bits.write(coding.hist_idx as u32, mode.lsp_bit0);
            bits.write(coding.idx1 as u32, mode.lsp_bit1);
            for j in 0..mode.lsp_split {
                bits.write(coding.idx2[j] as u32, mode.lsp_bit2);
            }
        }

        Ok(())
    }

    fn build_header(&self, audio_len: usize) -> Result<Vec<u8>> {
        let mut chunks = Vec::new();
        push_chunk(&mut chunks, b"COMM", &self.info.extradata)?;
        if let Ok(size) = u32::try_from(audio_len) {
            push_chunk(&mut chunks, b"DSIZ", &size.to_be_bytes())?;
        }

        for (key, value) in self.metadata.iter() {
            if key.eq_ignore_ascii_case("size") {
                continue;
            }
            let tag = key_to_tag(key).ok_or_else(|| {
                Error::InvalidData(format!("metadata key {key:?} is not representable in VQF"))
            })?;
            let mut payload = value.as_bytes().to_vec();
            payload.push(0);
            push_chunk(&mut chunks, &tag, &payload)?;
        }

        let header_size = u32::try_from(chunks.len())
            .map_err(|_| Error::InvalidData("VQF header is too large".into()))?;
        let mut output = Vec::with_capacity(16 + chunks.len() + 4);
        output.extend_from_slice(b"TWIN97012000");
        output.extend_from_slice(&header_size.to_be_bytes());
        output.extend_from_slice(&chunks);
        output.extend_from_slice(b"DATA");
        Ok(output)
    }
}

/// Encodes interleaved PCM into a complete VQF file.
pub fn encode_vqf(config: VqfEncoderConfig, samples: &[f32]) -> Result<Vec<u8>> {
    VqfEncoder::new(config)?.encode_interleaved(samples)
}

/// Encodes planar PCM into a complete VQF file.
pub fn encode_vqf_planar(config: VqfEncoderConfig, planes: &[&[f32]]) -> Result<Vec<u8>> {
    VqfEncoder::new(config)?.encode_planar(planes)
}

#[derive(Clone, Copy, Default)]
struct LspCoding {
    hist_idx: u8,
    idx1: u8,
    idx2: [u8; 4],
}

#[derive(Default)]
struct FrameParams {
    wtype: u8,
    main_codes: Vec<(u8, u8)>,
    ppc_codes: Vec<(u8, u8)>,
    bark_codes: Vec<u8>,
    bark_use_hist: Vec<bool>,
    gain_codes: Vec<u8>,
    sub_gain_codes: Vec<u8>,
    lsp: Vec<LspCoding>,
    p_coef: Vec<u16>,
    g_coef: Vec<u8>,
}

fn comm_bytes(channels: u8, bit_rate_per_channel: u32, rate_flag: u32) -> [u8; 12] {
    let total = bit_rate_per_channel.saturating_mul(channels as u32);
    let mut comm = [0u8; 12];
    comm[0..4].copy_from_slice(&(channels as u32 - 1).to_be_bytes());
    comm[4..8].copy_from_slice(&total.to_be_bytes());
    comm[8..12].copy_from_slice(&rate_flag.to_be_bytes());
    comm
}

fn push_chunk(output: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) -> Result<()> {
    let length = u32::try_from(payload.len())
        .map_err(|_| Error::InvalidData("VQF chunk is too large".into()))?;
    output.extend_from_slice(tag);
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(payload);
    Ok(())
}

fn key_to_tag(key: &str) -> Option<[u8; 4]> {
    let lower = key.to_ascii_lowercase();
    let tag: &[u8] = match lower.as_str() {
        "copyright" => b"(c) ",
        "arranger" => b"ARNG",
        "author" => b"AUTH",
        "band" => b"BAND",
        "conductor" => b"CDCT",
        "comment" => b"COMT",
        "filename" => b"FILE",
        "genre" => b"GENR",
        "publisher" => b"LABL",
        "composer" => b"MUSC",
        "title" => b"NAME",
        "note" => b"NOTE",
        "producer" => b"PROD",
        "personnel" => b"PRSN",
        "remixer" => b"REMX",
        "singer" => b"SING",
        "track" => b"TRCK",
        "words" => b"WORD",
        _ => {
            if key.len() != 4
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() || byte == b' ')
            {
                return None;
            }
            key.as_bytes()
        }
    };
    let mut result = [0u8; 4];
    result.copy_from_slice(tag);
    Some(result)
}

fn codebook_f32(codebook: &[i16]) -> Vec<f32> {
    codebook.iter().map(|&value| value as f32).collect()
}

fn codebook_rms(codebook: &[i16], code_len: usize, max_codes: usize) -> f32 {
    if code_len == 0 {
        return 0.0;
    }
    let codes = (codebook.len() / code_len).min(max_codes);
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for code in 0..codes {
        for j in 0..code_len {
            let value = codebook[code * code_len + j] as f64;
            sum += value * value;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt() as f32
    }
}

// Mirror the decoder's unusual initialisation: only the first three Short
// history values of channel 0 start at 0.1.
/// Mirrors the decoder's seed: FFmpeg initialises only
/// `bark_hist[FT_SHORT][0][..3]` to 0.1 (an `FF_ARRAY_ELEMS` bug).
fn initial_short_bark_hist() -> [[f32; 40]; 2] {
    let mut hist = [[0.0f32; 40]; 2];
    for value in &mut hist[0][..3] {
        *value = 0.1;
    }
    hist
}

fn safe_gain(value: f32) -> f32 {
    if value.is_finite() && value.abs() > 1e-7 {
        value
    } else if value.is_sign_negative() {
        -1e-7
    } else {
        1e-7
    }
}

/// Returns the code whose decoded gain is closest to `target` on a log
/// scale.  Gain codes are mu-law spaced, so a linear comparison would
/// over-weight the loud end of the table.
fn closest_log_gain_code(table: &[f32; 256], target: f32) -> u8 {
    if !target.is_finite() || target <= 0.0 {
        return 0;
    }
    let log_target = target.ln();
    let mut best_code = 0u8;
    let mut best_distance = f32::MAX;
    for (code, &gain) in table.iter().enumerate() {
        let distance = (gain.max(1e-30).ln() - log_target).abs();
        if distance < best_distance {
            best_distance = distance;
            best_code = code as u8;
        }
    }
    best_code
}

fn block_from(planes: &[Vec<f32>], channel: usize, start: isize, frame_size: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frame_size];
    let Some(plane) = planes.get(channel) else {
        return out;
    };
    for (i, slot) in out.iter_mut().enumerate() {
        let index = start + i as isize;
        if index >= 0 && (index as usize) < plane.len() {
            *slot = plane[index as usize];
        }
    }
    out
}

fn block_for(
    planes: &[Vec<f32>],
    channel: usize,
    frame_index: usize,
    blocks: usize,
    frame_size: usize,
) -> Option<&[f32]> {
    if frame_index < 2 {
        return None;
    }
    let block = frame_index - 2;
    if block >= blocks {
        return None;
    }
    let plane = planes.get(channel)?;
    let start = block * frame_size;
    plane.get(start..start + frame_size)
}

fn target_time_buffer(current: &[f32], next: &[f32], out: &mut [f32]) {
    let frame_size = out.len();
    let half = frame_size / 2;
    let phase = std::f32::consts::PI / (2.0 * frame_size as f32);
    for k in 0..half {
        let angle = (k as f32 + 0.5) * phase;
        let (sin, cos) = angle.sin_cos();
        // The synthesis window pairs sample k with sample frame_size - 1 - k.
        let upper = -current[k] * sin + current[frame_size - 1 - k] * cos;
        let lower = next[k] * cos + next[frame_size - 1 - k] * sin;
        out[half - 1 - k] = upper;
        out[half + k] = lower;
    }
}

fn mid_side(planes: &mut [Vec<f32>]) {
    let (left, right) = planes.split_at_mut(1);
    let left = &mut left[0];
    let right = &mut right[0];
    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        let mid = (*l + *r) * 0.5;
        let side = (*l - *r) * 0.5;
        *l = mid;
        *r = side;
    }
}

fn default_lsf(order: usize, out: &mut [f32]) {
    // LSFs of A(z) = 1: the decoder's LPC envelope is then a constant 0.5.
    // This is used as a safe fallback and as a flat starting point for the
    // codebook quantiser.
    for (i, value) in out.iter_mut().take(order).enumerate() {
        *value = (i as f32 + 1.0) * std::f32::consts::PI / (order as f32 + 1.0);
    }
}

/// Estimates the LPC line spectral frequencies of `signal`.
///
/// The encoder applies the resulting LPC envelope to the frame spectrum, so
/// this whitens the residual before the fixed TwinVQ codebooks see it.  The
/// routine returns `false` when the autocorrelation is degenerate or the
/// root search does not produce exactly `order` frequencies; the caller then
/// falls back to [`default_lsf`].
fn lag_window(order: usize, bandwidth: f64) -> Vec<f64> {
    let mut window = vec![1.0f64; order + 1];
    if bandwidth > 0.0 {
        let a = (0.5 * 0.5f64.ln() / (0.5 * std::f64::consts::PI * bandwidth).cos().ln()) as i32;
        let mut a = a as f64;
        let mut b = a;
        let mut w = 1.0f64;
        for value in window.iter_mut().skip(1) {
            b += 1.0;
            w *= a / b;
            *value = w;
            a -= 1.0;
        }
    }
    window
}

fn levinson(autocorrelation: &[f64], order: usize) -> Option<Vec<f64>> {
    let mut a = vec![0.0f64; order + 1];
    a[0] = 1.0;
    let mut error = autocorrelation[0];
    for i in 1..=order {
        let mut acc = autocorrelation[i];
        for j in 1..i {
            acc += a[j] * autocorrelation[i - j];
        }
        let reflection = -acc / error;
        if !reflection.is_finite() || reflection.abs() >= 1.0 {
            return None;
        }
        let old = a.clone();
        for j in 1..i {
            a[j] = old[j] + reflection * old[i - j];
        }
        a[i] = reflection;
        error *= 1.0 - reflection * reflection;
        if error <= 1e-12 {
            return None;
        }
    }
    Some(a)
}

fn lpc_to_lsf(a: &[f64], order: usize, out: &mut [f32]) -> bool {
    let half = (order + 1) as f64 * 0.5;
    let eval = |w: f64, real: bool| {
        // Evaluate cos((half-k)w) and sin((half-k)w) with a rotation
        // recurrence instead of one libm call per coefficient.  The grid is
        // visited thousands of times, so this is a significant win.
        let (sin_w, cos_w) = w.sin_cos();
        let (mut sin, mut cos) = (half * w).sin_cos();
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        for &coef in a {
            re += coef * cos;
            im += coef * sin;
            let next_cos = cos * cos_w + sin * sin_w;
            let next_sin = sin * cos_w - cos * sin_w;
            cos = next_cos;
            sin = next_sin;
        }
        if real {
            re
        } else {
            im
        }
    };

    const GRID: usize = 2048;
    let lo = 1e-7f64;
    let hi = std::f64::consts::PI - 1e-7;
    let mut roots: Vec<f64> = Vec::with_capacity(order);

    for real in [true, false] {
        let mut previous_w = lo;
        let mut previous = eval(lo, real);
        for step in 1..=GRID {
            let w = lo + (hi - lo) * step as f64 / GRID as f64;
            let value = eval(w, real);
            if previous == 0.0 {
                roots.push(previous_w);
            } else if value == 0.0 || previous * value < 0.0 {
                let mut low = previous_w;
                let mut high = w;
                let mut value_low = previous;
                for _ in 0..48 {
                    let mid = 0.5 * (low + high);
                    let value_mid = eval(mid, real);
                    if value_low * value_mid <= 0.0 {
                        high = mid;
                    } else {
                        low = mid;
                        value_low = value_mid;
                    }
                }
                roots.push(0.5 * (low + high));
            }
            previous_w = w;
            previous = value;
        }
    }

    roots.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    roots.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
    if roots.len() != order {
        return false;
    }
    for (slot, &root) in out.iter_mut().zip(roots.iter()) {
        *slot = root as f32;
    }
    true
}

/// Legacy time-domain LPC, kept only for real-music A/B validation.
fn lpc_lsf(signal: &[f32], order: usize, out: &mut [f32]) -> bool {
    let n = signal.len();
    if order == 0 || order > LSP_COEFS_MAX || n <= order + 2 {
        return false;
    }
    let mut windowed = vec![0.0f64; n];
    let mut energy = 0.0f64;
    for (i, (&sample, slot)) in signal.iter().zip(windowed.iter_mut()).enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
        let value = sample as f64 * w;
        *slot = value;
        energy += value * value;
    }
    if energy <= 1e-20 {
        return false;
    }
    let mut r = vec![0.0f64; order + 1];
    for (lag, value) in r.iter_mut().enumerate() {
        let mut sum = 0.0f64;
        for i in 0..n - lag {
            sum += windowed[i] * windowed[i + lag];
        }
        *value = sum / energy;
    }
    r[0] = 1.0 + 1e-9;
    let Some(a) = levinson(&r, order) else {
        return false;
    };
    lpc_to_lsf(&a, order, out)
}

/// LPC analysis from an MDCT power spectrum, following the reference encoder:
/// sum the short-block powers, compute the autocorrelation at the MDCT bin
/// spacing, apply the NTT lag window and run Levinson-Durbin.
fn lpc_lsf_from_spectrum(
    spectrum: &[f32],
    subframe: usize,
    subframes: usize,
    order: usize,
    out: &mut [f32],
) -> bool {
    lpc_lsf_from_spectrum_mode(spectrum, subframe, subframes, order, out, false, 1.0)
}

fn lpc_lsf_from_spectrum_mode(
    spectrum: &[f32],
    subframe: usize,
    subframes: usize,
    order: usize,
    out: &mut [f32],
    use_sqrt: bool,
    gamma: f64,
) -> bool {
    if order == 0
        || order > LSP_COEFS_MAX
        || subframe <= order + 2
        || spectrum.len() < subframe * subframes
    {
        return false;
    }
    let mut power = vec![0.0f64; subframe];
    for sub in 0..subframes {
        for (i, value) in power.iter_mut().enumerate() {
            let sample = spectrum[sub * subframe + i] as f64;
            *value += if use_sqrt {
                sample.abs()
            } else {
                sample * sample
            };
        }
    }
    let total: f64 = power.iter().sum();
    if total <= 1e-20 {
        return false;
    }

    let mut r = vec![0.0f64; order + 1];
    for (lag, value) in r.iter_mut().enumerate() {
        let angle = std::f64::consts::PI * lag as f64 / subframe as f64;
        let (sin_w, cos_w) = angle.sin_cos();
        let mut cos = 1.0f64;
        let mut sin = 0.0f64;
        let mut sum = 0.0f64;
        for &p in &power {
            sum += p * cos;
            let next_cos = cos * cos_w - sin * sin_w;
            let next_sin = sin * cos_w + cos * sin_w;
            cos = next_cos;
            sin = next_sin;
        }
        *value = sum;
    }
    let scale = (r[0] + 1e-5) * 1.02;
    for value in r.iter_mut().skip(1) {
        *value /= scale;
    }
    r[0] = 1.0;

    let window = lag_window(order, 0.02);
    for (value, weight) in r.iter_mut().zip(window.iter()) {
        *value *= weight;
    }
    r[0] = 1.0;

    let Some(mut a) = levinson(&r, order) else {
        return false;
    };
    if gamma < 1.0 {
        let mut factor = gamma;
        for coefficient in a.iter_mut().skip(1) {
            *coefficient *= factor;
            factor *= gamma;
        }
    }
    lpc_to_lsf(&a, order, out)
}

/// Number of coefficients accumulated before the partial-distance check.
/// Four `f32` values map to one SSE/NEON register, so this stays portable
/// while giving the compiler a vectorizable inner block.
const SEARCH_BLOCK: usize = 4;

#[inline(always)]
fn block_error<const NEGATE: bool>(remainder: &[f32], weights: &[f32], codebook: &[f32]) -> f32 {
    debug_assert_eq!(remainder.len(), SEARCH_BLOCK);
    debug_assert_eq!(weights.len(), SEARCH_BLOCK);
    debug_assert_eq!(codebook.len(), SEARCH_BLOCK);
    let mut error = 0.0f32;
    for k in 0..SEARCH_BLOCK {
        let predicted = codebook[k];
        let diff = if NEGATE {
            remainder[k] + predicted
        } else {
            remainder[k] - predicted
        };
        error += weights[k] * diff * diff;
    }
    error
}

#[inline(always)]
fn candidate_error<const NEGATE: bool>(
    remainder: &[f32],
    weights: &[f32],
    codebook: &[f32],
    start: usize,
    length: usize,
    best_error: f32,
) -> f32 {
    let codebook = &codebook[start..start + length];
    let mut error = 0.0f32;
    let mut j = 0usize;
    while j + SEARCH_BLOCK <= length {
        error += block_error::<NEGATE>(
            &remainder[j..j + SEARCH_BLOCK],
            &weights[j..j + SEARCH_BLOCK],
            &codebook[j..j + SEARCH_BLOCK],
        );
        if error >= best_error {
            return error;
        }
        j += SEARCH_BLOCK;
    }
    while j < length {
        let predicted = codebook[j];
        let diff = if NEGATE {
            remainder[j] + predicted
        } else {
            remainder[j] - predicted
        };
        error += weights[j] * diff * diff;
        if error >= best_error {
            return error;
        }
        j += 1;
    }
    error
}

struct DivisionPlan {
    position: usize,
    length: usize,
    bits0: u8,
    bits1: u8,
    count0: usize,
    count1: usize,
    signs0: usize,
    signs1: usize,
}

fn build_division_plan(params: &BitstreamParams, ftype: usize) -> Vec<DivisionPlan> {
    let divisions = params.n_div[ftype];
    let mut plan = Vec::with_capacity(divisions);
    let mut position = 0usize;
    for i in 0..divisions {
        let length = params.length[ftype][usize::from(i >= params.length_change[ftype])];
        let second = usize::from(i >= params.bits_main_spec_change[ftype]);
        let bits0 = params.bits_main_spec[0][ftype][second];
        let bits1 = params.bits_main_spec[1][ftype][second];
        plan.push(DivisionPlan {
            position,
            length,
            bits0,
            bits1,
            count0: if bits0 == 7 {
                64
            } else {
                1usize << bits0.min(7)
            },
            count1: if bits1 == 7 {
                64
            } else {
                1usize << bits1.min(7)
            },
            signs0: if bits0 == 7 { 2 } else { 1 },
            signs1: if bits1 == 7 { 2 } else { 1 },
        });
        position += length;
    }
    plan
}

struct QuantScratch {
    target: Vec<f32>,
    weight: Vec<f32>,
    remainder: Vec<f32>,
}

impl QuantScratch {
    fn new(max_length: usize) -> Self {
        Self {
            target: vec![0.0f32; max_length],
            weight: vec![1.0f32; max_length],
            remainder: vec![0.0f32; max_length],
        }
    }
}

/// Number of candidates kept per codebook and per sign before the exhaustive
/// pair search.
///
/// The reference encoder uses `N_CAN` preselection for the same reason: the
/// full 64x64 pair search is by far the most expensive part of the encoder.
/// Keeping both sign variants separately avoids discarding a good negative
/// candidate just because the positive codes happen to have larger dots.
#[cfg(test)]
const VQ_PRESELECT_PER_SIGN: usize = 48;
const VQ_KEEP_MAX: usize = 128;
const VQ_CANDIDATE_MAX: usize = 128;

#[derive(Clone, Copy)]
struct VqCandidate {
    score: f32,
    index: usize,
    negative: bool,
}

#[cfg(test)]
fn quantize_subvectors(
    plan: &[DivisionPlan],
    permutation: &[i16],
    cb0: &[f32],
    cb1: &[f32],
    code_len: usize,
    residual: &[f32],
    weights: Option<&[f32]>,
) -> Result<Vec<(u8, u8)>> {
    quantize_subvectors_preselect(
        plan,
        permutation,
        cb0,
        cb1,
        code_len,
        residual,
        weights,
        VQ_PRESELECT_PER_SIGN,
    )
}

fn quantize_subvectors_preselect(
    plan: &[DivisionPlan],
    permutation: &[i16],
    cb0: &[f32],
    cb1: &[f32],
    code_len: usize,
    residual: &[f32],
    weights: Option<&[f32]>,
    preselect_per_sign: usize,
) -> Result<Vec<(u8, u8)>> {
    let divisions = plan.len();
    if residual.iter().all(|&value| value == 0.0) {
        return Ok(vec![(0, 0); divisions]);
    }
    let preselect_per_sign = preselect_per_sign.min(64);

    let max_length = plan
        .iter()
        .map(|division| division.length)
        .max()
        .unwrap_or(0);

    // Divisions are independent, so the exhaustive split-VQ search is
    // distributed across the Rayon thread pool.  `map_init` gives each worker
    // reusable scratch buffers instead of three allocations per division.
    plan.par_iter()
        .map_init(
            || QuantScratch::new(max_length),
            |scratch, division| -> Result<(u8, u8)> {
                let length = division.length;
                let target = &mut scratch.target[..length];
                let target_weight = &mut scratch.weight[..length];
                let remainder = &mut scratch.remainder[..length];

                for j in 0..length {
                    let index = *permutation.get(division.position + j).ok_or_else(|| {
                        Error::InvalidData(
                            "TwinVQ permutation is shorter than the bit allocation".into(),
                        )
                    })? as usize;
                    target[j] = residual.get(index).copied().unwrap_or(0.0);
                    target_weight[j] = weights
                        .and_then(|values| values.get(index))
                        .copied()
                        .unwrap_or(1.0)
                        .max(1e-6);
                }

                // Preselect the codebook entries that best align with the
                // weighted target.  The score ignores the cross term with the
                // other codebook, so keep a generous number of candidates and
                // let the exhaustive pair search decide among them.
                let empty = VqCandidate {
                    score: 0.0,
                    index: 0,
                    negative: false,
                };
                let mut candidates0 = [empty; VQ_CANDIDATE_MAX];
                let mut candidates1 = [empty; VQ_CANDIDATE_MAX];
                let mut valid0 = 0usize;
                let mut valid1 = 0usize;

                for index0 in 0..division.count0.min(64) {
                    let start0 = index0 * code_len;
                    if start0 + length > cb0.len() {
                        continue;
                    }
                    let mut dot = 0.0f32;
                    let mut norm = 0.0f32;
                    for j in 0..length {
                        let value = cb0[start0 + j];
                        dot += target_weight[j] * target[j] * value;
                        norm += target_weight[j] * value * value;
                    }
                    if division.signs0 == 2 {
                        candidates0[valid0] = VqCandidate {
                            score: 2.0 * dot - norm,
                            index: index0,
                            negative: false,
                        };
                        valid0 += 1;
                        candidates0[valid0] = VqCandidate {
                            score: -2.0 * dot - norm,
                            index: index0,
                            negative: true,
                        };
                        valid0 += 1;
                    } else {
                        candidates0[valid0] = VqCandidate {
                            score: 2.0 * dot - norm,
                            index: index0,
                            negative: false,
                        };
                        valid0 += 1;
                    }
                }
                for index1 in 0..division.count1.min(64) {
                    let start1 = index1 * code_len;
                    if start1 + length > cb1.len() {
                        continue;
                    }
                    let mut dot = 0.0f32;
                    let mut norm = 0.0f32;
                    for j in 0..length {
                        let value = cb1[start1 + j];
                        dot += target_weight[j] * target[j] * value;
                        norm += target_weight[j] * value * value;
                    }
                    if division.signs1 == 2 {
                        candidates1[valid1] = VqCandidate {
                            score: 2.0 * dot - norm,
                            index: index1,
                            negative: false,
                        };
                        valid1 += 1;
                        candidates1[valid1] = VqCandidate {
                            score: -2.0 * dot - norm,
                            index: index1,
                            negative: true,
                        };
                        valid1 += 1;
                    } else {
                        candidates1[valid1] = VqCandidate {
                            score: 2.0 * dot - norm,
                            index: index1,
                            negative: false,
                        };
                        valid1 += 1;
                    }
                }
                if valid0 == 0 || valid1 == 0 {
                    return Ok((0, 0));
                }

                candidates0[..valid0].sort_unstable_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                candidates1[..valid1].sort_unstable_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });

                let mut kept0 = [empty; VQ_KEEP_MAX];
                let mut kept1 = [empty; VQ_KEEP_MAX];
                let mut keep0 = 0usize;
                let mut positive0 = 0usize;
                let mut negative0 = 0usize;
                for candidate in &candidates0[..valid0] {
                    if candidate.negative {
                        if negative0 < preselect_per_sign {
                            kept0[keep0] = *candidate;
                            keep0 += 1;
                            negative0 += 1;
                        }
                    } else if positive0 < preselect_per_sign {
                        kept0[keep0] = *candidate;
                        keep0 += 1;
                        positive0 += 1;
                    }
                    if positive0 >= preselect_per_sign && negative0 >= preselect_per_sign {
                        break;
                    }
                }
                let mut keep1 = 0usize;
                let mut positive1 = 0usize;
                let mut negative1 = 0usize;
                for candidate in &candidates1[..valid1] {
                    if candidate.negative {
                        if negative1 < preselect_per_sign {
                            kept1[keep1] = *candidate;
                            keep1 += 1;
                            negative1 += 1;
                        }
                    } else if positive1 < preselect_per_sign {
                        kept1[keep1] = *candidate;
                        keep1 += 1;
                        positive1 += 1;
                    }
                    if positive1 >= preselect_per_sign && negative1 >= preselect_per_sign {
                        break;
                    }
                }
                if keep0 == 0 || keep1 == 0 {
                    return Ok((0, 0));
                }

                let mut best_error = f32::MAX;
                let mut best_index0 = 0usize;
                let mut best_index1 = 0usize;
                let mut best_sign0 = false;
                let mut best_sign1 = false;

                for candidate0 in &kept0[..keep0] {
                    let index0 = candidate0.index;
                    let negative0 = candidate0.negative;
                    let start0 = index0 * code_len;
                    if negative0 {
                        for j in 0..length {
                            remainder[j] = target[j] + cb0[start0 + j];
                        }
                    } else {
                        for j in 0..length {
                            remainder[j] = target[j] - cb0[start0 + j];
                        }
                    }
                    for candidate1 in &kept1[..keep1] {
                        let index1 = candidate1.index;
                        let negative1 = candidate1.negative;
                        let start1 = index1 * code_len;
                        let error = if negative1 {
                            candidate_error::<true>(
                                remainder,
                                target_weight,
                                cb1,
                                start1,
                                length,
                                best_error,
                            )
                        } else {
                            candidate_error::<false>(
                                remainder,
                                target_weight,
                                cb1,
                                start1,
                                length,
                                best_error,
                            )
                        };
                        if error < best_error {
                            best_error = error;
                            best_index0 = index0;
                            best_index1 = index1;
                            best_sign0 = negative0;
                            best_sign1 = negative1;
                        }
                    }
                }

                let code0 = combine_code(best_index0, division.bits0 as u32, best_sign0);
                let code1 = combine_code(best_index1, division.bits1 as u32, best_sign1);
                Ok((code0, code1))
            },
        )
        .collect()
}

fn combine_code(index: usize, bits: u32, negative: bool) -> u8 {
    let mut code = index as u32;
    if bits == 7 && negative {
        code |= 0x40;
    }
    code as u8
}

#[cfg(all(test, feature = "decode"))]
mod tests {
    use super::*;
    use crate::vqf::decode_vqf;

    fn sine(sample_rate: u32, channels: usize, length: usize, frequency: f32) -> Vec<f32> {
        let mut samples = Vec::with_capacity(length * channels);
        for i in 0..length {
            let phase = 2.0 * std::f32::consts::PI * frequency * i as f32 / sample_rate as f32;
            let value = phase.sin() * 0.4;
            for channel in 0..channels {
                samples.push(if channel == 0 { value } else { value * 0.5 });
            }
        }
        samples
    }

    #[test]
    #[ignore = "slow: exercises all standard and extended modes in mono and stereo"]
    fn encodes_and_decodes_every_mode() {
        let modes = [
            (8000u32, 8u32),
            (11025, 8),
            (11025, 10),
            (16000, 16),
            (22050, 20),
            (22050, 24),
            (22050, 32),
            (44100, 40),
            (44100, 48),
            (44100, 64),
            (44100, 80),
        ];
        for &(sample_rate, per_channel) in &modes {
            for channels in 1..=2u8 {
                let config = VqfEncoderConfig::new(sample_rate, channels, per_channel);
                let mut encoder = VqfEncoder::new(config).unwrap();
                let frame_size = encoder.frame_size();
                let length = frame_size * 3 + 17;
                let samples = vec![0.0f32; length * channels as usize];
                let file = encoder.encode_interleaved(&samples).unwrap();
                let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
                assert_eq!(decoded.channels, channels as usize);
                assert_eq!(decoded.sample_count(), frame_size * 4);
                assert!(decoded
                    .planes
                    .iter()
                    .all(|plane| plane.iter().all(|sample| sample.is_finite())));
            }
        }
    }

    #[test]
    #[ignore = "slow: all modes and all window paths"]
    fn all_modes_all_window_paths() {
        let modes = [
            (8000u32, 8u32),
            (11025, 8),
            (11025, 10),
            (16000, 16),
            (22050, 20),
            (22050, 24),
            (22050, 32),
            (44100, 40),
            (44100, 48),
            (44100, 64),
            (44100, 80),
        ];
        for &(sample_rate, bit_rate) in &modes {
            for channels in 1..=2u8 {
                let config = VqfEncoderConfig::new(sample_rate, channels, bit_rate);
                let probe = VqfEncoder::new(config).unwrap();
                let frame_size = probe.frame_size();
                let length = frame_size * 4;
                let mut interleaved = sine(sample_rate, channels as usize, length, 440.0);
                interleaved[frame_size * 2 * channels as usize] = 0.9;
                for path in 0..5 {
                    let mut encoder = VqfEncoder::new(config).unwrap();
                    match path {
                        1 => encoder.set_auto_window_switching(true),
                        2 => encoder.set_force_short_frames(true),
                        3 => encoder.set_force_medium_frames(true),
                        4 => encoder.set_auto_medium(true),
                        _ => {}
                    }
                    let file = encoder.encode_interleaved(&interleaved).unwrap();
                    let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
                    assert_eq!(decoded.sample_count(), length);
                    assert!(decoded
                        .planes
                        .iter()
                        .all(|plane| plane.len() == length && plane.iter().all(|v| v.is_finite())));
                }
            }
        }
    }

    #[test]
    fn window_selector_matches_reference_sequences() {
        let mut selector = WindowSelector::new();
        let sequence: Vec<u8> = [true, true, false, false, false, false]
            .into_iter()
            .map(|flag| selector.next(flag).wtype())
            .collect();
        assert_eq!(sequence, vec![1, 2, 2, 3, 0, 0]);

        // The reference has no hangover; the knob adds short frames on demand.
        let mut selector = WindowSelector::new();
        selector.hangover_limit = 2;
        let sequence: Vec<u8> = [true, false, false, false, false]
            .into_iter()
            .map(|flag| selector.next(flag).wtype())
            .collect();
        assert_eq!(sequence, vec![1, 2, 2, 2, 3]);
    }

    #[test]
    fn auto_window_switching_marks_the_attack() {
        let config = VqfEncoderConfig::new(44_100, 1, 48);
        let mut encoder = VqfEncoder::new(config).unwrap();
        let frame_size = encoder.frame_size();
        let length = frame_size * 12;
        let mut signal = sine(44_100, 1, length, 220.0);
        // Broadband burst at the start of audio block 5.
        let burst_start = 5 * frame_size;
        let mut state = 0x9e37_79b9u32;
        for i in 0..frame_size / 2 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((state >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
            let envelope = (-(i as f32) / (frame_size as f32 * 0.05)).exp();
            signal[burst_start + i] += 0.6 * noise * envelope;
        }
        encoder.set_auto_window_switching(true);
        let file = encoder.encode_interleaved(&signal).unwrap();
        let types = encoder.window_types.clone();
        eprintln!("wtypes: {types:?}");
        // Frame n encodes padded block n - 2.
        let start_frame = 2 + 5;
        assert_eq!(types[start_frame - 1], 1, "expected long-start: {types:?}");
        assert_eq!(types[start_frame], 2, "expected short: {types:?}");
        // The sequence must return to long frames after the transient.
        assert_eq!(
            *types.last().unwrap(),
            0,
            "did not return to long: {types:?}"
        );
        let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
        assert_eq!(decoded.sample_count(), length);
        assert!(decoded.planes[0].iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn flat_lsf_gives_flat_lpc_envelope() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let encoder = VqfEncoder::new(config).unwrap();
        let mode = encoder.decoder.mode_tab();
        let mut lsf = [0.0f32; LSP_COEFS_MAX];
        default_lsf(mode.n_lsp, &mut lsf[..mode.n_lsp]);
        let mut env = vec![0.0f32; encoder.frame_size];
        encoder
            .decoder
            .lpc_envelope(&lsf[..mode.n_lsp], FrameType::Long, &mut env);
        assert!(env.iter().all(|&value| (value - 0.5).abs() < 1e-4));
    }

    #[test]
    fn quantize_main_recovers_codebook_target() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let encoder = VqfEncoder::new(config).unwrap();
        let params = encoder.decoder.bitstream_params();
        let permutation = encoder.decoder.permutation(FrameType::Long);
        let fmode = encoder.decoder.mode_tab().fmode[LONG];

        let mut target = vec![0.0f32; encoder.frame_size];
        let mut position = 0usize;
        for i in 0..params.n_div[LONG] {
            let length = params.length[LONG][usize::from(i >= params.length_change[LONG])];
            let index0 = (i * 7 + 3) % 64;
            let index1 = (i * 11 + 5) % 64;
            for j in 0..length {
                target[permutation[position + j] as usize] =
                    fmode.cb0[index0 * fmode.cb_len_read + j] as f32
                        + fmode.cb1[index1 * fmode.cb_len_read + j] as f32;
            }
            position += length;
        }

        let codebooks = &encoder.codebooks[LONG];
        // Use the exhaustive variant here: this test checks exact codebook
        // reconstruction, not the speed-oriented preselection.
        let codes = quantize_subvectors_preselect(
            &codebooks.plan,
            permutation,
            &codebooks.cb0,
            &codebooks.cb1,
            codebooks.code_len,
            &target,
            None,
            64,
        )
        .unwrap();

        let mut reconstructed = vec![0.0f32; encoder.frame_size];
        let mut position = 0usize;
        for i in 0..params.n_div[LONG] {
            let length = params.length[LONG][usize::from(i >= params.length_change[LONG])];
            let second = usize::from(i >= params.bits_main_spec_change[LONG]);
            let bits0 = params.bits_main_spec[0][LONG][second];
            let bits1 = params.bits_main_spec[1][LONG][second];
            let (code0, code1) = codes[i];
            let (index0, negative0) = if bits0 == 7 {
                ((code0 & 0x3f) as usize, code0 & 0x40 != 0)
            } else {
                (code0 as usize, false)
            };
            let (index1, negative1) = if bits1 == 7 {
                ((code1 & 0x3f) as usize, code1 & 0x40 != 0)
            } else {
                (code1 as usize, false)
            };
            for j in 0..length {
                reconstructed[permutation[position + j] as usize] =
                    if negative0 { -1.0 } else { 1.0 }
                        * fmode.cb0[index0 * fmode.cb_len_read + j] as f32
                        + if negative1 { -1.0 } else { 1.0 }
                            * fmode.cb1[index1 * fmode.cb_len_read + j] as f32;
            }
            position += length;
        }

        assert_eq!(reconstructed, target);
    }

    fn brute_force_codes(
        plan: &[DivisionPlan],
        permutation: &[i16],
        cb0: &[f32],
        cb1: &[f32],
        code_len: usize,
        residual: &[f32],
        weights: Option<&[f32]>,
    ) -> Vec<(u8, u8)> {
        let mut codes = Vec::with_capacity(plan.len());
        for division in plan {
            let length = division.length;
            let mut target = vec![0.0f32; length];
            let mut weight = vec![1.0f32; length];
            for j in 0..length {
                let index = permutation[division.position + j] as usize;
                target[j] = residual[index];
                weight[j] = weights
                    .and_then(|values| values.get(index))
                    .copied()
                    .unwrap_or(1.0)
                    .max(1e-6);
            }

            let mut best_error = f32::MAX;
            let mut best = (0u8, 0u8);
            for index0 in 0..division.count0 {
                let start0 = index0 * code_len;
                if start0 + length > cb0.len() {
                    break;
                }
                for sign0 in 0..division.signs0 {
                    let negative0 = sign0 == 1;
                    for index1 in 0..division.count1 {
                        let start1 = index1 * code_len;
                        if start1 + length > cb1.len() {
                            break;
                        }
                        for sign1 in 0..division.signs1 {
                            let negative1 = sign1 == 1;
                            let mut error = 0.0f32;
                            for j in 0..length {
                                let v0 = if negative0 {
                                    -cb0[start0 + j]
                                } else {
                                    cb0[start0 + j]
                                };
                                let v1 = if negative1 {
                                    -cb1[start1 + j]
                                } else {
                                    cb1[start1 + j]
                                };
                                let diff = target[j] - v0 - v1;
                                error += weight[j] * diff * diff;
                            }
                            if error < best_error {
                                best_error = error;
                                best = (
                                    combine_code(index0, division.bits0 as u32, negative0),
                                    combine_code(index1, division.bits1 as u32, negative1),
                                );
                            }
                        }
                    }
                }
            }
            codes.push(best);
        }
        codes
    }

    #[test]
    fn quantize_subvectors_matches_brute_force() {
        let code_len = 4usize;
        let mut cb0 = vec![0.0f32; 4 * code_len];
        let mut cb1 = vec![0.0f32; 4 * code_len];
        let mut state = 0x1234_5678u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as i32 % 2001 - 1000) as f32 / 64.0
        };
        for value in cb0.iter_mut().chain(cb1.iter_mut()) {
            *value = next();
        }
        let plan = vec![
            DivisionPlan {
                position: 0,
                length: 3,
                bits0: 2,
                bits1: 2,
                count0: 4,
                count1: 4,
                signs0: 1,
                signs1: 1,
            },
            DivisionPlan {
                position: 3,
                length: 4,
                bits0: 2,
                bits1: 2,
                count0: 4,
                count1: 4,
                signs0: 1,
                signs1: 1,
            },
        ];
        let permutation: Vec<i16> = (0..7).map(|value| value as i16).collect();
        let residual: Vec<f32> = (0..7)
            .map(|value| ((value * 7 + 3) as f32).sin() * 2.0)
            .collect();
        let weights: Vec<f32> = (0..7).map(|value| 0.5 + value as f32 * 0.1).collect();

        let got = quantize_subvectors(
            &plan,
            &permutation,
            &cb0,
            &cb1,
            code_len,
            &residual,
            Some(&weights),
        )
        .unwrap();
        let expected = brute_force_codes(
            &plan,
            &permutation,
            &cb0,
            &cb1,
            code_len,
            &residual,
            Some(&weights),
        );
        assert_eq!(got, expected);
    }

    #[test]
    fn round_trip_keeps_the_signal_recognisable() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let mut encoder = VqfEncoder::new(config).unwrap();
        let frame_size = encoder.frame_size();
        let length = frame_size * 8;
        let interleaved = sine(8000, 1, length, 440.0);
        let file = encoder.encode_interleaved(&interleaved).unwrap();
        let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
        assert_eq!(decoded.sample_count(), length);

        let mut dot = 0.0f64;
        let mut expected_energy = 0.0f64;
        let mut decoded_energy = 0.0f64;
        for i in 0..length {
            let expected = interleaved[i] as f64;
            let actual = decoded.planes[0][i] as f64;
            dot += expected * actual;
            expected_energy += expected * expected;
            decoded_energy += actual * actual;
        }
        let correlation = dot / (expected_energy * decoded_energy).sqrt();
        assert!(correlation > 0.95, "correlation was {correlation}");
    }

    #[test]
    fn stereo_tone_round_trip_is_clean() {
        let config = VqfEncoderConfig::new(44_100, 2, 48);
        let mut encoder = VqfEncoder::new(config).unwrap();
        let frame_size = encoder.frame_size();
        let length = frame_size * 4;
        let interleaved = sine(44_100, 2, length, 440.0);
        let file = encoder.encode_interleaved(&interleaved).unwrap();
        let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
        assert_eq!(decoded.sample_count(), length);

        for ch in 0..2 {
            let mut dot = 0.0f64;
            let mut expected_energy = 0.0f64;
            let mut decoded_energy = 0.0f64;
            for i in 0..length {
                let expected = interleaved[i * 2 + ch] as f64;
                let actual = decoded.planes[ch][i] as f64;
                dot += expected * actual;
                expected_energy += expected * expected;
                decoded_energy += actual * actual;
            }
            let correlation = dot / (expected_energy * decoded_energy).sqrt();
            assert!(
                correlation > 0.98,
                "channel {ch}: correlation was {correlation}"
            );
        }
    }

    #[test]
    fn short_frames_round_trip() {
        let config = VqfEncoderConfig::new(44_100, 1, 48);
        let mut encoder = VqfEncoder::new(config).unwrap();
        encoder.set_force_short_frames(true);
        let frame_size = encoder.frame_size();
        let length = frame_size * 12;
        let interleaved = sine(44_100, 1, length, 440.0);
        let file = encoder.encode_interleaved(&interleaved).unwrap();
        let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
        assert_eq!(decoded.sample_count(), length);

        let mut dot = 0.0f64;
        let mut expected_energy = 0.0f64;
        let mut decoded_energy = 0.0f64;
        for i in 0..length {
            let expected = interleaved[i] as f64;
            let actual = decoded.planes[0][i] as f64;
            dot += expected * actual;
            expected_energy += expected * expected;
            decoded_energy += actual * actual;
        }
        let correlation = dot / (expected_energy * decoded_energy).sqrt();
        assert!(correlation > 0.9, "short correlation was {correlation}");
    }

    #[test]
    fn all_window_paths_stay_finite() {
        for &(sample_rate, bit_rate, channels) in &[(8000u32, 8u32, 1u8), (44_100, 48, 2)] {
            let config = VqfEncoderConfig::new(sample_rate, channels, bit_rate);
            let encoder = VqfEncoder::new(config).unwrap();
            let frame_size = encoder.frame_size();
            let length = frame_size * 4;
            let mut interleaved = sine(sample_rate, channels as usize, length, 440.0);
            interleaved[frame_size * 2 * channels as usize] = 0.9;

            for mode in 0..5 {
                let mut encoder = VqfEncoder::new(config).unwrap();
                match mode {
                    1 => encoder.set_auto_window_switching(true),
                    2 => encoder.set_force_short_frames(true),
                    3 => encoder.set_force_medium_frames(true),
                    4 => encoder.set_auto_medium(true),
                    _ => {}
                }
                let file = encoder.encode_interleaved(&interleaved).unwrap();
                let decoded = decode_vqf(std::io::Cursor::new(file)).unwrap();
                assert_eq!(decoded.sample_count(), length);
                assert!(decoded
                    .planes
                    .iter()
                    .all(|plane| plane.len() == length && plane.iter().all(|v| v.is_finite())));
            }
        }
    }

    #[test]
    fn metadata_round_trips() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let mut encoder = VqfEncoder::new(config).unwrap();
        encoder.metadata_mut().insert("title", "encoder test");
        encoder.metadata_mut().insert("AUTH", "twinvq-rs");
        let file = encoder.encode_interleaved(&[0.0; 100]).unwrap();
        let reader = crate::VqfReader::new(std::io::Cursor::new(file)).unwrap();
        assert_eq!(reader.metadata().get("title"), Some("encoder test"));
        assert_eq!(reader.metadata().get("author"), Some("twinvq-rs"));
    }

    #[test]
    fn empty_input_is_a_valid_silent_file() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let file = encode_vqf(config, &[]).unwrap();
        let audio = decode_vqf(std::io::Cursor::new(file)).unwrap();
        assert_eq!(audio.sample_count(), 0);
    }

    #[test]
    fn rejects_inconsistent_interleaved_input() {
        let config = VqfEncoderConfig::new(8000, 2, 8);
        let mut encoder = VqfEncoder::new(config).unwrap();
        assert!(encoder.encode_interleaved(&[0.0; 3]).is_err());
    }

    #[test]
    fn progress_is_monotonic_and_complete() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let mut encoder = VqfEncoder::new(config).unwrap();
        let frame_size = encoder.frame_size();
        let length = frame_size * 3 + 17;
        let samples = sine(8000, 1, length, 440.0);

        let mut events = Vec::new();
        let file = encoder
            .encode_interleaved_with_progress(&samples, |progress| events.push(progress))
            .unwrap();
        assert!(!file.is_empty());
        assert!(!events.is_empty());
        assert_eq!(events.first().unwrap().phase, EncodePhase::Preparing);
        assert_eq!(events.last().unwrap().phase, EncodePhase::Finalizing);
        assert!(events
            .iter()
            .any(|event| event.phase == EncodePhase::Encoding));

        let mut previous_frames = 0usize;
        let mut previous_fraction = 0.0f64;
        for event in &events {
            let fraction = event.fraction();
            assert!(event.frames_done >= previous_frames);
            assert!(fraction >= previous_fraction);
            assert!((0.0..=1.0).contains(&fraction));
            previous_frames = event.frames_done;
            previous_fraction = fraction;
        }

        let blocks = (length + frame_size - 1) / frame_size;
        let last = events.last().unwrap();
        assert_eq!(last.frames_total, blocks + 2);
        assert_eq!(last.frames_done, last.frames_total);
        assert_eq!(last.audio_frames_total, blocks);
        assert_eq!(last.audio_frames_done, blocks);
        assert_eq!(last.input_samples, length as u64);
        assert_eq!(last.samples_done(), length as u64);
        assert_eq!(last.fraction(), 1.0);
        assert_eq!(last.audio_fraction(), 1.0);
    }

    #[test]
    fn progress_callback_does_not_change_output() {
        let config = VqfEncoderConfig::new(44_100, 2, 48);
        let frame_size = VqfEncoder::new(config).unwrap().frame_size();
        let samples = sine(44_100, 2, frame_size * 2 + 5, 440.0);

        let mut plain_encoder = VqfEncoder::new(config).unwrap();
        let plain = plain_encoder.encode_interleaved(&samples).unwrap();

        let mut progress_encoder = VqfEncoder::new(config).unwrap();
        let with_progress = progress_encoder
            .encode_interleaved_with_progress(&samples, |_| {})
            .unwrap();
        assert_eq!(plain, with_progress);
    }

    #[test]
    fn empty_input_reports_complete_progress() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let mut encoder = VqfEncoder::new(config).unwrap();
        let mut last = None;
        let file = encoder
            .encode_interleaved_with_progress(&[], |progress| last = Some(progress))
            .unwrap();
        assert!(!file.is_empty());
        let last = last.unwrap();
        assert_eq!(last.frames_total, 2);
        assert_eq!(last.frames_done, 2);
        assert_eq!(last.audio_frames_total, 0);
        assert_eq!(last.audio_frames_done, 0);
        assert_eq!(last.samples_done(), 0);
        assert_eq!(last.fraction(), 1.0);
        assert_eq!(last.audio_fraction(), 1.0);
    }

    #[test]
    fn planar_and_writer_variants_report_progress() {
        let config = VqfEncoderConfig::new(8000, 1, 8);
        let samples = sine(8000, 1, 1000, 440.0);

        let mut plain_encoder = VqfEncoder::new(config).unwrap();
        let plain = plain_encoder.encode_interleaved(&samples).unwrap();

        let mut planar_events = 0usize;
        let mut planar_encoder = VqfEncoder::new(config).unwrap();
        let planar = planar_encoder
            .encode_planar_with_progress(&[&samples], |_| planar_events += 1)
            .unwrap();
        assert!(planar_events >= 2);
        assert_eq!(planar, plain);

        let mut writer_events = 0usize;
        let mut output = Vec::new();
        let mut writer_encoder = VqfEncoder::new(config).unwrap();
        writer_encoder
            .encode_interleaved_to_with_progress(&samples, &mut output, |_| writer_events += 1)
            .unwrap();
        assert!(writer_events >= 2);
        assert_eq!(output, plain);
    }
}
