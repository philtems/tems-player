//! Ogg-encapsulated CELT decoding through the pure-Rust `celt-rs` crate.
//!
//! CELT is the low-delay transform codec that became the core of Opus.  The
//! local `celt-rs` crate provides both the Ogg demuxer and the decoder, so the
//! player no longer depends on an external CELT implementation.  Files using
//! the `.celt` extension are handled here directly; `.ogg`/`.oga` containers
//! are routed here when their first logical stream is a CELT stream.

use anyhow::{anyhow, Context, Result};
use celt::{CeltHeader, DecoderConfig};
use std::io::BufReader;
use std::path::Path;

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const CHUNK_FRAMES: usize = 4096;

/// Extensions always handled by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("celt")
}

/// Returns `true` when `reader` starts with an Ogg page whose first packet is
/// a CELT identification header.
pub(crate) fn contains_ogg_stream(reader: &SourceReader) -> bool {
    let Ok(source) = reader.open_read() else {
        return false;
    };
    let mut ogg = celt::ogg::OggReader::new(BufReader::new(source));
    // The CELT header normally starts the first logical stream.  A small scan
    // also tolerates a leading skeleton stream without reading the whole file.
    for _ in 0..4 {
        match ogg.next_packet() {
            Ok(Some(packet)) => {
                if CeltHeader::is_celt_packet(&packet.data) {
                    return true;
                }
            }
            _ => break,
        }
    }
    false
}

struct CeltStream {
    sample_rate: u32,
    channels: u16,
    frame_size: usize,
    final_granule: Option<u64>,
    packets: Vec<Vec<u8>>,
}

fn celt_stream(reader: &SourceReader) -> Result<CeltStream> {
    let source = reader.open_read()?;
    let mut ogg = celt::ogg::OggReader::new(BufReader::new(source));
    let mut stream_serial = None;
    let mut header = None;
    let mut extra_headers_left = 0u32;
    let mut comments_read = false;
    let mut final_granule = None;
    let mut packets = Vec::new();

    while let Some(packet) = ogg
        .next_packet()
        .map_err(|error| anyhow!("CELT: {error}"))?
    {
        match stream_serial {
            None => {
                if CeltHeader::is_celt_packet(&packet.data) {
                    let parsed = CeltHeader::from_bytes(&packet.data)
                        .map_err(|error| anyhow!("CELT: {error}"))?;
                    extra_headers_left = parsed.extra_headers;
                    stream_serial = Some(packet.serial);
                    header = Some(parsed);
                }
            }
            Some(serial) => {
                if packet.serial != serial {
                    continue;
                }
                if let Some(granule) = packet.granule {
                    final_granule = Some(granule);
                }
                if !comments_read {
                    comments_read = true;
                    continue;
                }
                if extra_headers_left > 0 {
                    extra_headers_left -= 1;
                    continue;
                }
                packets.push(packet.data);
            }
        }
    }

    let header = header.context("CELT: missing identification header")?;
    Ok(CeltStream {
        sample_rate: header.sample_rate,
        channels: header.channels,
        frame_size: header.frame_size,
        final_granule,
        packets,
    })
}

fn duration_secs(stream: &CeltStream) -> f64 {
    stream
        .final_granule
        .filter(|&granule| granule > 0)
        .map(|granule| granule as f64 / stream.sample_rate.max(1) as f64)
        .unwrap_or_else(|| {
            stream.packets.len() as f64 * stream.frame_size as f64
                / stream.sample_rate.max(1) as f64
        })
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let stream = celt_stream(reader)?;
    let duration_secs = duration_secs(&stream);
    let file_size = reader.len().unwrap_or(0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: stream.sample_rate,
        channels: stream.channels,
        duration_secs,
        codec: "CELT".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

pub(crate) fn decode_chunks(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let stream = celt_stream(reader)?;
    let channels = stream.channels as usize;
    let config = DecoderConfig::new(stream.sample_rate, stream.channels, stream.frame_size);
    let mut decoder = celt::Decoder::new(config).map_err(|error| anyhow!("CELT: {error}"))?;
    let mut pcm = vec![0f32; stream.frame_size * channels];
    let mut lost_pcm = vec![0i16; stream.frame_size * channels];

    // The reference decoder discards the codec delay at the start of the
    // stream.  The final granule then gives the number of real samples to keep
    // once that lookahead has been removed.
    let mut skip = decoder.lookahead() * channels;
    let mut remaining = stream
        .final_granule
        .filter(|&granule| granule > 0)
        .map(|granule| granule as usize * channels);
    let mut pending = Vec::with_capacity(CHUNK_FRAMES * channels);
    let chunk_samples = CHUNK_FRAMES * channels;
    let mut stopped = false;

    for packet in &stream.packets {
        let samples = if packet.is_empty() {
            let samples = decoder
                .decode_lost(&mut lost_pcm)
                .map_err(|error| anyhow!("CELT: {error}"))?;
            for (sample, &lost) in pcm.iter_mut().zip(&lost_pcm[..samples * channels]) {
                *sample = lost as f32 / 32_768.0;
            }
            samples
        } else {
            decoder
                .decode_float(packet, &mut pcm)
                .map_err(|error| anyhow!("CELT: {error}"))?
        };
        let mut frame = &pcm[..samples * channels];

        if skip > 0 {
            let discarded = skip.min(frame.len());
            frame = &frame[discarded..];
            skip -= discarded;
        }
        if frame.is_empty() {
            continue;
        }

        let allowed = remaining.map_or(frame.len(), |left| left.min(frame.len()));
        pending.extend_from_slice(&frame[..allowed]);
        if let Some(left) = remaining.as_mut() {
            *left -= allowed;
        }

        while pending.len() >= chunk_samples {
            let chunk = pending.drain(..chunk_samples).collect();
            if !on_chunk(chunk) {
                stopped = true;
                break;
            }
        }
        if stopped || remaining == Some(0) {
            break;
        }
    }

    if !stopped && !pending.is_empty() {
        on_chunk(pending);
    }

    Ok((stream.sample_rate, stream.channels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded_test_stream() -> Vec<u8> {
        let config = celt::EncoderConfig::new(48_000, 2, 960);
        let mut pcm = Vec::with_capacity(5 * 960 * 2);
        for frame in 0..5 {
            for index in 0..960 {
                let phase = (frame * 960 + index) as f32 * 0.02;
                for channel in 0..2 {
                    let value = (phase + channel as f32 * 0.5).sin() * 0.25;
                    pcm.push((value * 32_768.0) as i16);
                }
            }
        }
        let mut bytes = Vec::new();
        celt::encode_ogg(config, &pcm, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn celt_ogg_round_trip_decodes() {
        let bytes = encoded_test_stream();
        let path = Path::new("roundtrip.celt");
        let reader = SourceReader::from_bytes_for_test(path, bytes.clone());
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "CELT");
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
    fn detects_celt_in_an_ogg_container() {
        let bytes = encoded_test_stream();
        let path = Path::new("roundtrip.ogg");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        assert!(contains_ogg_stream(&reader));
    }
}
