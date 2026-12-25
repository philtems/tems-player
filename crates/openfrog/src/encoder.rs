#![forbid(unsafe_code)]
use std::ffi::c_void;

use crate::error::{Error, Result};
use crate::bridge;
use crate::format::{AudioFormat, ChannelConfig, SampleType};
use crate::model::AdaptiveModel;
use crate::preset::{CompressionPreset, Filter2Profile, PresetProfile};
use crate::progress::{EncodeStage, EncodeState, EncodeStatus};
use crate::range::{floor_log2, RangeEncoder};

/// Configuration for the encoder.
#[derive(Clone, Debug)]
pub struct EncoderConfig {
    /// Number of sample points between progress callbacks.
    pub report_interval: u64,
    /// Encoder identifier stored in the main and COMP block headers.
    pub encoder_id: u16,
    /// Value stored in the optional minDecoderVersion field; decoder version is 4500 + this value.
    pub min_decoder_version_offset: u16,
    /// Compression preset controlling the predictor profile and the mode
    /// identifier stored in the OFR header.
    pub preset: CompressionPreset,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            report_interval: 1024,
            encoder_id: 0x2582, // version 5.100, Linux/x64 build system id 2
            min_decoder_version_offset: 100,
            preset: CompressionPreset::default(),
        }
    }
}

impl EncoderConfig {
    pub fn with_preset(preset: CompressionPreset) -> Self {
        Self {
            preset,
            ..Self::default()
        }
    }
}

/// Low-level encoder that can also expose its progress/status between calls.
pub struct Encoder {
    format: AudioFormat,
    config: EncoderConfig,
    head: Vec<u8>,
    tail: Vec<u8>,
    status: EncodeStatus,
    last_output: Option<Vec<u8>>,
}

impl Encoder {
    pub fn new(format: AudioFormat) -> Self {
        Self::with_config(format, EncoderConfig::default())
    }

    pub fn with_config(format: AudioFormat, config: EncoderConfig) -> Self {
        Self {
            format,
            config,
            head: Vec::new(),
            tail: Vec::new(),
            status: EncodeStatus::new(0, format.channels),
            last_output: None,
        }
    }

    /// Create an encoder using a compression preset with defaults for the
    /// remaining configuration fields.
    pub fn with_preset(format: AudioFormat, preset: CompressionPreset) -> Self {
        Self::with_config(format, EncoderConfig::with_preset(preset))
    }

    /// Select the compression preset used by subsequent [`Encoder::encode`] calls.
    pub fn set_preset(&mut self, preset: CompressionPreset) {
        self.config.preset = preset;
    }

    pub fn preset(&self) -> CompressionPreset {
        self.config.preset
    }

    pub fn set_header(&mut self, header: impl Into<Vec<u8>>) {
        self.head = header.into();
    }

