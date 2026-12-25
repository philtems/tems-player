//! Minimal 16-bit PCM WAV reader/writer.
//!
//! Bonk only ever handles 16-bit PCM WAV files, so this module implements just
//! that subset (while still skipping unknown RIFF chunks when reading).

use std::io::{Read, Write};

use crate::{Error, Result};

/// Format information for a 16-bit PCM WAV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub total_samples: u64,
}

fn read_u16<R: Read>(reader: &mut R) -> Result<u16> {
    let mut bytes = [0u8; 2];
    reader.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32<R: Read>(reader: &mut R) -> Result<u32> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn skip<R: Read>(reader: &mut R, mut count: u64, buffer: &mut [u8]) -> Result<()> {
    while count > 0 {
        let take = count.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..take])?;
        count -= take as u64;
    }
    Ok(())
}

/// Read a 16-bit PCM WAV file.
///
/// Unknown chunks are skipped. The returned samples are interleaved and in
/// little-endian host order (as `i16`).
pub fn read_wav<R: Read>(mut reader: R) -> Result<(WavInfo, Vec<i16>)> {
    let mut header = [0u8; 12];
    reader.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(Error::InvalidHeader("file is not a RIFF/WAVE file"));
    }

    let mut fmt: Option<(u16, u16, u32, u16)> = None; // format, channels, rate, bits
    let mut data: Option<Vec<u8>> = None;
    let mut skip_buffer = [0u8; 8192];

    loop {
        let mut chunk_id = [0u8; 4];
        match reader.read_exact(&mut chunk_id) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error.into()),
        }
        let chunk_size = read_u32(&mut reader)?;
        let padded_size = u64::from(chunk_size) + u64::from(chunk_size & 1);

        if &chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err(Error::InvalidHeader("WAV fmt chunk is too short"));
            }
            let format = read_u16(&mut reader)?;
            let channels = read_u16(&mut reader)?;
            let sample_rate = read_u32(&mut reader)?;
            let _byte_rate = read_u32(&mut reader)?;
            let _block_align = read_u16(&mut reader)?;
            let bits_per_sample = read_u16(&mut reader)?;

            let remaining = u64::from(chunk_size) - 16;
            skip(&mut reader, remaining, &mut skip_buffer)?;
            if chunk_size & 1 != 0 {
                skip(&mut reader, 1, &mut skip_buffer)?;
            }

            fmt = Some((format, channels, sample_rate, bits_per_sample));
        } else if &chunk_id == b"data" {
            let mut bytes = vec![0u8; chunk_size as usize];
            reader.read_exact(&mut bytes)?;
            if chunk_size & 1 != 0 {
                skip(&mut reader, 1, &mut skip_buffer)?;
            }
            data = Some(bytes);
        } else {
            skip(&mut reader, padded_size, &mut skip_buffer)?;
        }
    }

    let (format, channels, sample_rate, bits_per_sample) =
        fmt.ok_or(Error::InvalidHeader("WAV file has no fmt chunk"))?;
    let data = data.ok_or(Error::InvalidHeader("WAV file has no data chunk"))?;

    // 1 = PCM, 0xFFFE = WAVE_FORMAT_EXTENSIBLE. In both cases Bonk only
    // supports 16-bit integer samples.
    if format != 1 && format != 0xFFFE {
        return Err(Error::InvalidHeader("only PCM WAV files are supported"));
    }
    if bits_per_sample != 16 {
        return Err(Error::InvalidHeader("only 16-bit WAV files are supported"));
    }
    if channels == 0 {
        return Err(Error::InvalidHeader("WAV file has zero channels"));
    }
    if data.len() % 2 != 0 {
        return Err(Error::InvalidHeader("WAV data chunk has an odd size"));
    }

    let samples: Vec<i16> = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    if samples.len() as u64 % u64::from(channels) != 0 {
        return Err(Error::InvalidHeader(
            "WAV data is not a whole number of frames",
        ));
    }

    Ok((
        WavInfo {
            channels,
            sample_rate,
            bits_per_sample,
            total_samples: samples.len() as u64,
        },
        samples,
    ))
}

/// Write the canonical 44-byte WAV header described by `info`.
///
/// `info.total_samples` determines the size field of the `data` chunk.
pub fn write_wav_header<W: Write>(writer: &mut W, info: &WavInfo) -> Result<()> {
    if info.channels == 0 {
        return Err(Error::InvalidConfig("channel count must be non-zero"));
    }
    let data_size = info
        .total_samples
        .checked_mul(2)
        .and_then(|size| u32::try_from(size).ok())
        .ok_or(Error::InvalidConfig("WAV data is too large"))?;
    let riff_size = data_size
        .checked_add(36)
        .ok_or(Error::InvalidConfig("WAV data is too large"))?;
    let block_align = info
        .channels
        .checked_mul(2)
        .ok_or(Error::InvalidConfig("too many channels"))?;
    let byte_rate = info
        .sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or(Error::InvalidConfig("invalid WAV byte rate"))?;

    writer.write_all(b"RIFF")?;
    writer.write_all(&riff_size.to_le_bytes())?;
    writer.write_all(b"WAVE")?;
    writer.write_all(b"fmt ")?;
    writer.write_all(&16u32.to_le_bytes())?;
    writer.write_all(&1u16.to_le_bytes())?; // PCM
    writer.write_all(&info.channels.to_le_bytes())?;
    writer.write_all(&info.sample_rate.to_le_bytes())?;
    writer.write_all(&byte_rate.to_le_bytes())?;
    writer.write_all(&block_align.to_le_bytes())?;
    writer.write_all(&16u16.to_le_bytes())?; // bits per sample
    writer.write_all(b"data")?;
    writer.write_all(&data_size.to_le_bytes())?;
    Ok(())
}

/// Write a canonical 44-byte 16-bit PCM WAV file.
pub fn write_wav<W: Write>(mut writer: W, info: &WavInfo, samples: &[i16]) -> Result<()> {
    let mut wav_info = *info;
    wav_info.total_samples = samples.len() as u64;
    write_wav_header(&mut writer, &wav_info)?;

    let mut buffer = Vec::with_capacity(8192);
    for &sample in samples {
        buffer.extend_from_slice(&sample.to_le_bytes());
        if buffer.len() >= 8192 {
            writer.write_all(&buffer)?;
            buffer.clear();
        }
    }
    writer.write_all(&buffer)?;
    Ok(())
}
