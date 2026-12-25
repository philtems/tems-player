//! OptimFROG (`.ofr`/`.ofs`) decoding through the local `openfrog` crate.
//!
//! The crate decodes OptimFROG files to packed PCM through its `openfrog::Decoder`.
//! This module converts those samples to the interleaved `f32` [-1, 1] format
//! used by the rest of the player. Remote sources (SFTP/WebDAV/YouTube) are
//! materialised to a temporary file because the decoder opens filesystem paths.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const CHUNK_POINTS: u32 = 4096;

static TEMP_OPENFROG_FILE_ID: AtomicUsize = AtomicUsize::new(0);

/// Extensions always handled by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    matches!(audio_extension(path).as_deref(), Some("ofr" | "ofs"))
}

/// Local path (or temporary copy of a remote source) that stays alive while
/// the OptimFROG decoder reads from it.
struct OpenfrogInput {
    path: PathBuf,
    temporary_path: Option<PathBuf>,
}

impl OpenfrogInput {
    fn from_reader(path: &Path, reader: &SourceReader) -> Result<Self> {
        if !reader.is_remote() {
            return Ok(Self {
                path: path.to_path_buf(),
                temporary_path: None,
            });
        }
        let extension = audio_extension(path).unwrap_or_else(|| "ofr".to_string());
        let temporary_path = std::env::temp_dir().join(format!(
            "tems-player-openfrog-{}-{}.{}",
            std::process::id(),
            TEMP_OPENFROG_FILE_ID.fetch_add(1, Ordering::Relaxed),
            extension
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .with_context(|| {
                format!(
                    "OptimFROG: could not create temporary file {}",
                    temporary_path.display()
                )
            })?;
        if let Err(error) = file.write_all(&reader.read_all()?) {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error.into());
        }
        Ok(Self {
            path: temporary_path.clone(),
            temporary_path: Some(temporary_path),
        })
    }

    fn open_decoder(&self) -> Result<openfrog::Decoder> {
        openfrog::Decoder::open(&self.path).map_err(|error| anyhow::anyhow!("OptimFROG: {error}"))
    }
}

impl Drop for OpenfrogInput {
    fn drop(&mut self) {
        if let Some(path) = &self.temporary_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let input = OpenfrogInput::from_reader(path, reader)?;
    let decoder = input.open_decoder()?;
    let info = decoder.info();
    let sample_rate = info.sample_rate.max(1);
    let duration_secs = if info.length_ms > 0 {
        info.duration_seconds()
    } else {
        info.no_points as f64 / sample_rate as f64
    };
    let file_size = reader.len().unwrap_or(0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels: info.channels.min(u16::MAX as u32) as u16,
        duration_secs,
        codec: "OptimFROG".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn openfrog_pcm_to_f32(bytes: &[u8], sample_type: openfrog::SampleType) -> Result<Vec<f32>> {
    let bytes_per_sample = sample_type.bytes_per_sample();
    if bytes_per_sample == 0 || bytes.len() % bytes_per_sample != 0 {
        bail!(
            "OptimFROG: invalid PCM buffer for sample type {}",
            sample_type.name()
        );
    }
    let samples = match sample_type {
        openfrog::SampleType::Uint8 => bytes
            .iter()
            .map(|&byte| (f32::from(byte) - 128.0) / 128.0)
            .collect(),
        openfrog::SampleType::Sint8 => bytes
            .iter()
            .map(|&byte| f32::from(byte as i8) / 128.0)
            .collect(),
        openfrog::SampleType::Uint16 => bytes
            .chunks_exact(2)
            .map(|chunk| {
                (f32::from(u16::from_le_bytes([chunk[0], chunk[1]])) - 32_768.0) / 32_768.0
            })
            .collect(),
        openfrog::SampleType::Sint16 => bytes
            .chunks_exact(2)
            .map(|chunk| f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / 32_768.0)
            .collect(),
        openfrog::SampleType::Uint24 => bytes
            .chunks_exact(3)
            .map(|chunk| {
                let raw =
                    u32::from(chunk[0]) | (u32::from(chunk[1]) << 8) | (u32::from(chunk[2]) << 16);
                (raw as f32 - 8_388_608.0) / 8_388_608.0
            })
            .collect(),
        openfrog::SampleType::Sint24 => bytes
            .chunks_exact(3)
            .map(|chunk| {
                let raw =
                    i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
                let value = (raw << 8) >> 8;
                value as f32 / 8_388_608.0
            })
            .collect(),
        openfrog::SampleType::Uint32 => bytes
            .chunks_exact(4)
            .map(|chunk| {
                let raw = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                raw.wrapping_sub(0x8000_0000) as i32 as f32 / 2_147_483_648.0
            })
            .collect(),
        openfrog::SampleType::Sint32 => bytes
            .chunks_exact(4)
            .map(|chunk| {
                i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f32
                    / 2_147_483_648.0
            })
            .collect(),
        openfrog::SampleType::Float32_1 => bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
        openfrog::SampleType::Float32_16 => bytes
            .chunks_exact(4)
            .map(|chunk| {
                f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) / 32_768.0
            })
            .collect(),
        openfrog::SampleType::Float32_24 => bytes
            .chunks_exact(4)
            .map(|chunk| {
                f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) / 8_388_608.0
            })
            .collect(),
    };
    Ok(samples)
}

/// Decode an OptimFROG source, streaming normalized `f32` chunks to `on_chunk`.
pub(crate) fn decode_chunks(
    path: &Path,
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let input = OpenfrogInput::from_reader(path, reader)?;
    let mut decoder = input.open_decoder()?;
    let info = decoder.info().clone();
    let sample_type = info.sample_type_enum().ok_or_else(|| {
        anyhow::anyhow!(
            "OptimFROG: unsupported sample type '{}'",
            info.sample_type
        )
    })?;
    let sample_rate = info.sample_rate.max(1);
    let channels = info.channels.min(u16::MAX as u32) as u16;
    loop {
        let pcm = decoder
            .read_points(CHUNK_POINTS, false)
            .map_err(|error| anyhow::anyhow!("OptimFROG: {error}"))?;
        if pcm.is_empty() {
            break;
        }
        let samples = openfrog_pcm_to_f32(&pcm, sample_type)?;
        if !samples.is_empty() && !on_chunk(samples) {
            break;
        }
    }
    Ok((sample_rate, channels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openfrog::{AudioFormat, SampleType};

    fn encoded_test_stream(sample_type: SampleType) -> (Vec<u8>, usize) {
        let channels = 2u32;
        let sample_rate = 8_000u32;
        let frames = 1_600usize;
        let format = AudioFormat::new(channels, sample_rate, sample_type).unwrap();
        let bytes_per_sample = format.bytes_per_sample();
        let mut pcm = Vec::with_capacity(frames * channels as usize * bytes_per_sample);
        for frame in 0..frames {
            for channel in 0..channels {
                let value = ((frame as f32 * 0.03 + channel as f32 * 0.5).sin() * 0.25)
                    * ((1i64 << (format.bits_per_sample() - 1)) as f32);
                let value = value.round() as i64;
                match sample_type {
                    SampleType::Sint16 => pcm.extend_from_slice(&(value as i16).to_le_bytes()),
                    SampleType::Uint16 => {
                        pcm.extend_from_slice(&((value + 32_768) as u16).to_le_bytes())
                    }
                    _ => unreachable!(),
                }
            }
        }
        let encoded = openfrog::encode_pcm(format, &pcm).unwrap();
        (encoded, frames * channels as usize)
    }

    #[test]
    fn recognises_optimfrog_extensions() {
        assert!(is_source(Path::new("track.ofr")));
        assert!(is_source(Path::new("track.OFS")));
        assert!(!is_source(Path::new("track.ogg")));
    }

    #[test]
    fn sample_types_are_converted_to_normalized_f32() {
        let samples = openfrog_pcm_to_f32(&[0x00, 0x40, 0x00, 0xc0], SampleType::Sint16).unwrap();
        assert!((samples[0] - 0.5).abs() < 0.0001);
        assert!((samples[1] + 0.5).abs() < 0.0001);

        let samples =
            openfrog_pcm_to_f32(&[0x00, 0x00, 0x40, 0x00, 0x00, 0x80], SampleType::Sint24)
                .unwrap();
        assert!((samples[0] - 0.5).abs() < 0.0001);
        assert!((samples[1] + 1.0).abs() < 0.0001);

        let samples = openfrog_pcm_to_f32(&[0x00, 0x80, 0x00, 0x00], SampleType::Uint16).unwrap();
        assert!(samples[0].abs() < 0.0001);
        let samples = openfrog_pcm_to_f32(&[0x00, 0x00, 0x00, 0x80], SampleType::Uint32).unwrap();
        assert!(samples[0].abs() < 0.0001);
    }

    #[test]
    fn optimfrog_files_are_probed_streamed_and_loaded() {
        for sample_type in [SampleType::Sint16, SampleType::Uint16] {
            let (bytes, total_samples) = encoded_test_stream(sample_type);
            let source = Path::new("track.ofr");
            let reader = SourceReader::from_bytes_for_test(source, bytes);

            let info = get_info(source, &reader).unwrap();
            assert_eq!(info.codec, "OptimFROG");
            assert_eq!(info.sample_rate, 8_000);
            assert_eq!(info.channels, 2);
            assert!((info.duration_secs - total_samples as f64 / 16_000.0).abs() < 0.001);

            let mut decoded_samples = 0usize;
            let (sample_rate, channels) = decode_chunks(source, &reader, |chunk| {
                decoded_samples += chunk.len();
                true
            })
            .unwrap();
            assert_eq!(sample_rate, 8_000);
            assert_eq!(channels, 2);
            assert_eq!(decoded_samples, total_samples);

            let mut stopped_calls = 0usize;
            let _ = decode_chunks(source, &reader, |_| {
                stopped_calls += 1;
                false
            })
            .unwrap();
            assert_eq!(stopped_calls, 1);
        }
    }
}
