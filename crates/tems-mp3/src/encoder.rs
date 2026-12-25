//! mp3 / mp3PRO encoding with status and progress reporting.

use std::io::Write;

use crate::mp3core::frame::{ChannelMode, FrameWalker, Layer, parse_header};
use crate::mp3core::side_info::parse_side_info;
use crate::mp3core::stream_encoder::{
    LSF_L3_BITRATE_LADDER_KBPS, MPEG1_L3_BITRATE_LADDER_KBPS, Mp3Encoder,
};
use crate::mp3core::{QualityPreset, demuxer::side_info_len};

use crate::detect::AudioFlavor;
use crate::error::{Error, Result};
use crate::mp3pro::Mp3ProExtension;
use crate::sbr::encode::{SbrEncoder, select_encoder_header};
use crate::sbr::qmf::{QmfAnalysis64, QmfRow};
use crate::progress::{
    EncodePhase, EncodeProgress, EncodeSummary, ProgressReporter,
};

/// Output format requested from the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Classic MPEG Layer III.
    Mp3,
    /// mp3PRO: MPEG Layer III core at half rate + SBR ancillary extension.
    Mp3Pro,
}

/// Stereo encoding strategy for two-channel input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StereoMode {
    /// Automatic choice: joint stereo for two channels, single channel for mono.
    Auto,
    /// Independent stereo (no mid/side coupling).
    Stereo,
    /// Joint stereo (automatic L/R vs M/S selection).
    JointStereo,
}

/// Options controlling MP3 / mp3PRO encoding.
#[derive(Debug, Clone)]
pub struct EncoderOptions {
    /// Output format.
    pub format: OutputFormat,
    /// Core MP3 bitrate in kbit/s (0 selects a sensible default: 64 kbit/s
    /// stereo / 32 kbit/s mono for mp3PRO, library default for classic MP3).
    pub bitrate_kbps: u32,
    /// Stereo coding strategy.
    pub stereo_mode: StereoMode,
    /// Optional psychoacoustic quality preset (classic encoder path).
    pub quality: Option<QualityPreset>,
    /// Emit a Xing/Info frame (classic MP3; also allowed for mp3PRO and then
    /// the carrier frame is left without SBR extension).
    pub enable_info_frame: bool,
    /// Emit an SBR header in every mp3PRO packet (true) or only when the
    /// first frame is emitted (false, smaller stream).
    pub mp3pro_header_every_frame: bool,
    /// Enable the SBR CRC field in generated mp3PRO extensions.
    pub mp3pro_crc_enabled: bool,
    /// Automatically retry with another compatible core bitrate (searching
    /// the ladder by increasing distance from the requested bitrate) if an
    /// mp3PRO extension does not fit in the frame ancillary area.
    pub auto_adjust_bitrate: bool,
}

impl Default for EncoderOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::Mp3,
            bitrate_kbps: 0,
            stereo_mode: StereoMode::Auto,
            quality: None,
            enable_info_frame: false,
            mp3pro_header_every_frame: false,
            mp3pro_crc_enabled: true,
            auto_adjust_bitrate: true,
        }
    }
}

