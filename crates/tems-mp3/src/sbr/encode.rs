//! mp3PRO SBR encoder: preset selection, full-rate QMF analysis, envelope
//! quantization and bitstream writing for mono and stereo-coupled packets.

use crate::bitstream::PackedBits;
use crate::error::{Error, Result};
use crate::mp3pro::SbrHeader;
use crate::sbr::bands::SbrBandTables;
use crate::sbr::alloc::allocate_env_energies;
use crate::sbr::encoder_tables::log2_approx;
use crate::sbr::huffman::{env_delta_encoder, env_non_delta_encoder, noise_non_delta_encoder};
use crate::sbr::parse::{HarmonicComponent, HarmonicGroup};
use crate::sbr::qmf::{Complex, QmfRow};
use crate::sbr::tables::{ENCODER_PRESETS, HARMONIC_SCALE};

/// Select the encoder header parameters from the THOMSON preset table
/// (`0x46FF20`) for a core rate, channel count and nominal bitrate.
pub fn select_encoder_header(
    core_rate: u32,
    channels: usize,
    bitrate_kbps: u32,
) -> SbrHeader {
    let bps = bitrate_kbps.saturating_mul(1000);
    let mut best: Option<(u32, usize)> = None;
    for (idx, preset) in ENCODER_PRESETS.iter().enumerate() {
        if preset.core_rate != core_rate || usize::from(preset.channels) != channels {
            continue;
        }
        let distance = if bps < preset.min_bps {
            preset.min_bps - bps
        } else if bps >= preset.max_bps_exclusive {
            bps.saturating_sub(preset.max_bps_exclusive).saturating_add(1)
        } else {
            0
        };
        if best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, idx));
            if distance == 0 {
                break;
            }
        }
    }
    let preset = best
        .map(|(_, idx)| ENCODER_PRESETS[idx])
        .unwrap_or(ENCODER_PRESETS[0]);
    let extra_1 = preset.freq_scale != 2 || preset.noise_bands != 2;
    SbrHeader {
        hdr_field0: 0,
        amp_res: 1,
        start_freq: preset.start_freq,
        stop_freq: preset.stop_freq,
        xover_band: 0,
        hdr_field1: 0,
        extra_1_present: extra_1,
        extra_2_present: false,
        mono_reserved: 0,
        freq_scale: preset.freq_scale,
        alter_scale: 1,
        noise_bands: preset.noise_bands,
        limiter_bands: 2,
        limiter_gains: 2,
        interpol_freq: 1,
        smoothing_mode: 1,
        ignored_extra_2: 0,
    }
}

/// Total physical byte size of an mp3PRO extension block carrying
/// `content_bits` (including optional header bits).
#[must_use]
pub fn extension_total_len(content_bits: usize, crc_enabled: bool) -> usize {
    let mut logical = content_bits + if crc_enabled { 8 } else { 1 };
    while logical < 4 || (logical - 4) % 8 != 0 {
        logical += 1;
    }
    let ext_len = (logical - 4) / 8;
    let len_bytes = if ext_len >= 255 { 2 } else { 1 };
    1 + len_bytes + ext_len
}

fn fixfix_borders(num_env: usize) -> &'static [u8] {
    match num_env {
        1 => &[0, 9],
        2 => &[0, 5, 9],
        _ => &[0, 2, 5, 7, 9],
    }
}

fn write_grid(w: &mut PackedBits, num_env: usize, high_res: bool) {
    // FIXFIX class 0, n = log2(num_env) in 2 bits, freq_res flag.
    w.write_bits(0, 2);
    let n = match num_env {
        1 => 0,
        2 => 1,
        _ => 2,
    };
    w.write_bits(n, 2);
    w.write_bits(u32::from(high_res), 1);
}

fn quantize_energy(energy: f32, amp_res: u8) -> i32 {
    if !energy.is_finite() || energy <= 0.0 {
        return 0;
    }
    let factor = 1.0 / (2.0 - f64::from(amp_res & 1));
    let q = log2_approx(energy / 64.0) / (2.0 * factor);
    let max_q = if amp_res != 0 { 31.0 } else { 63.0 };
    let v = (q + 0.5).floor();
    v.clamp(0.0, max_q) as i32
}