    pub fn set_tail(&mut self, tail: impl Into<Vec<u8>>) {
        self.tail = tail.into();
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn config(&self) -> &EncoderConfig {
        &self.config
    }

    pub fn status(&self) -> &EncodeStatus {
        &self.status
    }

    pub fn progress(&self) -> &EncodeStatus {
        &self.status
    }

    pub fn last_output(&self) -> Option<&[u8]> {
        self.last_output.as_deref()
    }

    pub fn encode<F: FnMut(&EncodeStatus)>(
        &mut self,
        pcm: &[u8],
        mut callback: F,
    ) -> Result<Vec<u8>> {
        match self.encode_impl(pcm, &mut callback) {
            Ok(output) => Ok(output),
            Err(err) => {
                self.status.state = EncodeState::Failed;
                self.status.stage = EncodeStage::Failed;
                callback(&self.status);
                Err(err)
            }
        }
    }

    fn encode_impl<F: FnMut(&EncodeStatus)>(
        &mut self,
        pcm: &[u8],
        callback: &mut F,
    ) -> Result<Vec<u8>> {
        let channels = self.format.channels as usize;
        let frame_bytes = self.format.frame_bytes();
        if frame_bytes == 0 || pcm.len() % frame_bytes != 0 {
            return Err(Error::InvalidData(format!(
                "PCM length {} is not a multiple of frame size {}",
                pcm.len(),
                frame_bytes
            )));
        }
        let frames = (pcm.len() / frame_bytes) as u64;
        let total_samples = frames
            .checked_mul(channels as u64)
            .ok_or_else(|| Error::InvalidData("too many samples".into()))?;
        if total_samples > 0xFFFF_FFFF {
            return Err(Error::Unsupported(
                "a single OptimFROG COMP block supports at most 2^32-1 samples".into(),
            ));
        }

        self.status = EncodeStatus::new(frames, self.format.channels);
        self.status.state = EncodeState::Running;
        self.status.stage = EncodeStage::Preparing;
        callback(&self.status);

        let bits = self.format.bits_per_sample();
        // For formats narrower than 32 bits, shift the internal filter domain
        // to [0, 2^bits-1] and compensate with the output-mode-1 offset. This
        // makes the internal filter bounds span one extra bit, so every
        // possible sample-to-prediction residual fits in the residual coder.
        // For 32-bit samples the filter domain is already the full int32 range.
        let (field_min, field_max, scale, offset, internal_min, internal_max, flag_bit) = if bits < 32 {
            let half = 1i32 << (bits - 1);
            (
                -half,
                half - 1,
                1i32,
                -half,
                0i32,
                (1i32 << bits) - 1,
                1u64,
            )
        } else {
            (i32::MIN, i32::MAX, 1i32, 0i32, i32::MIN, i32::MAX, 0u64)
        };
        let bit_width = bit_length_abs(internal_min, internal_max);
        let shift = 32 - bit_width;

        let mut range = RangeEncoder::new();
        // Output mode 1 parameters. Flag bit 0 means scale=1, offset=0;
        // flag bit 1 is followed by explicit signed scale and offset values.
        for _ in 0..channels {
            range.encode_signed_bits(field_min as i64, bits);
            range.encode_signed_bits(field_max as i64, bits);
            range.encode_uniform(flag_bit, 2);
            if flag_bit == 1 {
                range.encode_signed_bits(scale as i64, bits);
                range.encode_signed_bits(offset as i64, bits);
            }
        }

        let profile = self.config.preset.profile();
        let filter_type = self.config.preset.filter_type();
        let filter2_profile = self.config.preset.filter2_profile();
        let mut filter3_state = None;
        match filter_type {
            1 => encode_filter1_params(profile, &mut range)?,
            2 => encode_filter2_params(filter2_profile, channels, &mut range)?,
            3 => {
                encode_filter1_params(profile, &mut range)?;
                encode_filter2_params(filter2_profile, channels, &mut range)?;
                let (patterns, first_len, stride) = select_filter3_patterns(
                    self.format,
                    pcm,
                    profile,
                    filter2_profile,
                    internal_min,
                    internal_max,
                    bit_width,
                    frames,
                )?;
                encode_filter3_pattern_stream(&patterns, channels, &mut range);
                filter3_state = Some((patterns, first_len, stride));
            }
            other => {
                return Err(Error::Encode(format!(
                    "unsupported filter type {other}"
                )))
            }
        }

        let reader_type = self.config.preset.reader_type();
        let mut residuals =
            ResidualEncoder::new(channels, bit_width, reader_type, &mut range)?;
        let mut predictor = Predictor::new(
            self.format,
            filter_type,
            profile,
            filter2_profile,
            internal_min,
            internal_max,
            bit_width,
            filter3_state,
        )?;

        self.status.stage = EncodeStage::Encoding;
        let mut processed_points = 0u64;
        let mut src = pcm;
        for point in 0..frames {
            let mut samples = [0i32; 2];
            for (ch, slot) in samples.iter_mut().take(channels).enumerate() {
                *slot = read_sample(&mut src, self.format.sample_type);
                let sample_internal = if bits < 32 {
                    slot.wrapping_sub(offset)
                } else {
                    *slot
                };
                let predicted = predictor.predict(ch);
                let clamped = predicted.clamp(internal_min, internal_max);
                let residual = sample_internal.wrapping_sub(clamped);
                residuals.encode(ch, residual, &mut range)?;

                let shift_amount = shift;
                let reconstructed = if shift_amount == 0 {
                    sample_internal
                } else {
                    (residual.wrapping_add(clamped))
                        .wrapping_shl(shift_amount)
                        .wrapping_shr(shift_amount)
                };
                // Use the reconstructed sample for predictor state, as the decoder does.
                predictor.update(ch, reconstructed as f64);
            }
            predictor.end_frame();
            processed_points += 1;
            if processed_points % self.config.report_interval.max(1) == 0 || processed_points == frames {
                self.status.update(processed_points);
                callback(&self.status);
            }
            let _ = point;
        }
        self.status.update(frames);

        self.status.stage = EncodeStage::Finalizing;
        callback(&self.status);

        let stream = range.finish();
        let ofr = build_file(
            self.format,
            &self.config,
            frames,
            &self.head,
            &self.tail,
            &stream,
        )?;
        self.status.bytes_written = ofr.len() as u64;
        self.status.state = EncodeState::Completed;
        self.status.stage = EncodeStage::Completed;
        self.status.fraction = 1.0;
        self.status.percent = 100.0;
        self.status.processed_points = frames;
        self.status.processed_samples = total_samples;
        callback(&self.status);
        self.last_output = Some(ofr.clone());
        Ok(ofr)
    }

    pub fn encode_pcm(&mut self, pcm: &[u8]) -> Result<Vec<u8>> {
        self.encode(pcm, |_| {})
    }
}

struct Filter1Predictor {
    ptr: *mut c_void,
    channels: usize,
}

impl Filter1Predictor {
    fn new(channels: usize, profile: PresetProfile) -> Result<Self> {
        let ptr = bridge::ofr_pred_alloc(channels as i32);
        if ptr.is_null() {
            return Err(Error::Encode("out of memory allocating predictor".into()));
        }
        let p = Self { ptr, channels };
        let alpha = (profile.p1 as f64 - 1.0) / profile.p1 as f64;
        if channels == 1 {
            bridge::ofr_pred_init_mono(
                p.ptr,
                profile.p3 as i32,
                profile.p2 as i32,
                alpha,
            );
        } else {
            bridge::ofr_pred_init_stereo(
                p.ptr,
                profile.p3 as i32,
                profile.p3.saturating_sub(profile.p4) as i32,
                profile.p2 as i32,
                alpha,
            );
        }
        Ok(p)
    }

