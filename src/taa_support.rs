//! TeMS Advanced Audio (`.taa`) decoding through the local `taa` crate.
//!
//! TAA is an MDCT codec with its own mono/stereo container.  The crate
//! exposes the stream header and a raw 16-bit PCM decoder, so this module
//! converts the decoded samples to the interleaved `f32` [-1, 1] format used
//! by the rest of the player.

use anyhow::{bail, Result};
use std::io::{self, Write};
use std::path::Path;

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const CHUNK_FRAMES: usize = 4096;

/// Extensions always handled by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("taa")
}

fn stream_header(reader: &SourceReader) -> Result<taa::container::StreamHeader> {
    taa::container::read_stream_header(&mut reader.open_read()?)
        .map_err(|error| anyhow::anyhow!("TAA: {error}"))
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let header = stream_header(reader)?;
    let sample_rate = header.sample_rate.max(1);
    let duration_secs = header.total_samples as f64 / sample_rate as f64;
    let file_size = reader.len().unwrap_or(0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels: u16::from(header.channels),
        duration_secs,
        codec: "TAA".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

/// `Write` sink that turns the decoder's little-endian `i16` PCM into
/// interleaved `f32` chunks.  Returning an I/O error once the callback asks
/// to stop aborts decoding instead of silently consuming the rest of the
/// file.
struct PcmChunkWriter<F> {
    channels: usize,
    pending: Vec<f32>,
    on_chunk: F,
    stopped: bool,
}

impl<F> PcmChunkWriter<F>
where
    F: FnMut(Vec<f32>) -> bool,
{
    fn new(channels: usize, on_chunk: F) -> Self {
        Self {
            channels: channels.max(1),
            pending: Vec::new(),
            on_chunk,
            stopped: false,
        }
    }

    fn flush_pending(&mut self) -> bool {
        if self.pending.is_empty() {
            return true;
        }
        let chunk = std::mem::take(&mut self.pending);
        (self.on_chunk)(chunk)
    }
}

fn stopped_error() -> io::Error {
    // `Write::write_all` retries `ErrorKind::Interrupted` forever.  Use a
    // non-retryable kind so cancelling a decoder aborts it promptly instead of
    // spinning in `write_all`.
    io::Error::new(io::ErrorKind::Other, "playback stopped")
}

impl<F> Write for PcmChunkWriter<F>
where
    F: FnMut(Vec<f32>) -> bool,
{
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.stopped {
            return Err(stopped_error());
        }
        // The TAA decoder writes whole frames, so each buffer contains a
        // multiple of two bytes.
        for sample in buffer.chunks_exact(2) {
            self.pending
                .push(i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32_768.0);
        }
        let chunk_samples = CHUNK_FRAMES * self.channels;
        while self.pending.len() >= chunk_samples {
            let rest = self.pending.split_off(chunk_samples);
            let chunk = std::mem::replace(&mut self.pending, rest);
            if !(self.on_chunk)(chunk) {
                self.stopped = true;
                return Err(stopped_error());
            }
        }
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn decode_chunks(
    reader: &SourceReader,
    on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let header = stream_header(reader)?;
    let channels = usize::from(header.channels);
    if !(1..=2).contains(&channels) {
        bail!("TAA: unsupported channel count {}", header.channels);
    }

    let mut writer = PcmChunkWriter::new(channels, on_chunk);
    let result = taa::container::decode_pcm_with_progress(reader.open_read()?, &mut writer, |_| {});
    match result {
        Ok(_) => {
            if !writer.stopped {
                writer.flush_pending();
            }
        }
        Err(error) if writer.stopped => {
            // The callback aborted playback; the I/O error is expected.
            let _ = error;
        }
        Err(error) => return Err(anyhow::anyhow!("TAA: {error}")),
    }

    Ok((header.sample_rate.max(1), channels as u16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use taa::{encode_pcm, PcmFormat};

    fn encoded_test_stream() -> Vec<u8> {
        let mut samples = Vec::with_capacity(2_400 * 2);
        for frame in 0..2_400 {
            let phase = frame as f32 * 0.03;
            for channel in 0..2 {
                let value = (phase + channel as f32 * 0.5).sin() * 0.25;
                samples.push((value * 32_768.0) as i16);
            }
        }
        let mut bytes = Vec::new();
        encode_pcm(&samples, PcmFormat::new(48_000, 2), 128_000, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn taa_round_trip_decodes() {
        let bytes = encoded_test_stream();
        let path = Path::new("roundtrip.taa");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "TAA");
        assert_eq!(info.sample_rate, 48_000);
        assert_eq!(info.channels, 2);
        assert!(info.duration_secs > 0.0);

        let mut count = 0;
        let (rate, channels) = decode_chunks(&reader, |chunk| {
            count += chunk.len();
            true
        })
        .unwrap();
        assert_eq!((rate, channels), (48_000, 2));
        assert!(count > 0);
    }

    #[test]
    fn stopping_the_callback_ends_decoding_cleanly() {
        let bytes = encoded_test_stream();
        let path = Path::new("roundtrip.taa");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        let mut calls = 0;
        let (rate, channels) = decode_chunks(&reader, |_| {
            calls += 1;
            false
        })
        .unwrap();
        assert_eq!((rate, channels), (48_000, 2));
        assert_eq!(calls, 1);
    }

    #[test]
    fn cancelling_mid_stream_does_not_spin_in_write_all() {
        // The test stream is shorter than one output chunk, so exercise the
        // cancellation path directly through the writer used by the decoder.
        let mut calls = 0;
        let mut writer = PcmChunkWriter::new(2, |_| {
            calls += 1;
            false
        });
        let bytes = vec![0u8; CHUNK_FRAMES * 2 * 2];
        assert!(writer.write_all(&bytes).is_err());
        assert!(writer.stopped);
        assert_eq!(calls, 1);
    }
}
