//! Complete SBR synthesis layer for mp3PRO mode 2.
//!
//! This module implements the THOMSON mp3PRO SBR processing chain:
//! - ancillary extension header/grid/envelope/noise/harmonic parsing;
//! - header-derived SBR band tables;
//! - 32-band QMF analysis of the MP3 core and 64-band QMF synthesis;
//! - patched high-frequency generation, envelope/noise adjustment, limiter,
//!   smoothing and harmonic component injection.

pub mod alloc;
pub mod bands;
pub mod encode;
pub mod encoder_tables;
pub mod grid;
pub mod huffman;
pub mod parse;
pub mod qmf;
pub mod tables;

use crate::bitstream::BitBoolReader;
use crate::error::{Error, Result};
use crate::mp3pro::SbrHeader;
use crate::sbr::bands::SbrBandTables;
use crate::sbr::parse::{
    ChannelFrame, ChannelSyncState, HarmonicComponent, ParseCtx, parse_mono, parse_stereo,
};
use crate::sbr::qmf::{Complex, QMF_TIME_SLOTS, QmfAnalysis, QmfRow, QmfSynthesis};
use crate::sbr::tables::{
    HF_THRESHOLDS, HARMONIC_SCALE, LIMITER_GAINS, NOISE_IM, NOISE_RE, SMOOTHING_WEIGHTS,
};

pub use bands::SbrBandTables as BandTables;
pub use grid::SbrGrid;
pub use parse::{ChannelFrame as ParsedChannelFrame, HarmonicComponent as ParsedHarmonic};

/// High-frequency patch descriptor (`[source_start, source_end)` copied to
/// `source + offset` with threshold index `index`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HfPatch {
    pub source_start: usize,
    pub source_end: usize,
    pub offset: i32,
    pub target_start: usize,
    pub target_end: usize,
}

/// Build the HF patch table exactly like `sub_4167B0` with the mp3PRO
/// decoder default configuration (`cfg[5] = 1`, `cfg[6] = 0`).
pub fn build_hf_patches(
    bands: &SbrBandTables,
    output_sr: u32,
    field184: u8,
) -> Result<Vec<HfPatch>> {
    if bands.f_master.len() < 2 || bands.n_master == 0 {
        return Err(Error::Mp3Pro("invalid f_master table".into()));
    }
    let k2 = bands.k2 as i32;
    let f_master = &bands.f_master;
    let f_red0 = bands.f_reduced[0] as i32;
    let base0 = f_master[0] as i32;
    let shift = f_red0 - base0;
    let base = if field184 == 1 { base0 + shift } else { base0 };
    let src_min0 = 1i32 + if field184 == 1 { 0 } else { shift };
    let stride = 0i32; // config cfg[6]
    let goal_sb = {
        let v = 64.0 * 32_000.0 / f64::from(output_sr);
        (v + 0.5).floor() as i32
    };
    let mut lim = base;
    for &edge in &f_master[..] {
        let e = edge as i32;
        if e >= base && e <= k2 && e <= goal_sb {
            lim = e;
        }
    }
    if (lim - k2).abs() < 4 {
        lim = k2;
    }
    let find_le = |target: i32| -> i32 {
        let mut found = base;
        for &edge in &f_master[..] {
            let e = edge as i32;
            if e >= base && e <= k2 && e <= target {
                found = e;
            }
        }
        found
    };
    let mut pos = f_red0;
    let mut src_floor = src_min0;
    let mut patches = Vec::new();
    for _ in 0..6 {
        let before_stride = pos;
        pos += stride;
        let mut remain = lim - pos;
        if lim - pos >= base - src_floor {
            let delta = (pos - src_floor) & !1;
            let cand = base + delta;
            let j_edge = find_le(cand);
            remain = j_edge - pos;
        }
        let offset = (pos + remain - base + 1) & !1;
        if remain > 0 {
            let source_start = pos - offset;
            let source_end = source_start + remain;
            if source_start < 0 || source_end > 64 || source_end <= source_start {
                return Err(Error::Mp3Pro("invalid HF patch source range".into()));
            }
            let target_start = source_start + offset;
            let target_end = source_end + offset;
            if target_start < 0 || target_end > 64 || target_end <= target_start {
                return Err(Error::Mp3Pro("invalid HF patch target range".into()));
            }
            let _ = before_stride;
            patches.push(HfPatch {
                source_start: source_start as usize,
                source_end: source_end as usize,
                offset,
                target_start: target_start as usize,
                target_end: target_end as usize,
            });
            pos += remain;
            if patches.len() >= 6 {
                break;
            }
        }
        src_floor = src_min0;
        if (pos - lim).abs() < 3 {
            lim = k2;
        }
        if pos >= k2 {
            break;
        }
    }
    if patches.is_empty() {
        return Err(Error::Mp3Pro("HF patch generation produced no patches".into()));
    }
    Ok(patches)
}