    fn predict(&mut self, channel: usize) -> i32 {
        if self.channels == 1 {
            bridge::ofr_pred_predict_mono(self.ptr)
        } else if channel == 0 {
            bridge::ofr_pred_predict_left(self.ptr)
        } else {
            bridge::ofr_pred_predict_right(self.ptr)
        }
    }

    fn update(&mut self, channel: usize, sample: f64) {
        if self.channels == 1 {
            bridge::ofr_pred_update_mono(self.ptr, sample);
        } else if channel == 0 {
            bridge::ofr_pred_update_left(self.ptr, sample);
        } else {
            bridge::ofr_pred_update_right(self.ptr, sample);
        }
    }
}

impl Drop for Filter1Predictor {
    fn drop(&mut self) {
        bridge::ofr_pred_free(self.ptr);
    }
}

struct Filter2Predictor {
    ptr: *mut c_void,
    channels: usize,
}

impl Filter2Predictor {
    fn new(
        channels: usize,
        profile: Filter2Profile,
        internal_min: i32,
        internal_max: i32,
        bit_width: u32,
    ) -> Result<Self> {
        if profile.stages == 0 || profile.stages > 8 {
            return Err(Error::Encode(format!(
                "invalid filter 2 stage count {}",
                profile.stages
            )));
        }
        if profile.orders1.len() < profile.stages
            || (channels == 2 && profile.orders2.len() < profile.stages)
        {
            return Err(Error::Encode("filter 2 order table is too short".into()));
        }
        let rates = if channels == 1 {
            profile.rates_mono
        } else {
            profile.rates_stereo
        };
        if rates.len() < profile.stages {
            return Err(Error::Encode("filter 2 rate table is too short".into()));
        }
        let ptr = bridge::ofr_filter2_alloc(channels as i32);
        if ptr.is_null() {
            return Err(Error::Encode(
                "out of memory allocating filter 2 predictor".into(),
            ));
        }
        let p = Self { ptr, channels };
        let p3val = 1i32 << profile.p3_shift;
        if channels == 1 {
            bridge::ofr_filter2_init_mono(
                p.ptr,
                internal_min,
                internal_max,
                bit_width as i32,
                profile.stages as i32,
                profile.base_rate,
                profile.p1,
                p3val,
                profile.p4_value,
                profile.orders1.as_ptr(),
                rates.as_ptr(),
            );
        } else {
            bridge::ofr_filter2_init_stereo(
                p.ptr,
                internal_min,
                internal_max,
                bit_width as i32,
                profile.stages as i32,
                profile.base_rate,
                profile.p1,
                p3val,
                profile.p4_value,
                profile.orders1.as_ptr(),
                profile.orders2.as_ptr(),
                rates.as_ptr(),
            );
        }
        Ok(p)
    }

    fn predict(&mut self, channel: usize) -> i32 {
        if self.channels == 1 {
            bridge::ofr_filter2_predict_mono(self.ptr)
        } else if channel == 0 {
            bridge::ofr_filter2_predict_left(self.ptr)
        } else {
            bridge::ofr_filter2_predict_right(self.ptr)
        }
    }

