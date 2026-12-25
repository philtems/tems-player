//! MP3 / mp3PRO decoding built on the embedded `oxideav-mp3` Layer III core,
//! with the complete SBR synthesis chain for mp3PRO streams.

use std::io::Cursor;
use std::path::Path;

use crate::core::{CodecId, CodecParameters, Demuxer, Error as CoreError, Frame, ReadSeek};
use crate::mp3core::Mp3Demuxer;
use crate::mp3core::codec_decoder::make_decoder;
use crate::mp3core::frame::{Layer, parse_header};

use crate::detect::{AudioFlavor, DetectionReport, FileKind, detect};
use crate::error::{Error, Result};
use crate::mp3pro::{SbrHeader, find_extension_in_frame};
use crate::sbr::SbrDecoder;

/// Options controlling decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecoderOptions {
    /// When true (default), mp3PRO streams are decoded through the SBR
    /// synthesis chain (32-band QMF analysis, HF generation, 64-band QMF
    /// synthesis) at twice the core sample rate.
    pub enable_mp3pro: bool,
}

impl Default for DecoderOptions {
    fn default() -> Self {
        Self {
            enable_mp3pro: true,
        }
    }
}

/// Decoded PCM audio and metadata.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    /// Interleaved signed 16-bit PCM samples.
    pub pcm: Vec<i16>,
    /// Output sample rate in Hz (2x core rate for processed mp3PRO).
    pub sample_rate: u32,
    /// Number of interleaved channels (1 or 2).
    pub channels: u16,
    /// Detected flavor of the input stream.
    pub format: AudioFlavor,
    /// Detection report produced from the input bytes.
    pub detection: DetectionReport,
    /// Number of decoded MPEG frames.
    pub frames: usize,
    /// Number of frames with a parsed mp3PRO extension.
    pub extension_frames: usize,
    /// Number of frames synthesized through the full SBR chain.
    pub sbr_frames: usize,
    /// Number of mp3PRO frames that used the 2x interpolation fallback.
    pub fallback_frames: usize,
    /// First SBR header found in an mp3PRO stream.
    pub sbr_header: Option<SbrHeader>,
}

/// Validate that the detected stream is a Layer III flavor we can decode.
fn check_detection(detection: &DetectionReport) -> Result<()> {
    match detection.kind {
        FileKind::Unknown => Err(Error::InvalidBitstream(
            "no valid MPEG audio frame found".into(),
        )),
        FileKind::MpegLayer1 | FileKind::MpegLayer2 => Err(Error::Unsupported(
            "tems-mp3 decodes MPEG Layer III (MP3/mp3PRO), not Layer I/II".into(),
        )),
        FileKind::ClassicMp3 | FileKind::Mp3Pro => Ok(()),
    }
}

/// Decode an MP3 or mp3PRO byte stream to interleaved 16-bit PCM.
pub fn decode(bytes: &[u8], options: &DecoderOptions) -> Result<DecodedAudio> {
    let detection = detect(bytes);
    check_detection(&detection)?;
    decode_prepared(detection, Box::new(Cursor::new(bytes.to_vec())), options)
}

/// Decode a file on disk.
pub fn decode_file<P: AsRef<Path>>(path: P, options: &DecoderOptions) -> Result<DecodedAudio> {
    let bytes = std::fs::read(path)?;
    let detection = detect(&bytes);
    check_detection(&detection)?;
    // Move the file bytes into the demuxer instead of copying them.
    decode_prepared(detection, Box::new(Cursor::new(bytes)), options)
}

