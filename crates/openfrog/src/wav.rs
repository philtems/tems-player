#![forbid(unsafe_code)]
use std::path::Path;

use crate::decoder::Decoder;
use crate::encoder::{encode_pcm_with_progress, EncoderConfig};
use crate::preset::CompressionPreset;
use crate::error::{Error, Result};
use crate::format::{AudioFormat, SampleType};
use crate::progress::EncodeStatus;

struct WavInfo {
    format: AudioFormat,
    data_offset: usize,
    data_len: usize,
}

fn parse_wav(wav: &[u8]) -> Result<WavInfo> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(Error::InvalidData("not a RIFF/WAVE file".into()));
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u32, u16, u16)> = None;
    let mut data: Option<(usize, usize)> = None;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let body = pos + 8;
        if body.checked_add(size).map_or(true, |end| end > wav.len()) {
            if data.is_some() && fmt.is_some() {
                // Trailing non-chunk junk (or a truncated extra chunk) is kept
                // in the TAIL block rather than rejected.
                break;
            }
            return Err(Error::InvalidData("truncated WAV chunk".into()));
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err(Error::InvalidData("WAV fmt chunk is too small".into()));
                }
                let tag = u16::from_le_bytes([wav[body], wav[body + 1]]);
                let channels = u16::from_le_bytes([wav[body + 2], wav[body + 3]]);
                let rate = u32::from_le_bytes([wav[body + 4], wav[body + 5], wav[body + 6], wav[body + 7]]);
                let bits = u16::from_le_bytes([wav[body + 14], wav[body + 15]]);
                fmt = Some((tag, rate, channels, bits));
            }
            b"data" => {
                data = Some((body, size));
                // Keep scanning only if fmt comes after data (rare but valid).
            }
            _ => {}
        }
        pos = body + size + (size & 1);
    }
    let (tag, rate, channels, bits) = fmt.ok_or_else(|| Error::InvalidData("WAV has no fmt chunk".into()))?;
    let (data_offset, data_len) = data.ok_or_else(|| Error::InvalidData("WAV has no data chunk".into()))?;
    if tag != 1 {
        return Err(Error::Unsupported(format!("unsupported WAV format tag {tag}")));
    }
    let sample_type = match bits {
        8 => SampleType::Uint8,
        16 => SampleType::Sint16,
        24 => SampleType::Sint24,
        32 => SampleType::Sint32,
        _ => return Err(Error::Unsupported(format!("unsupported WAV bit depth {bits}"))),
    };
    let format = AudioFormat::new(channels as u32, rate, sample_type)?;
    Ok(WavInfo {
        format,
        data_offset,
        data_len,
    })
}

/// Encode a RIFF/WAVE file to OptimFROG, preserving its header as the HEAD block
/// and anything after the PCM data as the TAIL block.
pub fn encode_wav_with_progress<F: FnMut(&EncodeStatus)>(
    wav: &[u8],
    config: EncoderConfig,
    callback: F,
) -> Result<Vec<u8>> {
    let info = parse_wav(wav)?;
    let data_end = info.data_offset + info.data_len;
    let header = &wav[..info.data_offset];
    let pcm = &wav[info.data_offset..data_end];
    let tail = &wav[data_end..];
    encode_pcm_with_progress(info.format, header, pcm, tail, config, callback)
}

/// Encode a RIFF/WAVE file to OptimFROG bytes.
pub fn encode_wav(wav: &[u8]) -> Result<Vec<u8>> {
    encode_wav_with_progress(wav, EncoderConfig::default(), |_| {})
}

/// Encode a RIFF/WAVE file to OptimFROG bytes using a compression preset.
pub fn encode_wav_with_preset(wav: &[u8], preset: CompressionPreset) -> Result<Vec<u8>> {
    encode_wav_with_progress(wav, EncoderConfig::with_preset(preset), |_| {})
}

/// Encode a WAV file on disk into an OFR byte vector.
pub fn encode_wav_file<P: AsRef<Path>>(path: P) -> Result<Vec<u8>> {
    let data = std::fs::read(path)?;
    encode_wav(&data)
}

/// Decode an OptimFROG file into a WAV file (uses the stored HEAD/TAIL blocks,
/// or synthesizes a standard PCM WAV header when the file has no header).
pub fn decode_wav<P: AsRef<Path>>(path: P) -> Result<Vec<u8>> {
    let mut dec = Decoder::open(path)?;
    let head = dec.read_head()?;
    let pcm = dec.read_all(false)?;
    let tail = dec.read_tail()?;
    if head.is_empty() {
        let info = dec.info().clone();
        let sample_type = info.sample_type_enum().ok_or_else(|| {
            Error::Unsupported(format!("unsupported sample type {}", info.sample_type))
        })?;
        let mut out = make_wav_header(&AudioFormat {
            channels: info.channels,
            sample_rate: info.sample_rate,
            sample_type,
        }, pcm.len() as u32);
        out.extend_from_slice(&pcm);
        out.extend_from_slice(&tail);
        Ok(out)
    } else {
        let mut out = Vec::with_capacity(head.len() + pcm.len() + tail.len());
        out.extend_from_slice(&head);
        out.extend_from_slice(&pcm);
        out.extend_from_slice(&tail);
        Ok(out)
    }
}

pub fn make_wav_header(format: &AudioFormat, data_len: u32) -> Vec<u8> {
    let channels = format.channels as u16;
    let bits = format.bits_per_sample() as u16;
    let block_align = channels * (bits / 8);
    let byte_rate = format.sample_rate * block_align as u32;
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&format.sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out
}