/// Select the threshold record from `0x46CF98` for the SBR start frequency.
pub fn select_hf_threshold_record(
    f_red0: usize,
    output_sr: u32,
) -> (i32, [f32; 6]) {
    let freq_hz = ((f_red0 as f64 / 64.0) * f64::from(output_sr) * 0.5) as i32;
    let mut chosen = HF_THRESHOLDS[0];
    for rec in HF_THRESHOLDS.iter().skip(1) {
        if freq_hz < rec.0 {
            break;
        }
        chosen = *rec;
    }
    chosen
}

#[derive(Debug, Clone)]
struct ChannelState {
    sync: ChannelSyncState,
    prev_env_high: Vec<f32>,
    prev_noise: Vec<f32>,
    prev_thresholds: Vec<f32>,
    prev_invf: u8,
    prev_harmonic_count: usize,
    noise_phase: u32,
    prev_gain_main: Vec<f32>,
    prev_gain_noise: Vec<f32>,
    first_frame: bool,
    qmf_analysis: QmfAnalysis,
    qmf_synthesis: QmfSynthesis,
}

impl ChannelState {
    fn new() -> Self {
        Self {
            sync: ChannelSyncState::default(),
            prev_env_high: Vec::new(),
            prev_noise: Vec::new(),
            prev_thresholds: Vec::new(),
            prev_invf: 0,
            prev_harmonic_count: 0,
            noise_phase: 0,
            prev_gain_main: Vec::new(),
            prev_gain_noise: Vec::new(),
            first_frame: true,
            qmf_analysis: QmfAnalysis::new(),
            qmf_synthesis: QmfSynthesis::new(),
        }
    }

    fn reset_for_header(&mut self, n_high: usize, n_noise: usize, span: usize) {
        self.prev_env_high = vec![0.0; n_high];
        self.prev_noise = vec![0.0; n_noise];
        self.prev_thresholds.clear();
        self.prev_invf = 0;
        self.prev_harmonic_count = 0;
        self.noise_phase = 0;
        self.prev_gain_main = vec![0.0; span];
        self.prev_gain_noise = vec![0.0; span];
        self.first_frame = true;
        self.qmf_analysis = QmfAnalysis::new();
        self.qmf_synthesis = QmfSynthesis::new();
    }
}

/// Callback summary for a decoded SBR frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SbrFrameStats {
    pub used_sbr: bool,
    pub patches: usize,
    pub envelopes: usize,
    pub harmonics: usize,
    pub output_samples_per_channel: usize,
}

/// Full mp3PRO SBR decoder state (persistent across MP3 frames).
pub struct SbrDecoder {
    core_sample_rate: u32,
    output_sample_rate: u32,
    channels: usize,
    header: Option<SbrHeader>,
    bands: Option<SbrBandTables>,
    states: Vec<ChannelState>,
    sbr_frames: usize,
    total_frames: usize,
}