    fn update(&mut self, channel: usize, sample: f64) {
        if self.channels == 1 {
            bridge::ofr_filter2_update_mono(self.ptr, sample);
        } else if channel == 0 {
            bridge::ofr_filter2_update_left(self.ptr, sample);
        } else {
            bridge::ofr_filter2_update_right(self.ptr, sample);
        }
    }
}

impl Drop for Filter2Predictor {
    fn drop(&mut self) {
        bridge::ofr_filter2_free(self.ptr);
    }
}

struct Filter3Predictor {
    channels: usize,
    primary: Filter1Predictor,
    secondary: Filter2Predictor,
    patterns: [Vec<u8>; 2],
    stride: u64,
    countdown: u64,
    next_window: usize,
    current: [u8; 2],
}

impl Filter3Predictor {
    fn new(
        channels: usize,
        profile: PresetProfile,
        filter2_profile: Filter2Profile,
        internal_min: i32,
        internal_max: i32,
        bit_width: u32,
        patterns: [Vec<u8>; 2],
        first_len: u64,
        stride: u64,
    ) -> Result<Self> {
        let primary = Filter1Predictor::new(channels, profile)?;
        let secondary = Filter2Predictor::new(
            channels,
            filter2_profile,
            internal_min,
            internal_max,
            bit_width,
        )?;
        let current = [
            patterns[0].first().copied().unwrap_or(0),
            if channels == 2 {
                patterns[1].first().copied().unwrap_or(0)
            } else {
                0
            },
        ];
        Ok(Self {
            channels,
            primary,
            secondary,
            patterns,
            stride,
            countdown: first_len,
            next_window: 1,
            current,
        })
    }

    fn predict(&mut self, channel: usize) -> i32 {
        // The secondary predictor advances on every sample, even when the
        // primary predictor is selected for the residual.
        let secondary = self.secondary.predict(channel);
        let primary = self.primary.predict(channel);
        if self.current[channel] == 0 {
            primary
        } else {
            secondary
        }
    }

    fn update(&mut self, channel: usize, sample: f64) {
        self.primary.update(channel, sample);
        self.secondary.update(channel, sample);
    }

    fn end_frame(&mut self) {
        if self.countdown == 1 {
            let idx = self.next_window;
            self.next_window += 1;
            for ch in 0..self.channels {
                self.current[ch] = self.patterns[ch].get(idx).copied().unwrap_or(0);
            }
            self.countdown = self.stride;
        } else {
            self.countdown -= 1;
        }
    }
}

enum Predictor {
    Filter1(Filter1Predictor),
    Filter2(Filter2Predictor),
    Filter3(Filter3Predictor),
}

impl Predictor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        format: AudioFormat,
        filter_type: u8,
        profile: PresetProfile,
        filter2_profile: Filter2Profile,
        internal_min: i32,
        internal_max: i32,
        bit_width: u32,
        filter3_state: Option<([Vec<u8>; 2], u64, u64)>,
    ) -> Result<Self> {
        let channels = format.channels as usize;
        match filter_type {
            1 => Ok(Self::Filter1(Filter1Predictor::new(channels, profile)?)),
            2 => Ok(Self::Filter2(Filter2Predictor::new(
                channels,
                filter2_profile,
                internal_min,
                internal_max,
                bit_width,
            )?)),
            3 => {
                let (patterns, first_len, stride) = filter3_state.ok_or_else(|| {
                    Error::Encode("missing filter 3 selection pattern".into())
                })?;
                Ok(Self::Filter3(Filter3Predictor::new(
                    channels,
                    profile,
                    filter2_profile,
                    internal_min,
                    internal_max,
                    bit_width,
                    patterns,
                    first_len,
                    stride,
                )?))
            }
            other => Err(Error::Encode(format!(
                "unsupported filter type {other}"
            ))),
        }
    }

    fn predict(&mut self, channel: usize) -> i32 {
        match self {
            Self::Filter1(p) => p.predict(channel),
            Self::Filter2(p) => p.predict(channel),
            Self::Filter3(p) => p.predict(channel),
        }
    }

    fn update(&mut self, channel: usize, sample: f64) {
        match self {
            Self::Filter1(p) => p.update(channel, sample),
            Self::Filter2(p) => p.update(channel, sample),
            Self::Filter3(p) => p.update(channel, sample),
        }
    }

    fn end_frame(&mut self) {
        if let Self::Filter3(p) = self {
            p.end_frame();
        }
    }
}

const P2_TABLE: [u32; 7] = [32, 64, 128, 256, 512, 1024, 2048];
const P3_TABLE: [u32; 12] = [12, 24, 36, 48, 64, 96, 128, 192, 256, 32, 64, 128];
const P4_TABLE: [u32; 9] = [4, 8, 12, 16, 20, 32, 40, 64, 80];

fn p2_index(p2: u32) -> Result<usize> {
    P2_TABLE
        .iter()
        .position(|&v| v == p2)
        .ok_or_else(|| Error::Encode(format!("unsupported predictor p2 value: {p2}")))
}

fn p3p4_index(p3: u32, p4: u32) -> Result<usize> {
    (0..P4_TABLE.len())
        .find(|&i| P3_TABLE.get(i) == Some(&p3) && P4_TABLE[i] == p4)
        .ok_or_else(|| Error::Encode(format!("unsupported predictor p3/p4 pair: {p3}/{p4}")))
}