fn quantize_channel(
    rows: &[QmfRow],
    header: &SbrHeader,
    bands: &SbrBandTables,
    num_env: usize,
    high_res: bool,
    force_zero: bool,
    allocated: Option<&[Vec<f32>]>,
) -> Vec<Vec<i32>> {
    let borders = fixfix_borders(num_env);
    let nb = if high_res {
        bands.n_high
    } else {
        bands.n_reduced
    };
    let mut out = Vec::with_capacity(num_env);
    if force_zero {
        for _ in 0..num_env {
            out.push(vec![0; nb]);
        }
        return out;
    }
    let high_edges = &bands.f_high;
    for env in 0..num_env {
        let q0 = (usize::from(borders[env]) * 2).min(18);
        let q1 = (usize::from(borders[env + 1]) * 2).min(18);
        let mut high_energy = vec![0.0f32; bands.n_high];
        if let Some(alloc_ch) = allocated {
            if let Some(env_vals) = alloc_ch.get(env) {
                for (j, e) in high_energy.iter_mut().enumerate() {
                    *e = env_vals.get(j).copied().unwrap_or(0.0);
                }
            }
        } else {
            for t in q0..q1 {
                let row = rows.get(t).copied().unwrap_or([Complex::ZERO; 64]);
                for (j, e) in high_energy.iter_mut().enumerate() {
                    let a = high_edges[j];
                    let b = high_edges[j + 1].min(64);
                    let mut sum = 0.0f32;
                    for band in a..b {
                        sum += row[band].norm_sq();
                    }
                    *e += sum;
                }
            }
        }
        let mut q_values = Vec::with_capacity(nb);
        if high_res {
            for &e in &high_energy {
                q_values.push(quantize_energy(e, header.amp_res));
            }
        } else {
            let offset = bands.offset_low_to_high;
            for k in 0..bands.n_reduced {
                let mut indices = [0usize; 3];
                let count;
                if offset >= 0 {
                    let off = offset as usize;
                    if k < off {
                        indices[0] = k;
                        count = 1;
                    } else {
                        let idx = 2 * k - off;
                        indices[0] = idx;
                        indices[1] = idx + 1;
                        count = 2;
                    }
                } else {
                    let m = (-offset) as usize;
                    if k < m {
                        let idx = 3 * k;
                        indices[0] = idx;
                        indices[1] = idx + 1;
                        indices[2] = idx + 2;
                        count = 3;
                    } else {
                        let idx = 2 * k + m;
                        indices[0] = idx;
                        indices[1] = idx + 1;
                        count = 2;
                    }
                }
                let mut sum = 0.0f32;
                let mut n = 0usize;
                for &idx in indices.iter().take(count) {
                    if let Some(&e) = high_energy.get(idx) {
                        sum += e;
                        n += 1;
                    }
                }
                let avg = if n > 0 { sum / n as f32 } else { 0.0 };
                q_values.push(quantize_energy(avg, header.amp_res));
            }
        }
        out.push(q_values);
    }
    out
}

fn write_envelopes(
    w: &mut PackedBits,
    header: &SbrHeader,
    q_values: &[Vec<i32>],
) {
    let abs_bits = if header.amp_res != 0 { 5u8 } else { 6u8 };
    let delta_encoder = env_delta_encoder(header.amp_res);
    let non_delta_encoder = env_non_delta_encoder(header.amp_res);
    for env in q_values {
        if env.is_empty() {
            continue;
        }
        let first = env[0].clamp(0, (1 << abs_bits) - 1) as u32;
        w.write_bits(first, abs_bits);
        let mut prev = first as i32;
        for &target in &env[1..] {
            let choice = non_delta_encoder
                .nearest_code(target - prev)
                .or_else(|| delta_encoder.nearest_code(target - prev));
            match choice {
                Some((sym, code)) => {
                    code.write(w);
                    prev += sym;
                }
                None => w.write_bit(false),
            }
        }
    }
}

fn write_noise(w: &mut PackedBits, bands: &SbrBandTables, num_noise: usize) {
    let zero_code = noise_non_delta_encoder().symbol_code(0);
    for _ in 0..num_noise {
        // First noise band absolute = 1 (raw parsed value 2), remaining
        // frequency deltas = 0.
        w.write_bits(1, 5);
        for _ in 1..bands.n_noise_bands {
            if let Some(code) = zero_code {
                code.write(w);
            } else {
                w.write_bit(false);
            }
        }
    }
}