impl SbrDecoder {
    /// Create an SBR decoder for a core rate (16 / 22.05 / 24 kHz) and 1 or 2
    /// channels. Output rate is always twice the core rate.
    pub fn new(core_sample_rate: u32, channels: usize) -> Result<Self> {
        if !(1..=2).contains(&channels) {
            return Err(Error::InvalidOptions(format!(
                "SBR supports 1 or 2 channels, got {channels}"
            )));
        }
        let output_sample_rate = core_sample_rate.saturating_mul(2);
        if !matches!(output_sample_rate, 32_000 | 44_100 | 48_000) {
            return Err(Error::Unsupported(format!(
                "mp3PRO SBR requires output sample rate 32000/44100/48000 Hz, got {output_sample_rate} Hz"
            )));
        }
        Ok(Self {
            core_sample_rate,
            output_sample_rate,
            channels,
            header: None,
            bands: None,
            states: (0..channels).map(|_| ChannelState::new()).collect(),
            sbr_frames: 0,
            total_frames: 0,
        })
    }

    #[must_use]
    pub fn core_sample_rate(&self) -> u32 {
        self.core_sample_rate
    }

    #[must_use]
    pub fn output_sample_rate(&self) -> u32 {
        self.output_sample_rate
    }

    #[must_use]
    pub fn channels(&self) -> usize {
        self.channels
    }

    #[must_use]
    pub fn sbr_frames(&self) -> usize {
        self.sbr_frames
    }

    #[must_use]
    pub fn total_frames(&self) -> usize {
        self.total_frames
    }

    #[must_use]
    pub fn header(&self) -> Option<&SbrHeader> {
        self.header.as_ref()
    }

    /// Process one MP3 core frame together with its mp3PRO SBR payload bits.
    ///
    /// `payload_bits` is the SBR stream returned in
    /// [`crate::mp3pro::Mp3ProExtension::content_bits`] (after the optional
    /// CRC field). `core_planar` holds 576 core PCM samples per channel.
    /// Returns 1152 planar output PCM samples per channel.
    pub fn decode_frame(
        &mut self,
        payload_bits: &[bool],
        header_present: bool,
        mono_flag: bool,
        core_planar: &[Vec<i16>],
    ) -> Result<(Vec<Vec<i16>>, SbrFrameStats)> {
        if core_planar.len() < self.channels {
            return Err(Error::InvalidBitstream(format!(
                "expected {} core channels, got {}",
                self.channels,
                core_planar.len()
            )));
        }
        let mut reader = BitBoolReader::from_bits(payload_bits);
        if header_present {
            let new_header = SbrHeader::read_bits(&mut reader, mono_flag)
                .ok_or_else(|| Error::Mp3Pro("truncated SBR header".into()))?;
            let changed = match &self.header {
                Some(old) => !headers_equivalent(old, &new_header),
                None => true,
            };
            let new_bands = SbrBandTables::from_header(&new_header, self.output_sample_rate)?;
            self.header = Some(new_header);
            self.bands = Some(new_bands);
            if changed {
                let bands = self.bands.as_ref().unwrap();
                let span = bands.f_reduced[bands.n_reduced] - bands.f_reduced[0];
                for st in &mut self.states {
                    st.reset_for_header(bands.n_high, bands.n_noise_bands, span);
                }
            }
        }
        let header = self
            .header
            .clone()
            .ok_or_else(|| Error::Mp3Pro("SBR data received before first SBR header".into()))?;
        let bands = self
            .bands
            .clone()
            .ok_or_else(|| Error::Mp3Pro("missing SBR band tables".into()))?;
        let ctx = ParseCtx {
            header: &header,
            bands: &bands,
        };
        let parsed_channels: Vec<ChannelFrame> = if self.channels == 1 {
            vec![parse_mono(&mut reader, &ctx, &mut self.states[0].sync)?]
        } else {
            let (first, rest) = self.states.split_at_mut(1);
            parse_stereo(
                &mut reader,
                &ctx,
                &mut first[0].sync,
                &mut rest[0].sync,
            )?
        };
        if parsed_channels.len() != self.channels {
            return Err(Error::Mp3Pro("SBR payload channel count mismatch".into()));
        }

        let mut out_channels: Vec<Vec<i16>> = Vec::with_capacity(self.channels);
        let mut stats = SbrFrameStats {
            used_sbr: true,
            output_samples_per_channel: QMF_TIME_SLOTS * 64,
            ..SbrFrameStats::default()
        };
        for (ch, parsed) in parsed_channels.into_iter().enumerate() {
            let mut core = [0.0f32; 576];
            for (dst, &src) in core.iter_mut().zip(core_planar[ch].iter()) {
                *dst = f32::from(src);
            }
            let pcm = process_channel(
                &mut self.states[ch],
                &header,
                &bands,
                &parsed,
                &core,
                self.output_sample_rate,
                &mut stats,
            )?;
            out_channels.push(pcm);
        }
        self.sbr_frames += 1;
        self.total_frames += 1;
        Ok((out_channels, stats))
    }
}