fn encode_filter1_params(profile: PresetProfile, range: &mut RangeEncoder) -> Result<()> {
    range.encode_uniform((profile.p1 - 2) as u64, 4096);
    range.encode_uniform(p2_index(profile.p2)? as u64, 8);
    range.encode_uniform(p3p4_index(profile.p3, profile.p4)? as u64, 32);
    Ok(())
}

const F2_ORDER1_TABLE: [i32; 8] = [512, 256, 128, 64, 1, 1, 1, 1];
const F2_ORDER2_TABLE: [i32; 4] = [128, 64, 32, 16];

fn encode_filter2_params(
    profile: Filter2Profile,
    channels: usize,
    range: &mut RangeEncoder,
) -> Result<()> {
    range.encode_uniform((profile.stages - 1) as u64, 8);
    if profile.base_rate == 1024 {
        range.encode_uniform(0, 2);
    } else {
        range.encode_uniform(1, 2);
        range.encode_uniform(profile.base_rate as u64, 1024);
    }
    range.encode_uniform((profile.p1 - 2) as u64, 4096);
    range.encode_uniform(profile.p3_shift as u64, 8);
    if profile.p4_value == 64 {
        range.encode_uniform(0, 2);
    } else {
        return Err(Error::Encode(format!(
            "unsupported filter 2 p4 value {}",
            profile.p4_value
        )));
    }
    let rates = if channels == 1 {
        profile.rates_mono
    } else {
        profile.rates_stereo
    };
    for i in 0..profile.stages {
        let symbol = F2_ORDER1_TABLE
            .iter()
            .enumerate()
            .position(|(idx, &v)| {
                v == profile.orders1[i]
                    && (channels == 1
                        || F2_ORDER2_TABLE.get(idx).copied() == Some(profile.orders2[i]))
            })
            .ok_or_else(|| {
                Error::Encode(format!(
                    "unsupported filter 2 stage order pair {}/{}",
                    profile.orders1[i],
                    profile.orders2.get(i).copied().unwrap_or(-1)
                ))
            })?;
        range.encode_uniform(symbol as u64, 32);
        range.encode_uniform(rates[i] as u64, 1024);
    }
    Ok(())
}

fn filter3_pattern_count(
    profile: PresetProfile,
    channels: usize,
    frames: u64,
) -> (u64, u64, usize) {
    let first_len = if channels == 1 {
        (profile.p3 as u64 + 1).min(frames)
    } else {
        (profile.p3 as u64 + 1)
            .saturating_sub(profile.p4 as u64)
            .min(frames)
    };
    let stride = profile.p2.max(1) as u64;
    let extra = if frames <= first_len {
        0
    } else {
        (frames - first_len + stride - 1) / stride
    };
    (first_len, stride, 1 + extra as usize)
}

fn select_filter3_patterns(
    format: AudioFormat,
    pcm: &[u8],
    profile: PresetProfile,
    filter2_profile: Filter2Profile,
    internal_min: i32,
    internal_max: i32,
    bit_width: u32,
    frames: u64,
) -> Result<([Vec<u8>; 2], u64, u64)> {
    let channels = format.channels as usize;
    let (first_len, stride, count) = filter3_pattern_count(profile, channels, frames);
    let mut patterns = [
        vec![0u8; count],
        if channels == 2 { vec![0u8; count] } else { Vec::new() },
    ];
    if frames == 0 || count == 0 {
        return Ok((patterns, first_len, stride));
    }

    // Both predictors are updated with the original (losslessly
    // reconstructed) samples, so their trajectories are independent of the
    // selection bits. Evaluate both over the block and pick the cheaper
    // predictor independently for each window and channel.
    let mut primary = Filter1Predictor::new(channels, profile)?;
    let mut secondary = Filter2Predictor::new(
        channels,
        filter2_profile,
        internal_min,
        internal_max,
        bit_width,
    )?;
    let mut cost_primary = [
        vec![0u64; count],
        if channels == 2 { vec![0u64; count] } else { Vec::new() },
    ];
    let mut cost_secondary = [
        vec![0u64; count],
        if channels == 2 { vec![0u64; count] } else { Vec::new() },
    ];

    let bits = format.bits_per_sample();
    let offset = if bits < 32 {
        -(1i32 << (bits - 1))
    } else {
        0
    };
    let mut src = pcm;
    let mut window = 0usize;
    let mut countdown = first_len;
    for frame in 0..frames {
        for ch in 0..channels {
            let raw = read_sample(&mut src, format.sample_type);
            let sample = if bits < 32 {
                raw.wrapping_sub(offset)
            } else {
                raw
            };
            let pred_primary = primary.predict(ch).clamp(internal_min, internal_max);
            let pred_secondary = secondary.predict(ch).clamp(internal_min, internal_max);
            let residual_primary = sample.wrapping_sub(pred_primary);
            let residual_secondary = sample.wrapping_sub(pred_secondary);
            cost_primary[ch][window] += residual_bit_cost(residual_primary);
            cost_secondary[ch][window] += residual_bit_cost(residual_secondary);
            let update = sample as f64;
            primary.update(ch, update);
            secondary.update(ch, update);
        }
        if frame + 1 < frames {
            if countdown == 1 {
                window += 1;
                countdown = stride;
            } else {
                countdown -= 1;
            }
        }
    }

    for ch in 0..channels {
        for w in 0..count {
            if cost_secondary[ch][w] < cost_primary[ch][w] {
                patterns[ch][w] = 1;
            }
        }
    }
    Ok((patterns, first_len, stride))
}

