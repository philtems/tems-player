//! Tiny WAV reader/writer used by the examples.
//!
//! Supports 16-bit PCM only, which is the format used by the CELT tools.

#![allow(dead_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub fn read_wav(path: impl AsRef<Path>) -> Result<(Vec<i16>, u16, u32), String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12usize;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits = 0u16;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if pos + size > bytes.len() {
            return Err("truncated WAV chunk".into());
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err("short fmt chunk".into());
                }
                let format = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
                if format != 1 {
                    return Err(format!("unsupported WAV format {format} (PCM expected)"));
                }
                channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
                sample_rate = u32::from_le_bytes([
                    bytes[pos + 4],
                    bytes[pos + 5],
                    bytes[pos + 6],
                    bytes[pos + 7],
                ]);
                bits = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
            }
            b"data" => data = Some(&bytes[pos..pos + size]),
            _ => {}
        }
        pos += size;
        if size % 2 == 1 {
            pos += 1; // chunks are word-aligned
        }
    }
    if channels == 0 || sample_rate == 0 {
        return Err("missing fmt chunk".into());
    }
    if bits != 16 {
        return Err(format!("unsupported sample size: {bits} bits (16 expected)"));
    }
    let data = data.ok_or("missing data chunk")?;
    let samples = data
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    Ok((samples, channels, sample_rate))
}

pub fn write_wav(
    path: impl AsRef<Path>,
    samples: &[i16],
    channels: u16,
    sample_rate: u32,
) -> Result<(), String> {
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    let data_len = (samples.len() * 2) as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    let byte_rate = sample_rate * channels as u32 * 2;
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    let mut file = File::create(path).map_err(|e| e.to_string())?;
    file.write_all(&out).map_err(|e| e.to_string())
}