fn headers_equivalent(a: &SbrHeader, b: &SbrHeader) -> bool {
    a.hdr_field0 == b.hdr_field0
        && a.amp_res == b.amp_res
        && a.start_freq == b.start_freq
        && a.stop_freq == b.stop_freq
        && a.xover_band == b.xover_band
        && a.hdr_field1 == b.hdr_field1
        && a.freq_scale == b.freq_scale
        && a.alter_scale == b.alter_scale
        && a.noise_bands == b.noise_bands
        && a.limiter_bands == b.limiter_bands
        && a.limiter_gains == b.limiter_gains
        && a.interpol_freq == b.interpol_freq
        && a.smoothing_mode == b.smoothing_mode
}

fn expand_to_high_res(
    values: &[f32],
    bands: &SbrBandTables,
    high_res: bool,
) -> Vec<f32> {
    if high_res {
        let mut out = vec![0.0; bands.n_high];
        for (dst, &src) in out.iter_mut().zip(values.iter()) {
            *dst = src;
        }
        return out;
    }
    let mut out = vec![0.0f32; bands.n_high];
    let offset = bands.offset_low_to_high;
    for (k, &v) in values.iter().enumerate().take(bands.n_reduced) {
        if offset >= 0 {
            let off = offset as usize;
            if k < off {
                if k < out.len() {
                    out[k] = v;
                }
            } else {
                let idx = 2 * k - off;
                if idx < out.len() {
                    out[idx] = v;
                }
                if idx + 1 < out.len() {
                    out[idx + 1] = v;
                }
            }
        } else {
            let m = (-offset) as usize;
            if k < m {
                let idx = 3 * k;
                for b in 0..3 {
                    if idx + b < out.len() {
                        out[idx + b] = v;
                    }
                }
            } else {
                let idx = 2 * k + m;
                if idx < out.len() {
                    out[idx] = v;
                }
                if idx + 1 < out.len() {
                    out[idx + 1] = v;
                }
            }
        }
    }
    out
}

fn rotate_phase(c: Complex, mode: u8) -> Complex {
    match mode & 3 {
        0 => c,
        1 => Complex::new(-c.im, c.re),
        2 => Complex::new(-c.re, -c.im),
        _ => Complex::new(c.im, -c.re),
    }
}

fn time_range(grid: &SbrGrid, env: usize) -> (usize, usize) {
    let start = i32::from(grid.borders[env]) * 2;
    let end = if env + 1 < grid.borders.len() {
        if env + 1 == grid.num_env {
            18 + 2 * (i32::from(grid.borders[env + 1]) - 9)
        } else {
            2 * i32::from(grid.borders[env + 1])
        }
    } else {
        18
    };
    let s = start.clamp(0, 18) as usize;
    let e = end.clamp(0, 18) as usize;
    if e < s { (s, s) } else { (s, e) }
}