fn decode_prepared(
    detection: DetectionReport,
    input: Box<dyn ReadSeek>,
    options: &DecoderOptions,
) -> Result<DecodedAudio> {
    let is_mp3pro = detection.kind == FileKind::Mp3Pro;
    let core_rate = detection.core_sample_rate.unwrap_or(0);
    let channels = detection.channels.unwrap_or(1);
    let mut sample_rate = core_rate;
    let mut output_planes: Vec<Vec<i16>> = vec![Vec::new(); usize::from(channels)];
    let mut sbr_decoder = if is_mp3pro && options.enable_mp3pro {
        SbrDecoder::new(core_rate, usize::from(channels)).ok()
    } else {
        None
    };
    let mut extension_frames = 0usize;
    let mut sbr_frames = 0usize;
    let mut fallback_frames = 0usize;
    let mut frames = 0usize;

    let mut demux = Mp3Demuxer::open_streaming(input)?;
    let params = CodecParameters::audio(CodecId::new("mp3"));
    let mut decoder = make_decoder(&params)?;

    loop {
        let packet = match demux.next_packet() {
            Ok(p) => p,
            Err(CoreError::Eof) => break,
            Err(e) => return Err(Error::Core(e)),
        };
        // Without the open-time index walk the demuxer does not know where
        // a different-layer frame begins; stop at the same boundary the
        // indexed demuxer would have used.
        if parse_header(&packet.data).is_ok_and(|h| h.layer != Layer::LayerIII) {
            break;
        }
        let located_extension = find_extension_in_frame(&packet.data);
        if located_extension.is_some() {
            extension_frames += 1;
        }
        let located_extension = if is_mp3pro && options.enable_mp3pro {
            located_extension
        } else {
            None
        };
        decoder.send_packet(&packet)?;
        let mut frames_from_packet = 0usize;
        loop {
            match decoder.receive_frame() {
                Ok(Frame::Audio(audio)) => {
                    let frame_planar = decode_audio_frame(&audio)?;
                    if is_mp3pro && options.enable_mp3pro {
                        let extension = if frames_from_packet == 0 {
                            located_extension.as_ref()
                        } else {
                            None
                        };
                        let handled = if let (Some(sbr), Some(loc)) =
                            (sbr_decoder.as_mut(), extension)
                        {
                            let ext = &loc.extension;
                            match sbr.decode_frame(
                                &ext.content_bits,
                                ext.header_present,
                                ext.mono,
                                &frame_planar,
                            ) {
                                Ok((pcm, _stats)) => {
                                    sbr_frames += 1;
                                    Some(pcm)
                                }
                                Err(_) => None,
                            }
                        } else {
                            None
                        };
                        match handled {
                            Some(pcm) => append_planar(&mut output_planes, &pcm),
                            None => {
                                let upsampled: Vec<Vec<i16>> = frame_planar
                                    .iter()
                                    .map(|ch| upsample_2x_plane(ch))
                                    .collect();
                                append_planar(&mut output_planes, &upsampled);
                                fallback_frames += 1;
                            }
                        }
                        sample_rate = core_rate.saturating_mul(2);
                    } else {
                        append_planar(&mut output_planes, &frame_planar);
                        if let Some(params) = decoder.output_params() {
                            if let Some(sr) = params.sample_rate {
                                sample_rate = sr;
                            }
                        }
                    }
                    frames += 1;
                    frames_from_packet += 1;
                }
                Ok(Frame::StreamParams(_)) | Ok(_) => {}
                Err(CoreError::NeedMore) | Err(CoreError::Eof) => break,
                Err(e) => return Err(Error::Core(e)),
            }
        }
    }
    if let Ok(()) = decoder.flush() {
        loop {
            match decoder.receive_frame() {
                Ok(Frame::Audio(audio)) => {
                    let frame_planar = decode_audio_frame(&audio)?;
                    if is_mp3pro && options.enable_mp3pro {
                        // Flush should not emit new MP3 frames; handle it like
                        // the fallback path if it ever does.
                        let upsampled: Vec<Vec<i16>> = frame_planar
                            .iter()
                            .map(|ch| upsample_2x_plane(ch))
                            .collect();
                        append_planar(&mut output_planes, &upsampled);
                        fallback_frames += 1;
                        sample_rate = core_rate.saturating_mul(2);
                    } else {
                        append_planar(&mut output_planes, &frame_planar);
                    }
                    frames += 1;
                }
                Ok(Frame::StreamParams(_)) | Ok(_) => {}
                Err(CoreError::NeedMore) | Err(CoreError::Eof) => break,
                Err(e) => return Err(Error::Core(e)),
            }
        }
    }

    if output_planes.first().is_none_or(Vec::is_empty) {
        return Err(Error::InvalidBitstream(
            "decoder produced no PCM samples".into(),
        ));
    }
    let output_channels = output_planes.len() as u16;
    let pcm = interleave_planes(&output_planes, output_channels);
    Ok(DecodedAudio {
        pcm,
        sample_rate,
        channels: output_channels,
        format: if is_mp3pro {
            AudioFlavor::Mp3Pro
        } else {
            AudioFlavor::Mp3
        },
        extension_frames,
        sbr_frames,
        fallback_frames,
        sbr_header: detection
            .mp3pro
            .as_ref()
            .and_then(|m| m.header.clone()),
        detection,
        frames,
    })
}

fn decode_audio_frame(audio: &crate::core::AudioFrame) -> Result<Vec<Vec<i16>>> {
    let mut channels = Vec::with_capacity(audio.data.len());
    for plane in &audio.data {
        if plane.len() % 2 != 0 {
            return Err(Error::InvalidBitstream(
                "decoded PCM plane has odd byte length".into(),
            ));
        }
        channels.push(
            plane
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect(),
        );
    }
    Ok(channels)
}

fn append_planar(dst: &mut Vec<Vec<i16>>, src: &[Vec<i16>]) {
    if dst.len() < src.len() {
        dst.resize_with(src.len(), Vec::new);
    }
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        d.extend_from_slice(s);
    }
}

fn interleave_planes(planes: &[Vec<i16>], channels: u16) -> Vec<i16> {
    let n = planes.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(n * planes.len());
    for i in 0..n {
        for p in planes {
            out.push(p.get(i).copied().unwrap_or(0));
        }
    }
    let _ = channels;
    out
}

fn upsample_2x_plane(input: &[i16]) -> Vec<i16> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(input.len() * 2);
    for i in 0..input.len() {
        let a = i32::from(input[i]);
        let b = i32::from(input[(i + 1).min(input.len() - 1)]);
        out.push(a as i16);
        out.push(((a + b) / 2) as i16);
    }
    out
}