fn residual_bit_cost(residual: i32) -> u64 {
    let magnitude = ((residual.wrapping_shl(1)) ^ (residual >> 31)) as u32;
    if magnitude == 0 {
        0
    } else {
        (32 - magnitude.leading_zeros()) as u64
    }
}

fn encode_filter3_pattern_stream(
    patterns: &[Vec<u8>; 2],
    channels: usize,
    range: &mut RangeEncoder,
) {
    let count_left = patterns[0].len();
    let count_right = if channels == 2 { patterns[1].len() } else { 0 };
    let count = count_left.max(count_right);

    // Two adaptive binary models per channel; after the first symbol, the
    // model is selected by the previous bit of that channel.
    let mut models_left = [AdaptiveModel::new(2, 0x8000), AdaptiveModel::new(2, 0x8000)];
    let mut models_right = [AdaptiveModel::new(2, 0x8000), AdaptiveModel::new(2, 0x8000)];
    let mut prev_left = 0usize;
    let mut prev_right = 0usize;
    for i in 0..count {
        let left = *patterns[0].get(i).unwrap_or(&0) as usize;
        let model_left = if i == 0 { 0 } else { prev_left };
        models_left[model_left].encode(left, range);
        prev_left = left;
        if channels == 2 {
            let right = *patterns[1].get(i).unwrap_or(&0) as usize;
            let model_right = if i == 0 { 0 } else { prev_right };
            models_right[model_right].encode(right, range);
            prev_right = right;
        }
    }
}

enum ResidualKind {
    Reader1 {
        models: Vec<AdaptiveModel>,
        avg: Vec<f64>,
    },
    Reader2 {
        model: AdaptiveModel,
        avg: Vec<f64>,
    },
}

struct ResidualEncoder {
    channels: usize,
    kind: ResidualKind,
    p: f64,
    q: f64,
    bit_depth: u32,
}

impl ResidualEncoder {
    fn new(
        channels: usize,
        bit_depth: u32,
        reader_type: u8,
        range: &mut RangeEncoder,
    ) -> Result<Self> {
        // Initial probability parameter shared by reader 1 and reader 2:
        // 0 => v16 = 2, p = 1/2 and q = 1/2.
        range.encode_uniform(0, 4096);
        let kind = match reader_type {
            1 => {
                let alphabet = if bit_depth <= 3 {
                    1usize << bit_depth
                } else {
                    (8 * bit_depth - 16) as usize
                };
                let model = AdaptiveModel::new(alphabet, 0x8000);
                let models = vec![model; (2 * bit_depth) as usize];
                ResidualKind::Reader1 {
                    models,
                    avg: vec![1.0; channels],
                }
            }
            2 => ResidualKind::Reader2 {
                model: AdaptiveModel::new(32, 0x8000),
                avg: vec![0.0; channels],
            },
            other => {
                return Err(Error::Encode(format!(
                    "unsupported residual reader type {other}"
                )))
            }
        };
        Ok(Self {
            channels,
            kind,
            p: 0.5,
            q: 0.5,
            bit_depth,
        })
    }