fn harmonic_window_tables() -> ([f32; 64], [f32; 64]) {
    let mut sin_tab = [0.0f32; 64];
    let mut cos_tab = [0.0f32; 64];
    let sqrt2 = std::f32::consts::SQRT_2;
    for k in 0..64 {
        let u = (k as f64 + 0.5) * (31.5 * std::f64::consts::PI / 64.0);
        sin_tab[k] = sqrt2 * u.sin() as f32;
        cos_tab[k] = sqrt2 * u.cos() as f32;
    }
    (sin_tab, cos_tab)
}

fn process_channel(
    state: &mut ChannelState,
    header: &SbrHeader,
    bands: &SbrBandTables,
    frame: &ChannelFrame,
    core: &[f32; 576],
    output_sr: u32,
    stats: &mut SbrFrameStats,
) -> Result<Vec<i16>> {
    let mut grid: Vec<QmfRow> = state.qmf_analysis.analyze_frame(core);
    let start_band = bands.f_reduced[0];
    let end_band = bands.f_reduced[bands.n_reduced];
    let span = end_band - start_band;
    if span == 0 || end_band > 64 {
        return Err(Error::Mp3Pro("invalid SBR band span for synthesis".into()));
    }
    let patches = build_hf_patches(bands, output_sr, frame.field184.unwrap_or(0))?;
    stats.patches = stats.patches.max(patches.len());
    stats.envelopes = stats.envelopes.max(frame.grid.num_env);
    stats.harmonics = stats.harmonics.max(frame.harmonics.len());

    // Threshold record + mode-2 threshold smoothing (`sub_4156F0`).
    let (_threshold_hz, record) = select_hf_threshold_record(bands.f_reduced[0], output_sr);
    let invf_now = frame.invf.first().copied().unwrap_or(0) & 3;
    let base = match invf_now {
        1 => record[2], // p2
        2 => record[3], // p3
        3 => record[4], // p4
        _ => {
            if state.prev_invf == 1 {
                record[1]
            } else {
                record[0]
            }
        }
    };
    let prev0 = state.prev_thresholds.first().copied().unwrap_or(0.0);
    let mut s = if base >= prev0 {
        0.90625 * base + 0.09375 * prev0
    } else {
        0.75 * base + 0.25 * prev0
    };
    if s < 0.015625 {
        s = 0.0;
    }
    let p5 = record[5];
    let mut thresholds = vec![0.0f32; patches.len()];
    thresholds[0] = s;
    for p in 1..patches.len() {
        thresholds[p] = if s != 0.0 {
            (s + p5).min(0.99609375)
        } else {
            0.0
        };
    }

    // Clear target HF bands before generating them.
    for row in &mut grid {
        for k in start_band..64 {
            row[k] = Complex::ZERO;
        }
    }

    // HF generation per envelope by patched low-band copying with phase
    // inversion according to bs_invf_mode.
    for env in 0..frame.grid.num_env {
        let (q0, q1) = time_range(&frame.grid, env);
        if q0 >= q1 {
            continue;
        }
        for (p, patch) in patches.iter().enumerate() {
            let g = thresholds[p];
            for src_band in patch.source_start..patch.source_end {
                if src_band >= 64 {
                    continue;
                }
                let target = src_band as i32 + patch.offset;
                if target < 0 || target >= 64 {
                    continue;
                }
                let target = target as usize;
                let inv = frame.invf.get(0).copied().unwrap_or(0);
                for t in q0..q1 {
                    let v = rotate_phase(grid[t][src_band], inv);
                    let scaled = Complex::new(v.re * g, v.im * g);
                    let old = grid[t][target];
                    grid[t][target] = old.add_assign(scaled);
                }
            }
        }
    }

    // Accumulate noise floor envelopes (delta handling + clamp 0..35).
    let n_noise = bands.n_noise_bands;
    let mut noise_rows: Vec<Vec<f32>> = Vec::with_capacity(frame.grid.num_noise);
    for n in 0..frame.grid.num_noise {
        let mut row = vec![0.0f32; n_noise];
        if let Some(src) = frame.noise_values.get(n) {
            for (i, &v) in src.iter().take(n_noise).enumerate() {
                row[i] = v;
            }
        }
        if n == 0 {
            if frame.df_noise[0] {
                for i in 0..n_noise {
                    let prev = state.prev_noise.get(i).copied().unwrap_or(0.0);
                    row[i] += prev;
                }
            } else {
                for i in 1..n_noise {
                    row[i] += row[i - 1];
                }
            }
        } else if frame.df_noise[n] {
            if let Some(first) = noise_rows.first() {
                for i in 0..n_noise {
                    row[i] += first[i];
                }
            }
        } else {
            for i in 1..n_noise {
                row[i] += row[i - 1];
            }
        }
        for v in &mut row {
            *v = v.clamp(0.0, 35.0);
        }
        noise_rows.push(row);
    }

    // Accumulate envelope values (frequency/temporal deltas), expand to the
    // high-resolution table and convert to target energies.
    let amp_factor = 1.0f32 / (2.0 - f32::from(header.amp_res & 1));
    let mut env_high_values: Vec<Vec<f32>> = Vec::with_capacity(frame.grid.num_env);
    let mut env_target_energy: Vec<Vec<f32>> = Vec::with_capacity(frame.grid.num_env);
    for env in 0..frame.grid.num_env {
        let high_res = frame.grid.freq_res[env];
        let count = if high_res { bands.n_high } else { bands.n_reduced };
        let mut values = vec![0.0f32; count];
        if let Some(src) = frame.env_values.get(env) {
            for (i, &v) in src.iter().take(count).enumerate() {
                values[i] = v;
            }
        }
        if frame.df_env[env] {
            for (i, v) in values.iter_mut().enumerate() {
                let map_idx: Option<usize> = if high_res {
                    Some(i)
                } else if bands.offset_low_to_high >= 0 {
                    let off = bands.offset_low_to_high as usize;
                    if i < off {
                        Some(i)
                    } else {
                        Some(2 * i - off)
                    }
                } else {
                    let m = (-bands.offset_low_to_high) as usize;
                    if i < m {
                        Some(3 * i)
                    } else {
                        Some(2 * i + m)
                    }
                };
                let prev = map_idx
                    .and_then(|idx| state.prev_env_high.get(idx).copied())
                    .unwrap_or(0.0);
                *v += prev;
            }
        } else {
            for i in 1..count {
                values[i] += values[i - 1];
            }
        }
        let high = expand_to_high_res(&values, bands, high_res);
        let target: Vec<f32> = high
            .iter()
            .map(|&v| {
                let e = (amp_factor * v).exp2() * 64.0;
                if e.is_finite() && e >= 0.0 { e.min(1.0e30) } else { 0.0 }
            })
            .collect();
        env_high_values.push(high);
        env_target_energy.push(target);
    }

    // Envelope adjustment, limiter, smoothing and noise injection (`sub_412240`).
    let limiter_factor = LIMITER_GAINS[(header.limiter_gains as usize).min(3)];
    let smoothing_active = header.smoothing_mode == 0;
    let limiter_edges = &bands.f_limiter_relative;
    let mut noise_phase = state.noise_phase;
    let mut last_gain_main = state.prev_gain_main.clone();
    let mut last_gain_noise = state.prev_gain_noise.clone();
    if last_gain_main.len() != span {
        last_gain_main = vec![0.0; span];
        last_gain_noise = vec![0.0; span];
    }
    for env in 0..frame.grid.num_env {
        let (q0, q1) = time_range(&frame.grid, env);
        if q0 >= q1 {
            continue;
        }
        let is_ref = frame.grid.pointer >= 0
            && frame.grid.pointer as usize == env
            && (env as i32) < frame.grid.num_env as i32;
        let target_high = env_target_energy
            .get(env)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let noise_row_idx = if frame.grid.num_noise <= 1 {
            0
        } else if env * 2 >= frame.grid.num_env {
            1
        } else {
            0
        };
        let noise_row = noise_rows.get(noise_row_idx).map(Vec::as_slice).unwrap_or(&[]);

        // Source energy and gain are computed per SBR frequency band (the
        // band spans one or more QMF subbands); applying the same gain to
        // every QMF subband preserves the total band energy target.
        let mut src_sbr = vec![0.0f32; bands.n_high];
        let mut target_sbr = vec![0.0f32; bands.n_high];
        let mut gain_sbr_main = vec![0.0f32; bands.n_high];
        let mut gain_sbr_noise = vec![0.0f32; bands.n_high];
        for hb in 0..bands.n_high {
            let a = bands.f_high[hb].min(64);
            let b = bands.f_high[hb + 1].min(64);
            let mut src = 0.0f32;
            for t in q0..q1 {
                for band in a..b {
                    src += grid[t][band].norm_sq();
                }
            }
            src_sbr[hb] = src;
            let target = target_high.get(hb).copied().unwrap_or(0.0);
            target_sbr[hb] = target;
            let nb = bands.noise_band_for_qmf_band(a).unwrap_or(0);
            let n = noise_row.get(nb).copied().unwrap_or(0.0).max(0.0);
            let ratio = n / (n + 1.0);
            let time_steps = (q1 - q0).max(1) as f32;
            let (gm, gn) = if is_ref {
                ((target / (src + 1.0)).max(0.0).sqrt(), 0.0)
            } else {
                let denom = (src + 1.0) * n + 1.0e-12;
                (
                    (target * ratio / denom).max(0.0).sqrt(),
                    // Noise is injected independently at every QMF time
                    // step; scale by 1/sqrt(time_steps) so the summed
                    // noise energy equals E_target * r.
                    (target * ratio / time_steps).max(0.0).sqrt(),
                )
            };
            gain_sbr_main[hb] = if gm.is_finite() { gm } else { 0.0 };
            gain_sbr_noise[hb] = if gn.is_finite() { gn } else { 0.0 };
        }
        // Limiter: edges are relative to the SBR start band and aligned with
        // reduced-resolution band boundaries (a subset of f_high edges).
        for lim in 0..bands.n_limiter_bands {
            if lim + 1 >= limiter_edges.len() {
                break;
            }
            let a_edge = limiter_edges[lim];
            let b_edge = limiter_edges[lim + 1];
            if a_edge >= b_edge {
                continue;
            }
            let mut sum_t = 0.0f32;
            let mut sum_s = 0.0f32;
            for hb in 0..bands.n_high {
                let start = bands.f_high[hb].saturating_sub(start_band);
                let end = bands.f_high[hb + 1].saturating_sub(start_band);
                if start >= a_edge && end <= b_edge {
                    sum_t += target_sbr[hb];
                    sum_s += src_sbr[hb];
                }
            }
            let rho = (((sum_t + 1.0e-12) / (sum_s + 1.0e-12)).sqrt() * limiter_factor)
                .min(100000.0);
            for hb in 0..bands.n_high {
                let start = bands.f_high[hb].saturating_sub(start_band);
                let end = bands.f_high[hb + 1].saturating_sub(start_band);
                if start >= a_edge && end <= b_edge && rho < gain_sbr_main[hb] {
                    gain_sbr_main[hb] = rho;
                }
            }
        }

        // Expand per-SBR-band gains to the QMF subband grid. Noise gain is
        // normalized by sqrt(band width) so the noise energy summed over all
        // QMF subbands of the band equals E_target * r.
        let mut gain_main = vec![0.0f32; span];
        let mut gain_noise = vec![0.0f32; span];
        for r in 0..span {
            let abs_band = start_band + r;
            let hb = bands
                .high_band_for_qmf_band(abs_band)
                .unwrap_or(r.min(bands.n_high.saturating_sub(1)));
            let width = bands.f_high[hb + 1].saturating_sub(bands.f_high[hb]).max(1);
            gain_main[r] = gain_sbr_main[hb];
            gain_noise[r] = gain_sbr_noise[hb] / (width as f32).sqrt();
        }
        if state.first_frame {
            last_gain_main = gain_main.clone();
            last_gain_noise = gain_noise.clone();
        }
        // Apply gain / smoothing and inject noise sample by sample.
        for t in q0..q1 {
            let rel_t = t - q0;
            let w = if smoothing_active && rel_t < 4 && !is_ref {
                SMOOTHING_WEIGHTS[4 + rel_t]
            } else {
                0.0
            };
            for r in 0..span {
                let prev_g = last_gain_main.get(r).copied().unwrap_or(gain_main[r]);
                let g = w * prev_g + (1.0 - w) * gain_main[r];
                let gn = if is_ref {
                    0.0
                } else {
                    let prev_n = last_gain_noise.get(r).copied().unwrap_or(gain_noise[r]);
                    w * prev_n + (1.0 - w) * gain_noise[r]
                };
                let idx = (noise_phase as usize) & 511;
                noise_phase = (noise_phase + 1) & 511;
                let abs_band = start_band + r;
                let cell = &mut grid[t][abs_band];
                cell.re = g * cell.re + gn * NOISE_RE[idx];
                cell.im = g * cell.im + gn * NOISE_IM[idx];
            }
        }
        last_gain_main = gain_main;
        last_gain_noise = gain_noise;
    }

    // Harmonic / sinusoidal components injection (`sub_41B5D0`).
    if !frame.harmonics.is_empty() || state.prev_harmonic_count != 0 {
        let (sin_tab, cos_tab) = harmonic_window_tables();
        for comp in &frame.harmonics {
            inject_harmonic(
                &mut grid,
                comp,
                state.prev_harmonic_count != 0,
                &sin_tab,
                &cos_tab,
            );
        }
    }

    // Update persistent per-channel histories.
    if let Some(last) = env_high_values.last() {
        state.prev_env_high = last.clone();
    }
    if let Some(first) = noise_rows.first() {
        state.prev_noise = first.clone();
    }
    state.prev_thresholds = thresholds;
    state.prev_invf = invf_now;
    state.prev_harmonic_count = frame.harmonics.len();
    state.noise_phase = noise_phase;
    state.prev_gain_main = last_gain_main;
    state.prev_gain_noise = last_gain_noise;
    state.first_frame = false;

    let pcm_f32 = state.qmf_synthesis.synthesize_frame(&grid, start_band, end_band);
    let pcm: Vec<i16> = pcm_f32
        .into_iter()
        .map(|x| {
            if !x.is_finite() {
                0
            } else {
                (x.round() as i32).clamp(-32768, 32767) as i16
            }
        })
        .collect();
    Ok(pcm)
}