impl EncoderOptions {
    #[must_use]
    pub fn mp3() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn mp3pro() -> Self {
        Self {
            format: OutputFormat::Mp3Pro,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_bitrate(mut self, bitrate_kbps: u32) -> Self {
        self.bitrate_kbps = bitrate_kbps;
        self
    }

    #[must_use]
    pub fn with_stereo_mode(mut self, mode: StereoMode) -> Self {
        self.stereo_mode = mode;
        self
    }

    #[must_use]
    pub fn with_quality(mut self, quality: QualityPreset) -> Self {
        self.quality = Some(quality);
        self
    }
}

/// Output of an encoding operation.
#[derive(Debug, Clone)]
pub struct EncodeResult {
    /// The complete encoded MP3 / mp3PRO byte stream.
    pub bytes: Vec<u8>,
    /// Final encoding summary.
    pub summary: EncodeSummary,
}

/// Encode interleaved 16-bit PCM into MP3 or mp3PRO.
pub fn encode_pcm(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    mut progress: Option<&mut dyn ProgressReporter>,
) -> Result<EncodeResult> {
    let result = encode_pcm_inner(pcm, sample_rate, channels, options, &mut progress);
    match &result {
        Ok(res) => {
            if let Some(reporter) = progress.as_deref_mut() {
                reporter.completed(&res.summary);
            }
        }
        Err(err) => {
            if let Some(reporter) = progress.as_deref_mut() {
                reporter.failed(&err.to_string());
            }
        }
    }
    result
}

/// Encode interleaved 16-bit PCM and write the result to `writer`.
pub fn encode_pcm_to_writer<W: Write>(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    writer: &mut W,
    progress: Option<&mut dyn ProgressReporter>,
) -> Result<EncodeSummary> {
    let res = encode_pcm(pcm, sample_rate, channels, options, progress)?;
    writer.write_all(&res.bytes)?;
    Ok(res.summary)
}


/// Encode interleaved 16-bit PCM and write the result to a file.
pub fn encode_pcm_to_file<P: AsRef<std::path::Path>>(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    path: P,
    progress: Option<&mut dyn ProgressReporter>,
) -> Result<EncodeSummary> {
    let res = encode_pcm(pcm, sample_rate, channels, options, progress)?;
    std::fs::write(path, &res.bytes)?;
    Ok(res.summary)
}

fn report(progress: &mut Option<&mut dyn ProgressReporter>, value: &EncodeProgress) {
    if let Some(reporter) = progress.as_deref_mut() {
        reporter.report(value);
    }
}

fn encode_pcm_inner(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    progress: &mut Option<&mut dyn ProgressReporter>,
) -> Result<EncodeResult> {
    if channels != 1 && channels != 2 {
        return Err(Error::InvalidOptions(format!(
            "channels must be 1 or 2, got {channels}"
        )));
    }
    if pcm.len() % usize::from(channels) != 0 {
        return Err(Error::InvalidOptions(format!(
            "PCM length {} is not a multiple of {} channels",
            pcm.len(),
            channels
        )));
    }
    let total_frames = (pcm.len() / usize::from(channels)) as u64;
    report(
        progress,
        &EncodeProgress {
            phase: EncodePhase::Preparing,
            samples_done: 0,
            total_samples: Some(total_frames),
            frames_done: 0,
            total_frames: None,
            bytes_written: 0,
            overall_percent: Some(0.0),
        },
    );

    match options.format {
        OutputFormat::Mp3 => encode_classic(pcm, sample_rate, channels, options, progress),
        OutputFormat::Mp3Pro => encode_mp3pro(pcm, sample_rate, channels, options, progress),
    }
}

fn encode_classic(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    progress: &mut Option<&mut dyn ProgressReporter>,
) -> Result<EncodeResult> {
    let bitrate = if options.bitrate_kbps == 0 {
        let default_bps = crate::mp3core::codec_encoder::default_bit_rate(sample_rate);
        default_bps as u32 / 1000
    } else {
        options.bitrate_kbps
    };
    let mut encoder = build_encoder(bitrate, sample_rate, channels, options)?;
    if options.enable_info_frame {
        encoder.enable_info_frame();
    }
    let frame_samples: usize = if sample_rate >= 32_000 { 1152 } else { 576 };
    let chunk_samples = frame_samples * usize::from(channels);
    let total_samples = (pcm.len() / usize::from(channels)) as u64;
    let total_frames_hint = total_samples.div_ceil(frame_samples as u64) + 2;
    let mut done = 0usize;
    for chunk in pcm.chunks(chunk_samples) {
        encoder.push_samples(chunk)?;
        done += chunk.len() / usize::from(channels);
        report(
            progress,
            &EncodeProgress {
                phase: EncodePhase::Encoding,
                samples_done: done as u64,
                total_samples: Some(total_samples),
                frames_done: (done / frame_samples) as u64,
                total_frames: Some(total_frames_hint),
                bytes_written: 0,
                            overall_percent: None,
            },
        );
    }
    report(
        progress,
        &EncodeProgress {
            phase: EncodePhase::Finalizing,
            samples_done: total_samples,
            total_samples: Some(total_samples),
            frames_done: (done / frame_samples) as u64,
            total_frames: Some(total_frames_hint),
            bytes_written: 0,
                    overall_percent: None,
        },
    );
    let mut bytes = Vec::new();
    encoder.finish(&mut bytes)?;
    let frames = FrameWalker::new(&bytes).count() as u64;
    let duration_seconds = if sample_rate > 0 {
        total_samples as f64 / f64::from(sample_rate)
    } else {
        0.0
    };
    let average_bitrate_kbps = if duration_seconds > 0.0 {
        (bytes.len() as f64 * 8.0 / duration_seconds / 1000.0) as f32
    } else {
        0.0
    };
    report(
        progress,
        &EncodeProgress {
            phase: EncodePhase::Finalizing,
            samples_done: total_samples,
            total_samples: Some(total_samples),
            frames_done: frames,
            total_frames: Some(frames),
            bytes_written: bytes.len() as u64,
                    overall_percent: None,
        },
    );
    Ok(EncodeResult {
        summary: EncodeSummary {
            format: AudioFlavor::Mp3,
            output_sample_rate: sample_rate,
            channels,
            samples_in: total_samples,
            frames,
            bytes_written: bytes.len() as u64,
            duration_seconds,
            average_bitrate_kbps,
        },
        bytes,
    })
}

fn encode_mp3pro(
    pcm: &[i16],
    input_sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
    progress: &mut Option<&mut dyn ProgressReporter>,
) -> Result<EncodeResult> {
    let (core_rate, output_rate, input_frames, core_pcm) = match input_sample_rate {
        16_000 | 22_050 | 24_000 => (
            input_sample_rate,
            input_sample_rate * 2,
            (pcm.len() / usize::from(channels)) as u64,
            pcm.to_vec(),
        ),
        32_000 | 44_100 | 48_000 => {
            let core = downsample_2x(pcm, usize::from(channels));
            let frames = (pcm.len() / usize::from(channels)) as u64;
            (input_sample_rate / 2, input_sample_rate, frames, core)
        }
        other => {
            return Err(Error::InvalidOptions(format!(
                "mp3PRO requires 16/22.05/24 kHz core or 32/44.1/48 kHz output sample rate, got {other} Hz"
            )));
        }
    };
    if options.quality.is_some() {
        return Err(Error::Unsupported(
            "quality presets are not supported for mp3PRO core encoding".into(),
        ));
    }
    let requested = if options.bitrate_kbps == 0 {
        if channels == 1 { 32 } else { 64 }
    } else {
        options.bitrate_kbps
    };
    let ladder: &[u32] = if core_rate >= 32_000 {
        &MPEG1_L3_BITRATE_LADDER_KBPS
    } else {
        &LSF_L3_BITRATE_LADDER_KBPS
    };
    let mut candidates: Vec<u32> = Vec::new();
    if let Some(pos) = ladder.iter().position(|&b| b == requested) {
        candidates.push(requested);
        if options.auto_adjust_bitrate {
            let mut rest: Vec<u32> = ladder
                .iter()
                .copied()
                .filter(|&b| b != requested)
                .collect();
            rest.sort_by_key(|&b| (i64::from(b) - i64::from(requested)).abs());
            candidates.extend(rest);
        }
        let _ = pos;
    } else {
        return Err(Error::InvalidOptions(format!(
            "bitrate {requested} kbit/s is not on the MPEG Layer III ladder for {core_rate} Hz; valid: {ladder:?}"
        )));
    }

    let total_input = input_frames;
    let header = select_encoder_header(core_rate, usize::from(channels), requested);
    let mut last_error: Option<Error> = None;
    for &core_bitrate in &candidates {
        let mut encoder = build_encoder(core_bitrate, core_rate, channels, options)?;
        encoder.set_ancillary_reserve_bytes(if channels == 1 { 32 } else { 44 });
        if options.enable_info_frame {
            encoder.enable_info_frame();
        }
        let core_frames_per_mp3 = if core_rate >= 32_000 { 1152 } else { 576 };
        let chunk_samples = core_frames_per_mp3 * usize::from(channels);
        let core_total_frames = (core_pcm.len() / usize::from(channels)) as u64;
        let mut done = 0usize;
        for chunk in core_pcm.chunks(chunk_samples) {
            encoder.push_samples(chunk)?;
            done += chunk.len() / usize::from(channels);
            let scaled_done = if core_total_frames > 0 {
                (done as u64).saturating_mul(input_frames) / core_total_frames
            } else {
                total_input
            };
            let core_fraction = if total_input > 0 {
                scaled_done.min(total_input) as f32 / total_input as f32
            } else {
                0.0
            };
            report(
                progress,
                &EncodeProgress {
                    phase: EncodePhase::Encoding,
                    samples_done: scaled_done.min(total_input),
                    total_samples: Some(total_input),
                    frames_done: 0,
                    total_frames: None,
                    bytes_written: 0,
                    overall_percent: Some(30.0 * core_fraction),
                },
            );
        }
        let mut core_bytes = Vec::new();
        encoder.finish(&mut core_bytes)?;
        match inject_mp3pro_extensions(
            &core_bytes,
            channels == 1,
            &header,
            options.mp3pro_header_every_frame,
            options.mp3pro_crc_enabled,
            pcm,
            input_sample_rate,
            output_rate,
            channels,
            progress,
            total_input,
        ) {
            Ok((bytes, frames)) => {
                let duration_seconds = if input_sample_rate > 0 {
                    total_input as f64 / f64::from(input_sample_rate)
                } else {
                    0.0
                };
                let average_bitrate_kbps = if duration_seconds > 0.0 {
                    (bytes.len() as f64 * 8.0 / duration_seconds / 1000.0) as f32
                } else {
                    0.0
                };
                report(
                    progress,
                    &EncodeProgress {
                        phase: EncodePhase::Finalizing,
                        samples_done: total_input,
                        total_samples: Some(total_input),
                        frames_done: frames,
                        total_frames: Some(frames),
                        bytes_written: bytes.len() as u64,
                        overall_percent: Some(100.0),
                    },
                );
                return Ok(EncodeResult {
                    summary: EncodeSummary {
                        format: AudioFlavor::Mp3Pro,
                        output_sample_rate: output_rate,
                        channels,
                        samples_in: total_input,
                        frames,
                        bytes_written: bytes.len() as u64,
                        duration_seconds,
                        average_bitrate_kbps,
                    },
                    bytes,
                });
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        Error::Unsupported("could not fit mp3PRO SBR extension into any bitrate".into())
    }))
}

fn build_encoder(
    bitrate_kbps: u32,
    sample_rate: u32,
    channels: u16,
    options: &EncoderOptions,
) -> Result<Mp3Encoder> {
    let mode = if channels == 1 {
        ChannelMode::SingleChannel
    } else {
        match options.stereo_mode {
            StereoMode::Stereo => ChannelMode::Stereo,
            StereoMode::Auto | StereoMode::JointStereo => ChannelMode::JointStereo,
        }
    };
    if let Some(preset) = options.quality {
        let plain_mode = if channels == 1 {
            ChannelMode::SingleChannel
        } else {
            ChannelMode::Stereo
        };
        return Ok(Mp3Encoder::new_with_quality_preset(
            bitrate_kbps,
            sample_rate,
            plain_mode,
            preset,
        )?);
    }
    let enc = match (channels, mode) {
        (1, _) => Mp3Encoder::new(bitrate_kbps, sample_rate, ChannelMode::SingleChannel)?,
        (2, ChannelMode::Stereo) => Mp3Encoder::new(bitrate_kbps, sample_rate, ChannelMode::Stereo)?,
        (2, _) => Mp3Encoder::new_joint_stereo_auto(bitrate_kbps, sample_rate)?,
        _ => unreachable!(),
    };
    Ok(enc)
}

fn downsample_2x(pcm: &[i16], channels: usize) -> Vec<i16> {
    let frames = pcm.len() / channels;
    let out_frames = frames.div_ceil(2);
    let mut out = Vec::with_capacity(out_frames * channels);
    for f in 0..out_frames {
        let i0 = (2 * f) * channels;
        let next = (2 * f + 1) * channels;
        for c in 0..channels {
            let a = i32::from(pcm[i0 + c]);
            let b = if next + c < pcm.len() {
                i32::from(pcm[next + c])
            } else {
                a
            };
            out.push(((a + b) / 2) as i16);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn inject_mp3pro_extensions(
    core_bytes: &[u8],
    mono: bool,
    header: &crate::mp3pro::SbrHeader,
    header_every_frame: bool,
    crc_enabled: bool,
    source_pcm: &[i16],
    input_sample_rate: u32,
    output_rate: u32,
    channels: u16,
    progress: &mut Option<&mut dyn ProgressReporter>,
    total_samples: u64,
) -> Result<(Vec<u8>, u64)> {
    let frame_spans: Vec<(usize, usize, Mp3FrameHeaderInfo)> = FrameWalker::new(core_bytes)
        .filter_map(|f| {
            let hdr = parse_header(f.data).ok()?;
            if hdr.layer != Layer::LayerIII {
                return None;
            }
            Some((
                f.offset,
                f.data.len(),
                Mp3FrameHeaderInfo {
                    crc_bytes: usize::from(hdr.crc_protected) * 2,
                    si_len: side_info_len(hdr.version, hdr.channel_count()),
                },
            ))
        })
        .collect();
    if frame_spans.is_empty() {
        return Err(Error::InvalidBitstream(
            "core encoder produced no MPEG frames".into(),
        ));
    }
    let mut out = core_bytes.to_vec();
    let mut extension_frame_count = 0u64;
    let mut header_sent = false;
    let mut audio_index = 0usize;
    let total_frames = frame_spans.len() as u64;
    let mut frames_done = 0u64;
    let mut bytes_done = 0u64;
    let nch = usize::from(channels);
    report(
        progress,
        &EncodeProgress {
            phase: EncodePhase::SbrProcessing,
            samples_done: 0,
            total_samples: Some(total_samples),
            frames_done,
            total_frames: Some(total_frames),
            bytes_written: bytes_done,
            overall_percent: Some(30.0),
        },
    );
    let mut analyses: Vec<QmfAnalysis64> = (0..nch).map(|_| QmfAnalysis64::new()).collect();
    let sbr_encoder = SbrEncoder::new(header.clone(), output_rate, mono)?;
    for (index, (offset, len, info)) in frame_spans.iter().enumerate() {
        let frame = &out[*offset..*offset + *len];
        let hdr = parse_header(frame).map_err(|e| Error::InvalidBitstream(e.to_string()))?;
        let si_start = 4 + info.crc_bytes;
        let si = parse_side_info(&hdr, &frame[si_start..])
            .map_err(|e| Error::InvalidBitstream(e.to_string()))?;
        // Xing/Info / VBRI carrier frame: leave its payload untouched.
        let payload_probe = &frame[si_start + info.si_len..];
        if index == 0
            && (payload_probe.windows(4).any(|w| w == b"Xing" || w == b"Info")
                || payload_probe.windows(4).any(|w| w == b"VBRI"))
        {
            frames_done += 1;
            bytes_done = (*offset + *len) as u64;
            let sbr_fraction = if total_frames > 0 {
                frames_done as f32 / total_frames as f32
            } else {
                0.0
            };
            let sbr_samples_done = if total_frames > 0 {
                total_samples.saturating_mul(frames_done) / total_frames
            } else {
                0
            };
            let sbr_overall = 30.0 + 67.0 * sbr_fraction;
            report(
                progress,
                &EncodeProgress {
                    phase: EncodePhase::SbrProcessing,
                    samples_done: sbr_samples_done,
                    total_samples: Some(total_samples),
                    frames_done,
                    total_frames: Some(total_frames),
                    bytes_written: bytes_done,
                    overall_percent: Some(sbr_overall),
                },
            );
            continue;
        }
        if si.main_data_begin != 0 {
            return Err(Error::Mp3Pro(format!(
                "frame {index}: core encoder produced non-zero main_data_begin; cannot place mp3PRO ancillary block"
            )));
        }
        let mut used_bits = 0usize;
        for gr in 0..usize::from(si.granule_count) {
            for ch in 0..usize::from(si.channels) {
                used_bits += usize::from(si.granules[gr][ch].part2_3_length);
            }
        }
        let main_start = si_start + info.si_len;
        let aux_start = main_start + used_bits.div_ceil(8);
        if aux_start >= *offset + *len {
            return Err(Error::AncillarySpace {
                frame: index,
                needed: 3,
                available: 0,
            });
        }
        let abs_aux = *offset + aux_start;
        let available = *offset + *len - abs_aux;
        let include_header = header_every_frame || !header_sent;
        // Build the full-rate PCM frame corresponding to this MP3 frame and
        // analyze it with the 64-band encoder QMF.
        let mut frame_planar: Vec<Vec<f32>> = vec![vec![0.0f32; 1152]; nch];
        if input_sample_rate == output_rate {
            let start = audio_index * 1152;
            for ch in 0..nch {
                for j in 0..1152 {
                    let src_idx = (start + j) * nch + ch;
                    if let Some(&v) = source_pcm.get(src_idx) {
                        frame_planar[ch][j] = f32::from(v);
                    }
                }
            }
        } else if input_sample_rate.saturating_mul(2) == output_rate {
            let start = audio_index * 576;
            for ch in 0..nch {
                let mut core = [0.0f32; 576];
                for j in 0..576 {
                    let src_idx = (start + j) * nch + ch;
                    if let Some(&v) = source_pcm.get(src_idx) {
                        core[j] = f32::from(v);
                    }
                }
                for j in 0..1152 {
                    let p = j / 2;
                    let a = core[p.min(575)];
                    let b = core[(p + 1).min(575)];
                    frame_planar[ch][j] = if j % 2 == 0 { a } else { 0.5 * (a + b) };
                }
            }
        }
        let mut rows: Vec<Vec<QmfRow>> = Vec::with_capacity(nch);
        for (ch, analysis) in analyses.iter_mut().enumerate() {
            rows.push(analysis.analyze_frame(&frame_planar[ch]));
        }
        let content_bits = match sbr_encoder.build_content_bits_packed(
            &rows,
            include_header,
            crc_enabled,
            available,
        ) {
            Ok(bits) => bits,
            Err(_) => {
                return Err(Error::AncillarySpace {
                    frame: index,
                    needed: 1,
                    available,
                });
            }
        };
        let ext = Mp3ProExtension::build_packed(include_header, mono, &content_bits, crc_enabled)?;
        if ext.len() > available {
            return Err(Error::AncillarySpace {
                frame: index,
                needed: ext.len(),
                available,
            });
        }
        // Only overwrite zero padding, never active core data.
        if out[abs_aux..abs_aux + ext.len()].iter().any(|&b| b != 0) {
            return Err(Error::AncillarySpace {
                frame: index,
                needed: ext.len(),
                available: out[abs_aux..]
                    .iter()
                    .position(|&b| b != 0)
                    .unwrap_or(available),
            });
        }
        out[abs_aux..abs_aux + ext.len()].copy_from_slice(&ext);
        if include_header {
            header_sent = true;
        }
        extension_frame_count += 1;
        audio_index += 1;
        frames_done += 1;
        bytes_done = (*offset + *len) as u64;
        let sbr_fraction = if total_frames > 0 {
            frames_done as f32 / total_frames as f32
        } else {
            0.0
        };
        let sbr_samples_done = if total_frames > 0 {
            total_samples.saturating_mul(frames_done) / total_frames
        } else {
            0
        };
        let sbr_overall = 30.0 + 67.0 * sbr_fraction;
        report(
            progress,
            &EncodeProgress {
                phase: EncodePhase::SbrProcessing,
                samples_done: sbr_samples_done,
                total_samples: Some(total_samples),
                frames_done,
                total_frames: Some(total_frames),
                bytes_written: bytes_done,
                overall_percent: Some(sbr_overall),
            },
        );
    }
    if extension_frame_count == 0 {
        return Err(Error::AncillarySpace {
            frame: 0,
            needed: 1,
            available: 0,
        });
    }
    Ok((out, extension_frame_count))
}

#[derive(Debug, Clone, Copy)]
struct Mp3FrameHeaderInfo {
    crc_bytes: usize,
    si_len: usize,
}