    fn encode(&mut self, channel: usize, residual: i32, range: &mut RangeEncoder) -> Result<()> {
        // Zig-zag mapping shared by the decoder readers:
        // m = 2*r for r >= 0, m = -2*r - 1 for r < 0.
        let m = ((residual.wrapping_shl(1)) ^ (residual >> 31)) as u32;
        let p = self.p;
        let q = self.q;
        let bit_depth = self.bit_depth;
        match &mut self.kind {
            ResidualKind::Reader1 { models, avg } => {
                let exponent = ((avg[channel].to_bits() >> 52) as i32) - 1023;
                if exponent < 0 || exponent as usize >= models.len() {
                    return Err(Error::Encode(format!(
                        "reader 1 model index out of range: {exponent}"
                    )));
                }

                let (symbol, extra, extra_bits) = if m <= 7 {
                    (m as usize, 0u64, 0u32)
                } else {
                    // Values >= 8 are split by their base-2 exponent:
                    // the top three mantissa bits select a symbol, and the
                    // remaining lower bits are sent raw.
                    let k = floor_log2(m as u64);
                    let extra_bits = k - 3;
                    let offset = (m - (1u32 << k)) as u64;
                    let high = (offset >> extra_bits) as usize;
                    let low = offset & ((1u64 << extra_bits) - 1);
                    (8 + (extra_bits as usize) * 8 + high, low, extra_bits)
                };

                models[exponent as usize].encode(symbol, range);
                if extra_bits > 0 {
                    range.encode_bits(extra, extra_bits);
                }
                let magnitude = m as f64;
                avg[channel] = avg[channel] * p + magnitude * magnitude * q + q;
            }
            ResidualKind::Reader2 { model, avg } => {
                let average_bits = avg[channel] as u64 as u32;
                let scale = (average_bits >> 2).wrapping_add(1);
                if scale <= 0x4000 {
                    let base = 31u64 * scale as u64;
                    if (m as u64) < base {
                        let s = ((m as u64) / scale as u64) as usize;
                        let rem = (m as u64) % scale as u64;
                        model.encode(s, range);
                        range.encode_uniform(rem, scale as u64);
                    } else {
                        model.encode(31, range);
                        Self::encode_escape(m, base, bit_depth, range)?;
                    }
                } else {
                    let l = floor_log2(scale as u64);
                    // The reference decoder forms the base with 32-bit arithmetic;
                    // for very large scales the shift wraps modulo 2^32.
                    let base = ((31u64 << l) as u32) as u64;
                    if (m as u64) < base {
                        let s = ((m as u64) >> l) as usize;
                        let low = (m as u64) & ((1u64 << l) - 1);
                        model.encode(s, range);
                        range.encode_bits(low, l);
                    } else {
                        model.encode(31, range);
                        Self::encode_escape(m, base, bit_depth, range)?;
                    }
                }
                let magnitude = m as f64;
                avg[channel] = avg[channel] * p + magnitude * q;
            }
        }
        let _ = self.channels;
        Ok(())
    }

    fn encode_escape(
        m: u32,
        base: u64,
        bit_depth: u32,
        range: &mut RangeEncoder,
    ) -> Result<()> {
        let bit_depth = bit_depth as u64;
        let lb = floor_log2(base) as u64;
        if bit_depth <= lb {
            return Err(Error::Encode(
                "residual magnitude bit depth exceeds stream bit depth".into(),
            ));
        }
        let bl = floor_log2(m as u64) as u64;
        if bl < lb || bl >= bit_depth {
            return Err(Error::Encode(format!(
                "cannot encode escaped residual magnitude {m} (base {base}, bit_length {bl}, bit_depth {bit_depth})"
            )));
        }
        let q = bl - lb;
        range.encode_uniform(q, bit_depth - lb);
        let low = (m as u64) - (1u64 << bl);
        range.encode_bits(low, bl as u32);
        Ok(())
    }
}

fn read_sample(src: &mut &[u8], sample_type: SampleType) -> i32 {
    match sample_type {
        SampleType::Uint8 => {
            let v = src[0] as i32 - 128;
            *src = &src[1..];
            v
        }
        SampleType::Sint8 => {
            let v = src[0] as i8 as i32;
            *src = &src[1..];
            v
        }
        SampleType::Uint16 => {
            let v = u16::from_le_bytes([src[0], src[1]]) as i32 - 32768;
            *src = &src[2..];
            v
        }
        SampleType::Sint16 => {
            let v = i16::from_le_bytes([src[0], src[1]]) as i32;
            *src = &src[2..];
            v
        }
        SampleType::Uint24 => {
            let raw = src[0] as u32 | ((src[1] as u32) << 8) | ((src[2] as u32) << 16);
            *src = &src[3..];
            raw as i32 - 0x80_0000
        }
        SampleType::Sint24 => {
            let raw = src[0] as u32 | ((src[1] as u32) << 8) | ((src[2] as u32) << 16);
            let v = ((raw << 8) as i32) >> 8;
            *src = &src[3..];
            v
        }
        SampleType::Uint32 => {
            let raw = u32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            *src = &src[4..];
            (raw.wrapping_sub(0x8000_0000)) as i32
        }
        SampleType::Sint32 => {
            let v = i32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            *src = &src[4..];
            v
        }
        SampleType::Float32_1 | SampleType::Float32_16 | SampleType::Float32_24 => {
            unreachable!("float input rejected by AudioFormat::new")
        }
    }
}