fn inject_harmonic(
    grid: &mut [QmfRow],
    comp: &HarmonicComponent,
    had_previous: bool,
    sin_tab: &[f32; 64],
    cos_tab: &[f32; 64],
) {
    let comp_end = comp.end.min(QMF_TIME_SLOTS);
    let comp_start = comp.start.min(comp_end);
    for (g, group) in comp.groups.iter().enumerate() {
        let k = comp.band_index + g;
        if k >= 64 {
            continue;
        }
        let amp = usize::from(group.amp).min(HARMONIC_SCALE.len() - 1);
        let denom = (1u32 << (group.bits.saturating_sub(1).min(8))) as f32;
        let scale = HARMONIC_SCALE[amp] / denom;
        let mut fade = if had_previous { 1.0f32 } else { 0.0f32 };
        for t in comp_start..comp_end {
            let fade_threshold = comp_end.saturating_sub(9) as i32;
            if comp.fade_flag && (t as i32) >= fade_threshold {
                fade = (fade - 0.1).max(0.0);
            } else {
                fade = (fade + 0.1).min(1.0);
            }
            let a = f32::from(group.samples[t]) * scale * fade;
            let old = grid[t][k];
            grid[t][k] = Complex::new(
                a * cos_tab[k] + (1.0 - fade) * old.re,
                a * sin_tab[k] + (1.0 - fade) * old.im,
            );
        }
    }
}