fn harmonic_window(k: usize) -> (f32, f32) {
    let sqrt2 = std::f32::consts::SQRT_2;
    let u = (k as f64 + 0.5) * (31.5 * std::f64::consts::PI / 64.0);
    (sqrt2 * u.sin() as f32, sqrt2 * u.cos() as f32)
}

/// Detect the strongest tonal component in the SBR high band from the
/// encoder 64-band QMF rows. Returns at most `max_components` components.
#[must_use]
pub fn detect_harmonics(
    rows: &[QmfRow],
    bands: &SbrBandTables,
    max_components: usize,
) -> Vec<HarmonicComponent> {
    if max_components == 0 || bands.n_high == 0 {
        return Vec::new();
    }
    let start = bands.f_reduced[0].min(64);
    let end = bands.f_reduced[bands.n_reduced].min(64);
    if start >= end {
        return Vec::new();
    }
    let mut energy = [0.0f64; 64];
    for row in rows.iter().take(18) {
        for k in start..end {
            energy[k] += f64::from(row[k].norm_sq());
        }
    }
    let max_e = energy[start..end]
        .iter()
        .copied()
        .fold(0.0f64, f64::max);
    if max_e < 1.0e8 {
        return Vec::new();
    }
    let mut peaks: Vec<(usize, f64)> = Vec::new();
    for k in start..end {
        let e = energy[k];
        if e < max_e * 0.08 {
            continue;
        }
        let left = if k > start { energy[k - 1] } else { 0.0 };
        let right = if k + 1 < end { energy[k + 1] } else { 0.0 };
        if e >= left && e > right {
            peaks.push((k, e));
        }
    }
    if peaks.is_empty() {
        let best = (start..end)
            .max_by(|&a, &b| energy[a].partial_cmp(&energy[b]).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or(start);
        peaks.push((best, energy[best]));
    }
    peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    peaks.truncate(max_components.max(1).min(4));

    let mut out = Vec::new();
    for (k, _) in peaks {
        if k >= 64 {
            continue;
        }
        let (sin_tab, cos_tab) = harmonic_window(k);
        let mut proj = [0.0f32; 18];
        let mut max_proj = 0.0f32;
        for (t, row) in rows.iter().take(18).enumerate() {
            let c = row[k];
            // The decoder mixes along (sqrt2*cos, sqrt2*sin), whose
            // squared norm is 2; project with the matching 1/2 factor.
            let p = 0.5 * (c.re * cos_tab + c.im * sin_tab);
            proj[t] = p;
            max_proj = max_proj.max(p.abs());
        }
        if max_proj < 1.0 {
            continue;
        }
        let bits = 5u8;
        let sample_bits = bits - 1;
        let max_mag = ((1u16 << sample_bits) - 1) as f32;
        let mut best_amp = 0u8;
        let mut best_samples = [0i16; 18];
        let mut best_err = f64::INFINITY;
        for amp in 0..32usize {
            let scale = HARMONIC_SCALE[amp] / (1u32 << sample_bits) as f32;
            if scale <= 0.0 {
                continue;
            }
            let mut samples = [0i16; 18];
            let mut err = 0.0f64;
            for t in 0..18 {
                let ideal = (proj[t] / scale).round().clamp(-max_mag, max_mag);
                let q = ideal as i16;
                samples[t] = q;
                let d = f64::from(q as f32 * scale - proj[t]);
                err += d * d;
            }
            if err < best_err {
                best_err = err;
                best_amp = amp as u8;
                best_samples = samples;
            }
        }
        out.push(HarmonicComponent {
            band_index: k,
            start: 0,
            end: 18,
            fade_flag: false,
            groups: vec![HarmonicGroup {
                bits,
                amp: best_amp,
                samples: best_samples,
            }],
        });
    }
    out
}

fn write_harmonics(w: &mut PackedBits, components: &[HarmonicComponent]) {
    if components.is_empty() {
        w.write_bits(0, 1);
        return;
    }
    let count = components.len().min(4);
    w.write_bits(1, 1);
    w.write_bits((count - 1) as u32, 2);
    for comp in components.iter().take(count) {
        w.write_bits((comp.band_index & 0x3F) as u32, 6);
        let groups = comp.groups.len().clamp(1, 4);
        w.write_bits((groups - 1) as u32, 2);
        let flags = match (comp.start, comp.end) {
            (0, 18) => 3u32,
            (9, 18) => 1u32,
            (0, 9) => 2u32,
            _ => 3u32,
        };
        w.write_bits(flags, 2);
        w.write_bit(comp.fade_flag);
        for group in comp.groups.iter().take(groups) {
            let bits = group.bits.clamp(4, 5);
            w.write_bits(u32::from(bits - 4), 1);
            w.write_bits(u32::from(group.amp & 0x1F), 5);
            let start = comp.start.min(18);
            let end = comp.end.min(18);
            for t in start..end {
                let v = group.samples[t];
                let mag = u32::from(v.unsigned_abs());
                w.write_bits(mag, bits - 1);
                if mag != 0 {
                    w.write_bit(v < 0);
                }
            }
        }
    }
}

/// SBR encoder helper carrying the selected header and derived band tables.
#[derive(Debug, Clone)]
pub struct SbrEncoder {
    header: SbrHeader,
    bands: SbrBandTables,
    mono: bool,
}

impl SbrEncoder {
    pub fn new(header: SbrHeader, output_sr: u32, mono: bool) -> Result<Self> {
        let bands = SbrBandTables::from_header(&header, output_sr)?;
        Ok(Self {
            header,
            bands,
            mono,
        })
    }

    #[must_use]
    pub fn header(&self) -> &SbrHeader {
        &self.header
    }

    #[must_use]
    pub fn bands(&self) -> &SbrBandTables {
        &self.bands
    }

    fn build_candidate(
        &self,
        rows: &[Vec<QmfRow>],
        include_header: bool,
        num_env: usize,
        high_res: bool,
        force_zero: bool,
        harmonics: Option<&[Vec<HarmonicComponent>]>,
        allocated: Option<&[Vec<Vec<f32>>]>,
    ) -> PackedBits {
        let channels = if self.mono { 1 } else { 2 };
        let mut q_channels = Vec::with_capacity(channels);
        let mut harmonics_channels: Vec<Vec<HarmonicComponent>> = Vec::with_capacity(channels);
        for ch in 0..channels {
            let empty = Vec::new();
            let ch_rows = rows.get(ch).unwrap_or(&empty);
            let harmonics = if force_zero {
                Vec::new()
            } else {
                harmonics
                    .and_then(|h| h.get(ch))
                    .cloned()
                    .unwrap_or_default()
            };
            q_channels.push(quantize_channel(
                ch_rows,
                &self.header,
                &self.bands,
                num_env,
                high_res,
                force_zero,
                allocated.and_then(|a| a.get(ch)).map(Vec::as_slice),
            ));
            harmonics_channels.push(harmonics);
        }
        let num_noise = if num_env == 1 { 1 } else { 2 };
        let mut w = PackedBits::with_capacity(512);
        if include_header {
            self.header.write_packed(&mut w, self.mono);
        }
        if self.mono {
            w.write_bits(1, 1); // sync
            w.write_bits(0, 1); // mode bit
            write_grid(&mut w, num_env, high_res);
            for _ in 0..num_env {
                w.write_bits(0, 1); // bs_df_env
            }
            for _ in 0..num_noise {
                w.write_bits(0, 1); // bs_df_noise
            }
            w.write_bits(2, 2); // bs_invf_mode
            w.write_bits(2, 2); // reserved D+180
            if self.header.hdr_field1 != 0 {
                w.write_bits(2, 3);
            }
            write_envelopes(&mut w, &self.header, &q_channels[0]);
            write_noise(&mut w, &self.bands, num_noise);
            write_harmonics(&mut w, &harmonics_channels[0]);
            w.write_bits(0, 1); // no extension padding
        } else {
            // Stereo-coupled packet: one shared grid, then per-channel
            // envelope/noise blocks in the order expected by the parser.
            w.write_bits(1, 1); // sync
            w.write_bits(1, 1); // coupled
            write_grid(&mut w, num_env, high_res);
            for _ in 0..2 {
                for _ in 0..num_env {
                    w.write_bits(0, 1); // bs_df_env per channel
                }
                for _ in 0..num_noise {
                    w.write_bits(0, 1); // bs_df_noise per channel
                }
            }
            w.write_bits(2, 2); // invf shared
            w.write_bits(2, 2); // reserved D+180 shared
            if self.header.hdr_field1 != 0 {
                w.write_bits(2, 3);
            }
            for ch in 0..2 {
                write_envelopes(&mut w, &self.header, &q_channels[ch]);
                write_noise(&mut w, &self.bands, num_noise);
            }
            write_harmonics(&mut w, &harmonics_channels[0]);
            write_harmonics(&mut w, &harmonics_channels[1]);
            w.write_bits(0, 1); // extension padding
        }
        w
    }

    /// Build a complete SBR content bitstream as a packed scratch buffer
    /// that fits within `max_total_bytes` physical ancillary bytes.
    pub(crate) fn build_content_bits_packed(
        &self,
        rows: &[Vec<QmfRow>],
        include_header: bool,
        crc_enabled: bool,
        max_total_bytes: usize,
    ) -> Result<PackedBits> {
        let candidates = [
            (4usize, true, true),
            (2, true, true),
            (1, true, true),
            (4, false, true),
            (2, false, true),
            (1, false, true),
            (4, true, false),
            (2, true, false),
            (1, true, false),
            (4, false, false),
            (2, false, false),
            (1, false, false),
        ];
        let budget_bits = max_total_bytes.saturating_mul(8).saturating_mul(8);
        let mut alloc_cache: [Option<Vec<Vec<Vec<f32>>>>; 3] = [None, None, None];
        let mut harmonics_cache: Option<Vec<Vec<HarmonicComponent>>> = None;
        for (num_env, high_res, with_harmonics) in candidates {
            let cache_idx = match num_env { 1 => 0, 2 => 1, _ => 2 };
            if alloc_cache[cache_idx].is_none() {
                alloc_cache[cache_idx] = Some(allocate_env_energies(
                    rows,
                    &self.bands,
                    num_env,
                    budget_bits,
                ));
            }
            let allocated = alloc_cache[cache_idx].as_deref();
            let harmonics = if with_harmonics && !rows.is_empty() && !rows[0].is_empty() {
                if harmonics_cache.is_none() {
                    let mut detected = Vec::with_capacity(rows.len());
                    for ch_rows in rows {
                        detected.push(detect_harmonics(ch_rows, &self.bands, 1));
                    }
                    harmonics_cache = Some(detected);
                }
                harmonics_cache.as_deref()
            } else {
                None
            };
            let content = self.build_candidate(
                rows,
                include_header,
                num_env,
                high_res,
                false,
                harmonics,
                allocated,
            );
            if extension_total_len(content.bit_len(), crc_enabled) <= max_total_bytes {
                return Ok(content);
            }
        }
        let content = self.build_candidate(rows, include_header, 1, false, true, None, None);
        if extension_total_len(content.bit_len(), crc_enabled) <= max_total_bytes {
            return Ok(content);
        }
        Err(Error::Mp3Pro(format!(
            "SBR payload needs {} bytes but only {} ancillary bytes are available",
            extension_total_len(content.bit_len(), crc_enabled),
            max_total_bytes
        )))
    }

    /// Build a complete SBR content bitstream that fits within
    /// `max_total_bytes` physical ancillary bytes.
    pub fn build_content_bits(
        &self,
        rows: &[Vec<QmfRow>],
        include_header: bool,
        crc_enabled: bool,
        max_total_bytes: usize,
    ) -> Result<Vec<bool>> {
        Ok(self
            .build_content_bits_packed(rows, include_header, crc_enabled, max_total_bytes)?
            .to_bool_vec())
    }
}

/// Minimal backward-compatible helper used by some tests/tools: emits a
/// compact valid FIXFIX low-resolution packet with zero envelopes.
pub fn build_simple_sbr_content_bits(
    header: &SbrHeader,
    bands: &SbrBandTables,
    mono: bool,
    include_header: bool,
) -> Vec<bool> {
    let enc = SbrEncoder {
        header: header.clone(),
        bands: bands.clone(),
        mono,
    };
    let empty = vec![Vec::new(); if mono { 1 } else { 2 }];
    enc.build_candidate(&empty, include_header, 1, false, true, None, None)
        .to_bool_vec()
}
