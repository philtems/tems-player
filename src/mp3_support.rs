//! MP3 and mp3PRO decoding through the local `tems-mp3` crate.
//!
//! Classic MP3 files and mp3PRO files (MPEG Layer III core with the SBR
//! ancillary extension) both use the `.mp3` extension.  The crate's
//! [`tems_mp3::detect`] function inspects the stream and distinguishes the two
//! flavours; mp3PRO is decoded through the full SBR synthesis chain at twice
//! the core sample rate, while classic MP3 is decoded by the same Layer III
//! core.

use anyhow::{anyhow, bail, Result};
use std::path::Path;
use std::sync::Arc;
use tems_mp3::mp3core::frame::FrameWalker;
use tems_mp3::{DetectionReport, FileKind};

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const CHUNK_FRAMES: usize = 4096;

/// Extensions handled by this module.  `.mp3pro` is accepted as an alias in
/// addition to the usual `.mp3` extension.
pub(crate) fn is_source(path: &Path) -> bool {
    matches!(audio_extension(path).as_deref(), Some("mp3" | "mp3pro"))
}

fn payload_and_detection(reader: &SourceReader) -> Result<(Arc<[u8]>, DetectionReport)> {
    let bytes = reader.cached_payload(|| reader.read_all())?;
    let report = tems_mp3::detect(&bytes);
    if !matches!(report.kind, FileKind::ClassicMp3 | FileKind::Mp3Pro) {
        bail!("MP3: no valid MPEG Layer III (MP3/mp3PRO) stream found");
    }
    Ok((bytes, report))
}

fn stream_duration_secs(bytes: &[u8], report: &DetectionReport) -> f64 {
    let Some(core_rate) = report.core_sample_rate.filter(|rate| *rate > 0) else {
        return 0.0;
    };
    let start = report.first_frame_offset.min(bytes.len());
    let mut total_samples = 0u64;
    for frame in FrameWalker::new(&bytes[start..]) {
        total_samples += u64::from(frame.header.samples_per_frame());
    }
    total_samples as f64 / f64::from(core_rate)
}

fn codec_label(report: &DetectionReport) -> &'static str {
    if report.is_mp3pro { "mp3PRO" } else { "MP3" }
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let (bytes, report) = payload_and_detection(reader)?;
    let sample_rate = report
        .output_sample_rate
        .or(report.core_sample_rate)
        .unwrap_or(44_100);
    let channels = u16::from(report.channels.unwrap_or(2));
    let duration_secs = stream_duration_secs(&bytes, &report);
    let file_size = reader.len().unwrap_or(bytes.len() as u64);
    let bitrate = if duration_secs > 0.0 {
        bitrate_for(file_size, duration_secs)
    } else {
        report.first_bitrate_kbps
    };
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: codec_label(&report).to_string(),
        file_size,
        bitrate,
    })
}

pub(crate) fn decode_chunks(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.cached_payload(|| reader.read_all())?;
    let decoded = tems_mp3::decode(&bytes, &tems_mp3::DecoderOptions::default())
        .map_err(|error| anyhow!("tems-mp3: {error}"))?;
    let sample_rate = decoded.sample_rate;
    let channels = decoded.channels.max(1);
    let channel_count = usize::from(channels);
    let total_frames = decoded.pcm.len() / channel_count;
    let mut start = 0;
    while start < total_frames {
        let end = (start + CHUNK_FRAMES).min(total_frames);
        let mut chunk = Vec::with_capacity((end - start) * channel_count);
        for sample in &decoded.pcm[start * channel_count..end * channel_count] {
            chunk.push(f32::from(*sample) / 32_768.0);
        }
        if !on_chunk(chunk) {
            break;
        }
        start = end;
    }
    Ok((sample_rate, channels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_audio_chunks_reader, get_file_info_reader, is_audio_file};

    fn test_tone(sample_rate: u32, samples: usize) -> Vec<i16> {
        (0..samples)
            .map(|index| {
                let phase = index as f32 / sample_rate as f32 * 2.0 * std::f32::consts::PI * 440.0;
                (phase.sin() * 12_000.0) as i16
            })
            .collect()
    }

    fn encode_pro() -> Vec<u8> {
        let pcm = test_tone(44_100, 22_050);
        let options = tems_mp3::EncoderOptions::mp3pro().with_bitrate(32);
        tems_mp3::encode_pcm(&pcm, 44_100, 1, &options, None)
            .unwrap()
            .bytes
    }

    fn encode_classic() -> Vec<u8> {
        let pcm = test_tone(44_100, 22_050);
        let options = tems_mp3::EncoderOptions::mp3().with_bitrate(128);
        tems_mp3::encode_pcm(&pcm, 44_100, 1, &options, None)
            .unwrap()
            .bytes
    }

    #[test]
    fn recognises_relevant_extensions() {
        assert!(is_audio_file(Path::new("track.mp3")));
        assert!(is_audio_file(Path::new("track.mp3pro")));
        assert!(is_source(Path::new("track.MP3")));
        assert!(is_source(Path::new("track.mp3pro")));
        assert!(!is_source(Path::new("track.mp2")));
    }

    #[test]
    fn detects_and_decodes_mp3pro_files() {
        let bytes = encode_pro();
        let report = tems_mp3::detect(&bytes);
        assert!(report.is_mp3pro);
        assert_eq!(report.kind, FileKind::Mp3Pro);
        assert_eq!(report.core_sample_rate, Some(22_050));
        assert_eq!(report.output_sample_rate, Some(44_100));

        for extension in ["mp3", "mp3pro"] {
            let source = Path::new(&format!("track.{extension}")).to_path_buf();
            let reader = SourceReader::from_bytes_for_test(&source, bytes.clone());
            let info = get_file_info_reader(&source, &reader).unwrap();
            assert_eq!(info.codec, "mp3PRO");
            assert_eq!(info.sample_rate, 44_100);
            assert_eq!(info.channels, 1);
            assert!(info.duration_secs > 0.0);

            let mut decoded_samples = 0usize;
            let (sample_rate, channels) = decode_audio_chunks_reader(&source, &reader, |chunk| {
                decoded_samples += chunk.len();
                true
            })
            .unwrap();
            assert_eq!(sample_rate, 44_100);
            assert_eq!(channels, 1);
            assert!(decoded_samples > 0);
        }
    }

    #[test]
    fn detects_and_decodes_classic_mp3_files() {
        let bytes = encode_classic();
        let report = tems_mp3::detect(&bytes);
        assert!(!report.is_mp3pro);
        assert_eq!(report.kind, FileKind::ClassicMp3);

        let source = Path::new("track.mp3");
        let reader = SourceReader::from_bytes_for_test(source, bytes);
        let info = get_file_info_reader(source, &reader).unwrap();
        assert_eq!(info.codec, "MP3");
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.channels, 1);
        assert!(info.duration_secs > 0.0);

        let mut decoded_samples = 0usize;
        let (sample_rate, channels) = decode_audio_chunks_reader(source, &reader, |chunk| {
            decoded_samples += chunk.len();
            true
        })
        .unwrap();
        assert_eq!(sample_rate, 44_100);
        assert_eq!(channels, 1);
        assert!(decoded_samples > 0);
    }
}