/// Mirrors sub_1D110 from the decoder: number of bits needed for the
/// magnitude of a signed interval.
pub(crate) fn bit_length_abs(a1: i32, a2: i32) -> u32 {
    let mut v2 = ((a1 >> 31) ^ a1) as u32;
    let v3 = ((a2 >> 31) ^ a2) as u32;
    let mut result = 1u32;
    if (v2 | v3) != 0 {
        if v2 < v3 {
            v2 = v3;
        }
        let mut bits = 0u32;
        if v2 > 0xFFFF {
            v2 >>= 16;
            bits = 16;
        }
        if v2 > 0xFF {
            v2 >>= 8;
            bits += 8;
        }
        if v2 > 0xF {
            v2 >>= 4;
            bits += 4;
        }
        if v2 > 3 {
            v2 >>= 2;
            bits += 2;
        }
        result = (bits as i64 - ((v2 < 2) as i64 - 1) + 2) as u32;
    }
    result
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_block(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

fn build_file(
    format: AudioFormat,
    config: &EncoderConfig,
    frames: u64,
    head: &[u8],
    tail: &[u8],
    stream: &[u8],
) -> Result<Vec<u8>> {
    if stream.is_empty() || stream[0] != 0 {
        return Err(Error::Encode("unexpected range coder stream header".into()));
    }
    let total_samples = frames
        .checked_mul(format.channels as u64)
        .ok_or_else(|| Error::InvalidData("too many samples".into()))?;
    if total_samples > 0xFFFF_FFFF {
        return Err(Error::Unsupported("file has too many samples".into()));
    }

    let mut out = Vec::new();

    // Main block.
    let mut main_data = Vec::with_capacity(17);
    let ts = total_samples;
    main_data.extend_from_slice(&[(ts & 0xFF) as u8, ((ts >> 8) & 0xFF) as u8, ((ts >> 16) & 0xFF) as u8, ((ts >> 24) & 0xFF) as u8, ((ts >> 32) & 0xFF) as u8, ((ts >> 40) & 0xFF) as u8]);
    main_data.push(format.sample_type.code());
    main_data.push(ChannelConfig::from_channels(format.channels)?.code());
    main_data.extend_from_slice(&format.sample_rate.to_le_bytes());
    main_data.extend_from_slice(&config.encoder_id.to_le_bytes());
    main_data.push(config.preset.compression_byte());
    main_data.extend_from_slice(&config.min_decoder_version_offset.to_le_bytes());
    push_block(&mut out, b"OFR ", &main_data);

    // Header block.
    push_block(&mut out, b"HEAD", head);

    // COMP block.
    let mut comp_after_crc = Vec::new();
    comp_after_crc.extend_from_slice(&(total_samples as u32).to_le_bytes());
    comp_after_crc.push(format.sample_type.code());
    comp_after_crc.push(ChannelConfig::from_channels(format.channels)?.code());
    let packed: u16 = ((config.preset.reader_type() as u16) << 11)
        | ((config.preset.filter_type() as u16) << 6)
        | 1u16; // simple output mode 1
    comp_after_crc.extend_from_slice(&packed.to_le_bytes());
    // Encoder ID low byte is consumed by the block parser, the high byte is the
    // range stream's ignored guard/version byte.
    comp_after_crc.push(0x82);
    comp_after_crc.push(0x25);
    comp_after_crc.extend_from_slice(&stream[1..]);
    let crc = crc32(&comp_after_crc);
    let mut comp_data = Vec::with_capacity(4 + comp_after_crc.len());
    comp_data.extend_from_slice(&crc.to_le_bytes());
    comp_data.extend_from_slice(&comp_after_crc);
    push_block(&mut out, b"COMP", &comp_data);

    // Tail block.
    push_block(&mut out, b"TAIL", tail);

    Ok(out)
}

/// Convenience helper: encode raw interleaved PCM bytes with a progress callback.
pub fn encode_pcm_with_progress<F: FnMut(&EncodeStatus)>(
    format: AudioFormat,
    header: &[u8],
    pcm: &[u8],
    tail: &[u8],
    config: EncoderConfig,
    callback: F,
) -> Result<Vec<u8>> {
    let mut enc = Encoder::with_config(format, config);
    enc.set_header(header.to_vec());
    enc.set_tail(tail.to_vec());
    enc.encode(pcm, callback)
}

/// Convenience helper: encode raw interleaved PCM bytes.
pub fn encode_pcm(format: AudioFormat, pcm: &[u8]) -> Result<Vec<u8>> {
    encode_pcm_with_progress(format, &[], pcm, &[], EncoderConfig::default(), |_| {})
}

/// Convenience helper: encode raw interleaved PCM bytes with a compression preset.
pub fn encode_pcm_with_preset(
    format: AudioFormat,
    pcm: &[u8],
    preset: CompressionPreset,
) -> Result<Vec<u8>> {
    encode_pcm_with_progress(
        format,
        &[],
        pcm,
        &[],
        EncoderConfig::with_preset(preset),
        |_| {},
    )
}
