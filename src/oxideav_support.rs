//! Additional decoders provided by the OxideAV pure-Rust media crates.
//!
//! This module owns the formats that Symphonia does not cover and that the
//! player previously had to reject: TTA, MP1/MP2 (including MPEG-2 LSF),
//! Speex, AC-3, E-AC-3, AC-4, DTS Core, WMA v1/v2, Musepack and Shorten.
//!
//! Everything is decoded to interleaved `f32` in the `[-1, 1]` convention used
//! by the rest of the player.  Container parsing that OxideAV exposes (raw
//! AC-3/E-AC-3 frames, AC-4 sync frames, ASF/WMA) is kept here so `main.rs`
//! only has to dispatch on the file extension.

use anyhow::{bail, Context, Result};
use ogg::PacketReader;
use oxideav_core::{
    AudioFrame, CodecId, CodecParameters, Decoder, Frame, Packet, SampleFormat, TimeBase,
};
use std::io::BufReader;
use std::path::Path;

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const CHUNK_FRAMES: usize = 4096;

/// Extensions handled by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    matches!(
        audio_extension(path).as_deref(),
        Some(
            "tta"
                | "mp1"
                | "mp2"
                | "spx"
                | "ac3"
                | "eac3"
                | "ec3"
                | "ac4"
                | "dts"
                | "dtshd"
                | "wma"
                | "asf"
                | "mpc"
                | "mpp"
                | "mp+"
                | "shn"
        )
    )
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    match audio_extension(path).as_deref() {
        Some("tta") => tta_info(path, reader),
        Some("mp1" | "mp2") => mpeg_audio_info(path, reader),
        Some("spx") => speex_info(path, reader),
        Some("ac3" | "eac3" | "ec3") => ac3_info(path, reader),
        Some("ac4") => ac4_info(path, reader),
        Some("dts" | "dtshd") => dts_info(path, reader),
        Some("wma" | "asf") => wma_info(path, reader),
        Some("mpc" | "mpp" | "mp+") => musepack_info(path, reader),
        Some("shn") => shorten_info(path, reader),
        _ => bail!("Unsupported OxideAV source"),
    }
}

pub(crate) fn decode_chunks(
    path: &Path,
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    match audio_extension(path).as_deref() {
        Some("tta") => decode_tta(reader, &mut on_chunk),
        Some("mp1" | "mp2") => decode_mpeg_audio(reader, &mut on_chunk),
        Some("spx") => decode_speex(reader, &mut on_chunk),
        Some("ac3" | "eac3" | "ec3") => decode_ac3(reader, &mut on_chunk),
        Some("ac4") => decode_ac4(reader, &mut on_chunk),
        Some("dts" | "dtshd") => decode_dts(reader, &mut on_chunk),
        Some("wma" | "asf") => decode_wma(reader, &mut on_chunk),
        Some("mpc" | "mpp" | "mp+") => decode_musepack(reader, &mut on_chunk),
        Some("shn") => decode_shorten(reader, &mut on_chunk),
        _ => bail!("Unsupported OxideAV source"),
    }
}

fn make_info(
    path: &Path,
    reader: &SourceReader,
    sample_rate: u32,
    channels: u16,
    duration_secs: f64,
    codec: impl Into<String>,
) -> FileInfo {
    let file_size = reader.len().unwrap_or(0);
    FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: codec.into(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    }
}

fn checked_channels(channels: usize) -> u16 {
    channels.clamp(1, u16::MAX as usize) as u16
}

fn emit_interleaved_f32(
    samples: &[f32],
    channels: u16,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> bool {
    let channels = channels.max(1) as usize;
    let frames = samples.len() / channels;
    let mut start = 0;
    while start < frames {
        let end = (start + CHUNK_FRAMES).min(frames);
        let chunk = samples[start * channels..end * channels].to_vec();
        if !on_chunk(chunk) {
            return false;
        }
        start = end;
    }
    true
}

fn emit_planar_f64(planes: &[Vec<f64>], mut on_chunk: impl FnMut(Vec<f32>) -> bool) -> bool {
    let channels = planes.len();
    if channels == 0 {
        return true;
    }
    let frames = planes.iter().map(Vec::len).min().unwrap_or(0);
    let mut start = 0;
    while start < frames {
        let end = (start + CHUNK_FRAMES).min(frames);
        let mut chunk = Vec::with_capacity((end - start) * channels);
        for frame in start..end {
            for plane in planes {
                chunk.push(plane[frame] as f32);
            }
        }
        if !on_chunk(chunk) {
            return false;
        }
        start = end;
    }
    true
}

fn emit_planar_i32(
    planes: &[Vec<i32>],
    lfe: Option<&[i32]>,
    scale: f32,
    offset: i32,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> bool {
    let primary = planes.len();
    if primary == 0 {
        return true;
    }
    let with_lfe = lfe.filter(|lfe| !lfe.is_empty());
    let channels = primary + usize::from(with_lfe.is_some());
    let frames = planes
        .iter()
        .map(Vec::len)
        .chain(with_lfe.into_iter().map(<[i32]>::len))
        .min()
        .unwrap_or(0);
    let mut start = 0;
    while start < frames {
        let end = (start + CHUNK_FRAMES).min(frames);
        let mut chunk = Vec::with_capacity((end - start) * channels);
        for frame in start..end {
            for plane in planes {
                chunk.push(((plane[frame] - offset) as f32 / scale).clamp(-1.0, 1.0));
            }
            if let Some(lfe) = with_lfe {
                chunk.push(((lfe[frame] - offset) as f32 / scale).clamp(-1.0, 1.0));
            }
        }
        if !on_chunk(chunk) {
            return false;
        }
        start = end;
    }
    true
}

fn interleaved_i32_to_f32(samples: &[i32], scale: f32, channels: usize) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| (*sample as f32 / scale).clamp(-1.0, 1.0))
        .take((samples.len() / channels.max(1)) * channels.max(1))
        .collect()
}

fn interleaved_f64_to_f32(samples: &[f64], scale: f64, channels: usize) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| (*sample / scale) as f32)
        .take((samples.len() / channels.max(1)) * channels.max(1))
        .collect()
}

fn pcm_scale(bits: u16) -> f32 {
    match bits {
        0..=8 => 128.0,
        9..=16 => 32_768.0,
        17..=24 => 8_388_608.0,
        _ => 2_147_483_648.0,
    }
}

// ───────────────────────────── TTA ─────────────────────────────

fn tta_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let decoder =
        oxideav_tta::Decoder::new(&bytes).map_err(|error| anyhow::anyhow!("TTA: {error}"))?;
    let header = &decoder.header;
    let sample_rate = header.sample_rate.max(1);
    let duration_secs = header.total_samples as f64 / sample_rate as f64;
    Ok(make_info(
        path,
        reader,
        sample_rate,
        checked_channels(header.channels as usize),
        duration_secs,
        "TTA",
    ))
}

fn decode_tta(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let (header, samples) =
        oxideav_tta::decode(&bytes).map_err(|error| anyhow::anyhow!("TTA: {error}"))?;
    let channels = checked_channels(header.channels as usize);
    let scale = pcm_scale(header.bits_per_sample);
    let pcm = interleaved_i32_to_f32(&samples, scale, channels as usize);
    emit_interleaved_f32(&pcm, channels, &mut *on_chunk);
    Ok((header.sample_rate.max(1), channels))
}

// ─────────────────────── MP1 / MP2 (MPEG audio) ───────────────────────

fn mp1_header(bytes: &[u8]) -> Result<(usize, oxideav_mp1::FrameHeader)> {
    let offset = oxideav_mp1::find_sync(bytes).context("MP1: no frame sync")?;
    let header = oxideav_mp1::FrameHeader::parse(&bytes[offset..])
        .map_err(|error| anyhow::anyhow!("MP1: {error}"))?;
    Ok((offset, header))
}

fn mpeg_audio_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let (offset, header) = mp1_header(&bytes)?;
    let sample_rate = header.sampling_frequency.max(1);
    let is_layer2 = matches!(header.layer, oxideav_mp1::Layer::II);
    let mut position = offset;
    let mut frames = 0u64;
    let mut total_frames = 0u64;
    while position + 4 <= bytes.len() {
        let Some(relative) = oxideav_mp1::find_sync(&bytes[position..]) else {
            break;
        };
        position += relative;
        let Ok(frame_header) = oxideav_mp1::FrameHeader::parse(&bytes[position..]) else {
            break;
        };
        let Some(length) = frame_header.frame_length_bytes() else {
            break;
        };
        if length == 0 || position + length as usize > bytes.len() {
            break;
        }
        frames += 1;
        total_frames += if matches!(frame_header.layer, oxideav_mp1::Layer::II) {
            1152
        } else {
            384
        };
        position += length as usize;
    }
    let duration_secs = total_frames as f64 / sample_rate as f64;
    if frames == 0 {
        bail!("MPEG audio stream contains no decodable frame");
    }
    Ok(make_info(
        path,
        reader,
        sample_rate,
        checked_channels(header.channels() as usize),
        duration_secs,
        if is_layer2 { "MP2" } else { "MP1" },
    ))
}

fn decode_mpeg_audio(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let (offset, header) = mp1_header(&bytes)?;
    let sample_rate = header.sampling_frequency.max(1);
    let channels = checked_channels(header.channels() as usize);

    if matches!(header.layer, oxideav_mp1::Layer::II) {
        // The dedicated Layer II crate supports MPEG-2 LSF and the
        // multichannel extension, and returns planar f64 PCM.
        let planes = oxideav_mp2::frame::decode_all_frames(&bytes)
            .map_err(|error| anyhow::anyhow!("MP2: {error}"))?;
        let channels = checked_channels(planes.len().max(channels as usize));
        emit_planar_f64(&planes, &mut *on_chunk);
        return Ok((sample_rate, channels));
    }

    // Layer I through the packet decoder.  Feed exactly one frame per
    // packet so the synthesis filter history is carried correctly.
    let mut decoder = oxideav_mp1::Mp1Decoder::new(CodecId::new("mp1"));
    let mut position = offset;
    while position + 4 <= bytes.len() {
        let Some(relative) = oxideav_mp1::find_sync(&bytes[position..]) else {
            break;
        };
        position += relative;
        let Ok(frame_header) = oxideav_mp1::FrameHeader::parse(&bytes[position..]) else {
            break;
        };
        let Some(length) = frame_header.frame_length_bytes() else {
            break;
        };
        let end = position + length as usize;
        if length == 0 || end > bytes.len() {
            break;
        }
        let packet = Packet::new(
            0,
            TimeBase::from_rate(sample_rate),
            bytes[position..end].to_vec(),
        );
        decoder.send_packet(&packet)?;
        drain_decoder(&mut decoder, SampleFormat::S16, &mut *on_chunk)?;
        position = end;
    }
    decoder.flush()?;
    drain_decoder(&mut decoder, SampleFormat::S16, &mut *on_chunk)?;
    Ok((sample_rate, channels))
}

// ───────────────────────────── Speex ─────────────────────────────

struct SpeexStream {
    sample_rate: u32,
    channels: u16,
    duration_secs: f64,
    packets: Vec<Vec<u8>>,
}

fn speex_stream(reader: &SourceReader) -> Result<SpeexStream> {
    let mut packet_reader = PacketReader::new(BufReader::new(reader.open_read()?));
    let header_packet = packet_reader
        .read_packet()?
        .context("Speex: empty Ogg stream")?;
    let header = oxideav_speex::SpeexHeader::parse(&header_packet.data)
        .map_err(|error| anyhow::anyhow!("Speex: {error}"))?;
    let sample_rate = header
        .mode_sampling_rate_hz()
        .context("Speex: unsupported stream mode")?;
    let frame_samples = sample_rate / 50;
    if header.rate != sample_rate
        || header.frame_size != frame_samples
        || header.frames_per_packet == 0
        || !(1..=2).contains(&header.nb_channels)
    {
        bail!("Speex: invalid stream header fields");
    }
    let stream_serial = header_packet.stream_serial();
    let channels = header.nb_channels as u16;
    let mut remaining_headers = 1u32.saturating_add(header.extra_headers);
    let mut packets = Vec::new();
    let mut final_granule = None;
    while let Some(packet) = packet_reader.read_packet()? {
        if packet.stream_serial() != stream_serial {
            continue;
        }
        if remaining_headers > 0 {
            remaining_headers -= 1;
            continue;
        }
        if packet.absgp_page() != u64::MAX {
            final_granule = Some(packet.absgp_page());
        }
        if !packet.data.is_empty() {
            packets.push(packet.data);
        }
    }
    if packets.is_empty() {
        bail!("Speex: stream contains no audio packets");
    }
    let duration_secs = final_granule
        .filter(|&granule| granule > 0)
        .map(|granule| granule as f64 / sample_rate as f64)
        .unwrap_or_else(|| {
            packets.len() as f64 * header.frames_per_packet as f64 * header.frame_size as f64
                / sample_rate as f64
        });
    Ok(SpeexStream {
        sample_rate,
        channels,
        duration_secs,
        packets,
    })
}

fn speex_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let stream = speex_stream(reader)?;
    Ok(make_info(
        path,
        reader,
        stream.sample_rate,
        stream.channels,
        stream.duration_secs,
        "Speex",
    ))
}

fn decode_speex(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let stream = speex_stream(reader)?;
    let mut decoder = oxideav_speex::SpeexStreamDecoder::for_sample_rate(stream.sample_rate)
        .map_err(|error| anyhow::anyhow!("Speex: {error}"))?;
    for packet in stream.packets {
        let pcm = if stream.channels == 2 {
            decoder.decode_packet_stereo_i16(&packet)
        } else {
            decoder.decode_packet_pcm_i16(&packet)
        }
        .map_err(|error| anyhow::anyhow!("Speex: {error}"))?;
        let samples = pcm
            .into_iter()
            .map(|sample| sample as f32 / 32_768.0)
            .collect::<Vec<_>>();
        if !emit_interleaved_f32(&samples, stream.channels, &mut *on_chunk) {
            break;
        }
    }
    Ok((stream.sample_rate, stream.channels))
}

// ─────────────────────── AC-3 / E-AC-3 ───────────────────────

fn ac3_frames(bytes: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    let mut position = 0usize;
    while position + 6 <= bytes.len() {
        if let Some(frame) = oxideav_ac3::container::parse_sync_frame(&bytes[position..]) {
            if frame.len >= 8 && position + frame.len <= bytes.len() {
                frames.push(&bytes[position..position + frame.len]);
                position += frame.len;
                continue;
            }
        }
        position += 1;
    }
    frames
}

fn ac3_channels(frame: &[u8]) -> u16 {
    if frame.len() > 5 && frame[5] >> 3 > 10 {
        // E-AC-3: acmod(3) lfeon(1) live in byte 4.
        let acmod = ((frame[4] >> 1) & 0x07) as u16;
        let lfe = (frame[4] & 0x01) as u16;
        let full = match acmod {
            0 => 2, // 1+1 dual mono
            1 => 1,
            2 => 2,
            3 | 4 => 3,
            5 | 6 => 4,
            _ => 5,
        };
        full + lfe
    } else if frame.len() > 5 {
        oxideav_ac3::bsi::parse(&frame[5..])
            .map(|bsi| bsi.nchans.max(1) as u16)
            .unwrap_or(2)
    } else {
        2
    }
}

fn ac3_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let frames = ac3_frames(&bytes);
    let first = frames.first().context("AC-3: no syncframe found")?;
    let sync =
        oxideav_ac3::container::parse_sync_frame(first).context("AC-3: invalid syncframe")?;
    let sample_rate = sync.sample_rate.max(1);
    let mut duration_secs = 0.0;
    for frame in &frames {
        if let Some(sync) = oxideav_ac3::container::parse_sync_frame(frame) {
            if sync.program_start {
                duration_secs += sync.samples as f64 / sample_rate as f64;
            }
        }
    }
    Ok(make_info(
        path,
        reader,
        sample_rate,
        ac3_channels(first),
        duration_secs,
        if sync.eac3 { "E-AC-3" } else { "AC-3" },
    ))
}

fn decode_ac3(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    decode_ac3_bytes(bytes, on_chunk)
}

/// Decodes a raw AC-3/E-AC-3 elementary stream supplied by another
/// demultiplexer (RealMedia `dnet` streams use the same syncframes).
pub(crate) fn decode_ac3_bytes(
    bytes: Vec<u8>,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let frames = ac3_frames(&bytes);
    let first = frames.first().context("AC-3: no syncframe found")?;
    let sync =
        oxideav_ac3::container::parse_sync_frame(first).context("AC-3: invalid syncframe")?;
    let sample_rate = sync.sample_rate.max(1);
    let is_eac3 = sync.eac3;
    let hint_channels = ac3_channels(first);
    drop(frames);

    let codec_id = if is_eac3 { "eac3" } else { "ac3" };
    let mut params = CodecParameters::audio(CodecId::new(codec_id));
    params.sample_format = Some(SampleFormat::F32);
    let mut decoder = if is_eac3 {
        oxideav_ac3::decoder::make_eac3_decoder(&params)
    } else {
        oxideav_ac3::decoder::make_decoder(&params)
    }
    .map_err(|error| anyhow::anyhow!("AC-3: {error}"))?;

    // One packet containing the whole elementary stream.  The decoder's
    // framer groups E-AC-3 independent and dependent substreams itself.
    decoder.send_packet(&Packet::new(0, TimeBase::from_rate(sample_rate), bytes))?;
    decoder.flush()?;
    let channels = drain_decoder(decoder.as_mut(), SampleFormat::F32, &mut *on_chunk)?;
    Ok((sample_rate, channels.max(hint_channels)))
}

// ───────────────────────────── AC-4 ─────────────────────────────

fn ac4_frames(bytes: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    let mut position = 0usize;
    while position + 4 <= bytes.len() {
        if let Some(frame) = oxideav_ac4::sync::find_sync_frame(&bytes[position..]) {
            let start = position + frame.sync_offset;
            let end = start + frame.total_len;
            if end > bytes.len() {
                break;
            }
            frames.push(&bytes[start..end]);
            position = end;
        } else {
            break;
        }
    }
    if frames.is_empty() && !bytes.is_empty() {
        // Containerised AC-4 (e.g. a bare MP4 sample) may have no sync
        // word at all.
        frames.push(bytes);
    }
    frames
}

fn ac4_frame_info(frame: &[u8]) -> Result<oxideav_ac4::toc::Ac4FrameInfo> {
    let payload = if let Some(sync) = oxideav_ac4::sync::parse_sync_frame_at_start(frame) {
        sync.payload
    } else {
        frame
    };
    oxideav_ac4::toc::parse_ac4_toc(payload).map_err(|error| anyhow::anyhow!("AC-4: TOC: {error}"))
}

fn ac4_samples(info: &oxideav_ac4::toc::Ac4FrameInfo) -> u32 {
    if info.frame_length == 0 {
        if info.sample_rate == 44_100 {
            480
        } else {
            1024
        }
    } else if info.sample_rate == 96_000 {
        info.frame_length * 2
    } else if info.sample_rate == 192_000 {
        info.frame_length * 4
    } else {
        info.frame_length
    }
}

fn ac4_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let frames = ac4_frames(&bytes);
    let first = frames.first().context("AC-4: empty stream")?;
    let info = ac4_frame_info(first)?;
    let sample_rate = info.sample_rate.max(1);
    let mut duration_secs = 0.0;
    for frame in &frames {
        if let Ok(info) = ac4_frame_info(frame) {
            duration_secs += ac4_samples(&info) as f64 / sample_rate.max(1) as f64;
        }
    }
    Ok(make_info(
        path,
        reader,
        sample_rate,
        checked_channels(info.channels as usize),
        duration_secs,
        "AC-4",
    ))
}

fn decode_ac4(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let frames = ac4_frames(&bytes);
    let first = frames.first().context("AC-4: empty stream")?;
    let first_info = ac4_frame_info(first)?;
    let sample_rate = first_info.sample_rate.max(1);
    let channels = checked_channels(first_info.channels as usize);
    let mut params = CodecParameters::audio(CodecId::new("ac4"));
    params.sample_rate = Some(sample_rate);
    params.channels = Some(channels);
    let mut decoder = oxideav_ac4::decoder::make_decoder(&params)
        .map_err(|error| anyhow::anyhow!("AC-4: {error}"))?;
    let time_base = TimeBase::from_rate(sample_rate);
    for frame in frames {
        decoder.send_packet(&Packet::new(0, time_base, frame.to_vec()))?;
        drain_decoder(decoder.as_mut(), SampleFormat::S16, &mut *on_chunk)?;
    }
    decoder.flush()?;
    let channels = drain_decoder(decoder.as_mut(), SampleFormat::S16, &mut *on_chunk)?;
    Ok((sample_rate, channels.max(1)))
}

// ───────────────────────────── DTS ─────────────────────────────

fn dts_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let mut sample_rate = None;
    let mut channels = None;
    let mut duration_secs = 0.0;
    let mut decoded_frames = 0usize;
    for item in oxideav_dts::iter_frames_resync(&bytes) {
        let Ok(view) = item else {
            continue;
        };
        if sample_rate.is_none() {
            sample_rate = view.header.sample_rate_hz();
            channels = view
                .header
                .channel_count()
                .map(|count| count as u16 + u16::from(view.header.lfe.is_present()));
        }
        if let Some(bit_rate) = view.header.bit_rate_bps() {
            if bit_rate > 0 {
                duration_secs += view.data.len() as f64 * 8.0 / bit_rate as f64;
            }
        }
        decoded_frames += 1;
    }
    if decoded_frames == 0 {
        bail!("DTS: no Core frame found");
    }
    let sample_rate = sample_rate.unwrap_or(48_000).max(1);
    if duration_secs == 0.0 {
        duration_secs = reader.len().unwrap_or(0) as f64 * 8.0 / 1_536_000.0;
    }
    Ok(make_info(
        path,
        reader,
        sample_rate,
        channels.unwrap_or(2),
        duration_secs,
        "DTS",
    ))
}

fn decode_dts(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let mut stream_decoder: Option<oxideav_dts::CoreStreamDecoder> = None;
    let mut sample_rate = 48_000u32;
    let mut channels = 2u16;
    let mut decoded = 0usize;

    for item in oxideav_dts::iter_frames_resync(&bytes) {
        let Ok(view) = item else {
            continue;
        };
        let Some(primary) = view.header.channel_count() else {
            continue;
        };
        if stream_decoder.is_none() {
            sample_rate = view.header.sample_rate_hz().unwrap_or(48_000).max(1);
            channels =
                checked_channels(primary as usize + usize::from(view.header.lfe.is_present()));
            stream_decoder = Some(oxideav_dts::CoreStreamDecoder::new(primary as usize));
        }
        let Some(decoder) = stream_decoder.as_mut() else {
            continue;
        };
        let Ok(pcm) = decoder.decode_frame(view.data, &view.header) else {
            continue;
        };
        let lfe = decoder.take_last_lfe_pcm();
        let channels_for_frame = checked_channels(pcm.len() + usize::from(!lfe.is_empty()));
        // The DTS crate scales its planar i32 PCM by 32768 * sqrt(2);
        // the constant is not re-exported at the crate root.
        const OUTPUT_SCALE: f32 = 32_768.0 * std::f32::consts::SQRT_2;
        if !emit_planar_i32(&pcm, Some(&lfe), OUTPUT_SCALE, 0, &mut *on_chunk) {
            break;
        }
        channels = channels_for_frame;
        decoded += 1;
    }
    if decoded == 0 {
        bail!("DTS: no decodable Core frame found");
    }
    Ok((sample_rate, channels))
}

// ───────────────────────────── WMA / ASF ─────────────────────────────

const ASF_HEADER_OBJECT: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_FILE_PROPERTIES_OBJECT: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_STREAM_PROPERTIES_OBJECT: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_DATA_OBJECT: [u8; 16] = [
    0x36, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_AUDIO_MEDIA: [u8; 16] = [
    0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];

struct AsfAudioStream {
    stream_number: u8,
    format_tag: u16,
    channels: u16,
    sample_rate: u32,
    avg_bytes_per_sec: u32,
    block_align: u16,
    extradata: Vec<u8>,
    data_offset: usize,
    data_end: usize,
    packet_size: usize,
    duration_secs: f64,
}

fn le_u16(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..offset + 2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn le_u32(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn le_u64(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..offset + 8)
        .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()))
}

fn parse_asf_audio(bytes: &[u8]) -> Result<AsfAudioStream> {
    if bytes.len() < 30 || bytes[0..16] != ASF_HEADER_OBJECT {
        bail!("WMA: not an ASF file");
    }
    let header_size = le_u64(bytes, 16).context("WMA: truncated ASF header")? as usize;
    let object_count = le_u32(bytes, 24).context("WMA: truncated ASF header")? as usize;
    if header_size > bytes.len() || header_size < 30 {
        bail!("WMA: invalid ASF header size");
    }

    let mut audio: Option<AsfAudioStream> = None;
    let mut duration_secs = 0.0;
    let mut packet_size = 0usize;
    let mut offset = 30usize;
    for _ in 0..object_count {
        if offset + 24 > header_size {
            break;
        }
        let guid = &bytes[offset..offset + 16];
        let size = le_u64(bytes, offset + 16).context("WMA: truncated ASF object")? as usize;
        let end = offset.checked_add(size).unwrap_or(usize::MAX);
        if size < 24 || end > header_size {
            break;
        }
        let body = &bytes[offset + 24..end];

        if guid == ASF_FILE_PROPERTIES_OBJECT && body.len() >= 80 {
            let play_duration = le_u64(body, 40).unwrap_or(0) as f64 / 10_000_000.0;
            let preroll = le_u64(body, 56).unwrap_or(0) as f64 / 1000.0;
            duration_secs = (play_duration - preroll).max(0.0);
            let minimum = le_u32(body, 68).unwrap_or(0) as usize;
            let maximum = le_u32(body, 72).unwrap_or(0) as usize;
            packet_size = maximum.max(minimum);
        } else if guid == ASF_STREAM_PROPERTIES_OBJECT && body.len() >= 54 {
            let stream_type = &body[0..16];
            let flags = le_u16(body, 48).unwrap_or(0);
            let stream_number = (flags & 0x7F) as u8;
            let type_specific_len = le_u32(body, 40).unwrap_or(0) as usize;
            if stream_type == ASF_AUDIO_MEDIA
                && body.len() >= 54 + type_specific_len
                && type_specific_len >= 18
            {
                let format = &body[54..54 + type_specific_len];
                let format_tag = le_u16(format, 0).unwrap_or(0);
                let channels = le_u16(format, 2).unwrap_or(2).max(1);
                let sample_rate = le_u32(format, 4).unwrap_or(44_100).max(1);
                let avg_bytes_per_sec = le_u32(format, 8).unwrap_or(0);
                let block_align = le_u16(format, 12).unwrap_or(0);
                let extradata = format.get(18..).unwrap_or(&[]).to_vec();
                audio = Some(AsfAudioStream {
                    stream_number,
                    format_tag,
                    channels,
                    sample_rate,
                    avg_bytes_per_sec,
                    block_align,
                    extradata,
                    data_offset: 0,
                    data_end: 0,
                    packet_size: 0,
                    duration_secs: 0.0,
                });
            }
        }

        offset += size;
    }

    let mut audio = audio.context("WMA: no audio stream in ASF file")?;
    if !matches!(audio.format_tag, 0x160 | 0x161) {
        bail!(
            "WMA: codec tag 0x{:04X} is not supported by the OxideAV decoder (only WMA v1/v2)",
            audio.format_tag
        );
    }

    // Find the Data Object, which follows the header object.
    let mut data_offset = None;
    let mut data_end = bytes.len();
    let mut object_offset = header_size;
    while object_offset + 24 <= bytes.len() {
        let guid = &bytes[object_offset..object_offset + 16];
        let size = le_u64(bytes, object_offset + 16).context("WMA: truncated ASF object")? as usize;
        if size < 24 || object_offset + size > bytes.len() {
            break;
        }
        if guid == ASF_DATA_OBJECT {
            let packets_start = object_offset + 24 + 16 + 8 + 2;
            if packets_start <= object_offset + size {
                data_offset = Some(packets_start);
                data_end = object_offset + size;
            }
            break;
        }
        object_offset += size;
    }
    audio.data_offset = data_offset.context("WMA: ASF Data Object not found")?;
    audio.data_end = data_end;
    audio.packet_size = packet_size;
    audio.duration_secs = if duration_secs > 0.0 {
        duration_secs
    } else if audio.avg_bytes_per_sec > 0 {
        (audio.data_end.saturating_sub(audio.data_offset)) as f64 * 8.0
            / (audio.avg_bytes_per_sec as f64 * 8.0)
    } else {
        0.0
    };
    Ok(audio)
}

fn read_value2b(data: &[u8], offset: usize, flag: u8) -> Option<(u32, usize)> {
    match flag & 0x03 {
        1 => data.get(offset).map(|value| (u32::from(*value), 1)),
        2 => le_u16(data, offset).map(|value| (u32::from(value), 2)),
        3 => le_u32(data, offset).map(|value| (value, 4)),
        _ => Some((0, 0)),
    }
}

fn for_each_asf_audio_payload(
    bytes: &[u8],
    stream: &AsfAudioStream,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut position = stream.data_offset;
    let packet_size = stream.packet_size;
    while position + 2 <= stream.data_end {
        let packet_start = position;
        let mut cursor = position;

        let first = bytes[cursor];
        cursor += 1;
        let packet_flags;
        if first & 0x80 != 0 {
            let error_correction_len = usize::from(first & 0x0F);
            let opaque = (first >> 4) & 0x01 != 0;
            if cursor + error_correction_len > stream.data_end {
                break;
            }
            cursor += error_correction_len;
            if opaque {
                cursor += 1;
            }
            if cursor >= stream.data_end {
                break;
            }
            packet_flags = bytes[cursor];
            cursor += 1;
        } else {
            packet_flags = first;
        }
        if cursor >= stream.data_end {
            break;
        }
        let property_flags = bytes[cursor];
        cursor += 1;

        let Some((declared_length, used)) = read_value2b(bytes, cursor, packet_flags >> 5) else {
            break;
        };
        cursor += used;
        let Some((_sequence, used)) = read_value2b(bytes, cursor, packet_flags >> 1) else {
            break;
        };
        cursor += used;
        let Some((padding, used)) = read_value2b(bytes, cursor, packet_flags >> 3) else {
            break;
        };
        cursor += used;
        let mut padding = padding as usize;

        if cursor + 6 > stream.data_end {
            break;
        }
        cursor += 6; // send_time (4) + duration (2)

        let mut packet_length = declared_length as usize;
        if packet_length == 0 {
            packet_length = packet_size;
        }
        if packet_length < packet_size {
            padding += packet_size - packet_length;
            packet_length = packet_size;
        }
        if packet_length == 0 {
            break;
        }
        let packet_end = (packet_start + packet_length).min(stream.data_end);
        if packet_end <= cursor {
            position = packet_end.max(cursor + 1);
            continue;
        }
        let payload_end_limit = packet_end.saturating_sub(padding);

        let multiple = packet_flags & 0x01 != 0;
        let mut payload_count = 1usize;
        let mut length_type = 0u8;
        if multiple {
            if cursor >= payload_end_limit {
                position = packet_end;
                continue;
            }
            let payload_flags = bytes[cursor];
            cursor += 1;
            payload_count = usize::from(payload_flags & 0x3F).max(1);
            length_type = payload_flags >> 6;
        }

        for _ in 0..payload_count {
            if cursor >= payload_end_limit {
                break;
            }
            let stream_byte = bytes[cursor];
            cursor += 1;
            let stream_number = stream_byte & 0x7F;

            let Some((_object_number, used)) =
                read_value2b(bytes, cursor, (property_flags >> 4) & 0x03)
            else {
                break;
            };
            cursor += used;
            let Some((object_offset, used)) =
                read_value2b(bytes, cursor, (property_flags >> 2) & 0x03)
            else {
                break;
            };
            cursor += used;
            let Some((replicated_len, used)) = read_value2b(bytes, cursor, property_flags & 0x03)
            else {
                break;
            };
            cursor += used;

            let mut subpayloads = false;
            if replicated_len > 7 {
                if cursor + replicated_len as usize > payload_end_limit {
                    break;
                }
                cursor += replicated_len as usize;
            } else if replicated_len == 1 {
                if cursor >= payload_end_limit {
                    break;
                }
                cursor += 1; // media presentation-time delta
                subpayloads = true;
            } else if replicated_len != 0 {
                break;
            }
            let _ = object_offset;

            let payload_len = if multiple {
                let Some((length, used)) = read_value2b(bytes, cursor, length_type) else {
                    break;
                };
                cursor += used;
                length as usize
            } else {
                payload_end_limit.saturating_sub(cursor)
            };
            if payload_len == 0 {
                continue;
            }
            let payload_end = (cursor + payload_len).min(payload_end_limit);
            if stream_number == stream.stream_number {
                if subpayloads {
                    let mut sub_cursor = cursor;
                    let mut remaining = payload_end - cursor;
                    while remaining > 0 {
                        let sub_len = bytes[sub_cursor] as usize;
                        sub_cursor += 1;
                        remaining -= 1;
                        if sub_len > remaining {
                            break;
                        }
                        emit(&bytes[sub_cursor..sub_cursor + sub_len])?;
                        sub_cursor += sub_len;
                        remaining -= sub_len;
                    }
                } else {
                    emit(&bytes[cursor..payload_end])?;
                }
            }
            cursor = payload_end;
        }

        position = packet_end;
    }
    Ok(())
}

fn wma_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let stream = parse_asf_audio(&bytes)?;
    Ok(make_info(
        path,
        reader,
        stream.sample_rate,
        stream.channels,
        stream.duration_secs,
        match stream.format_tag {
            0x160 => "WMA v1",
            0x161 => "WMA v2",
            _ => "WMA",
        },
    ))
}

fn decode_wma(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let stream = parse_asf_audio(&bytes)?;
    let codec_id = match stream.format_tag {
        0x160 => "wma1",
        0x161 => "wma2",
        _ => bail!("WMA: unsupported codec tag"),
    };
    let mut params = CodecParameters::audio(CodecId::new(codec_id));
    params.sample_rate = Some(stream.sample_rate);
    params.channels = Some(stream.channels);
    params.bit_rate = Some(u64::from(stream.avg_bytes_per_sec) * 8);
    params.extradata = stream.extradata.clone();
    params.sample_format = Some(SampleFormat::F32);
    let mut decoder =
        oxideav_wma::make_decoder(&params).map_err(|error| anyhow::anyhow!("WMA: {error}"))?;

    let time_base = TimeBase::from_rate(stream.sample_rate);
    let mut error: Option<anyhow::Error> = None;
    for_each_asf_audio_payload(&bytes, &stream, |payload| {
        if error.is_some() {
            return Ok(());
        }
        let block_align = stream.block_align as usize;
        let send = |decoder: &mut Box<dyn Decoder>, data: &[u8]| -> Result<()> {
            decoder.send_packet(&Packet::new(0, time_base, data.to_vec()))?;
            Ok(())
        };
        let result =
            if block_align > 0 && payload.len() > block_align && payload.len() % block_align == 0 {
                let mut offset = 0;
                while offset < payload.len() {
                    send(&mut decoder, &payload[offset..offset + block_align])?;
                    offset += block_align;
                }
                Ok(())
            } else if block_align > 0 && payload.len() < block_align {
                // The decoder requires exactly block_align bytes.  Pad a
                // short final block instead of dropping the track.
                let mut padded = payload.to_vec();
                padded.resize(block_align, 0);
                send(&mut decoder, &padded)
            } else {
                send(&mut decoder, payload)
            };
        if let Err(failure) = result {
            error = Some(failure);
            return Ok(());
        }
        if let Err(failure) = drain_decoder(decoder.as_mut(), SampleFormat::F32, &mut *on_chunk) {
            error = Some(failure);
            return Ok(());
        }
        Ok(())
    })?;
    if let Some(error) = error {
        return Err(error);
    }
    decoder.flush()?;
    let channels = drain_decoder(decoder.as_mut(), SampleFormat::F32, &mut *on_chunk)?;
    Ok((stream.sample_rate, channels.max(stream.channels)))
}

// ───────────────────────────── Musepack ─────────────────────────────

fn musepack_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let stream = oxideav_musepack::mpc_decode::decode_mpc_stream_tagged(&bytes)
        .map_err(|error| anyhow::anyhow!("Musepack: {error}"))?;
    let channels = checked_channels(stream.channels() as usize);
    let sample_rate = stream.sample_rate_hz().unwrap_or(44_100).max(1);
    let frames = stream.pcm().len() / channels.max(1) as usize;
    let duration_secs = frames as f64 / sample_rate as f64;
    Ok(make_info(
        path,
        reader,
        sample_rate,
        channels,
        duration_secs,
        "Musepack",
    ))
}

fn decode_musepack(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let stream = oxideav_musepack::mpc_decode::decode_mpc_stream_tagged(&bytes)
        .map_err(|error| anyhow::anyhow!("Musepack: {error}"))?;
    let channels = checked_channels(stream.channels() as usize);
    let sample_rate = stream.sample_rate_hz().unwrap_or(44_100).max(1);
    let pcm = interleaved_f64_to_f32(stream.pcm(), 32_768.0, channels as usize);
    emit_interleaved_f32(&pcm, channels, &mut *on_chunk);
    Ok((sample_rate, channels))
}

// ───────────────────────────── Shorten ─────────────────────────────

fn shorten_audio_format(verbatim: &[u8]) -> Option<(u32, u16, u16)> {
    // RIFF/WAVE
    if verbatim.len() >= 12 && &verbatim[0..4] == b"RIFF" && &verbatim[8..12] == b"WAVE" {
        let mut offset = 12;
        while offset + 8 <= verbatim.len() {
            let id = &verbatim[offset..offset + 4];
            let size = le_u32(verbatim, offset + 4)? as usize;
            let body = verbatim.get(offset + 8..offset + 8 + size)?;
            if id == b"fmt " && body.len() >= 16 {
                let channels = le_u16(body, 2)?;
                let sample_rate = le_u32(body, 4)?;
                let bits = le_u16(body, 14)?;
                return Some((sample_rate, channels, bits));
            }
            offset += 8 + size + (size & 1);
        }
    }

    // AIFF / AIFC
    if verbatim.len() >= 12 && &verbatim[0..4] == b"FORM" {
        let mut offset = 12;
        while offset + 8 <= verbatim.len() {
            let id = &verbatim[offset..offset + 4];
            let size =
                u32::from_be_bytes(verbatim[offset + 4..offset + 8].try_into().ok()?) as usize;
            let body = verbatim.get(offset + 8..offset + 8 + size)?;
            if id == b"COMM" && body.len() >= 18 {
                let channels = u16::from_be_bytes([body[0], body[1]]);
                let bits = u16::from_be_bytes([body[6], body[7]]);
                let rate = aiff_extended_rate(&body[8..18])?;
                return Some((rate.round().max(1.0) as u32, channels, bits));
            }
            offset += 8 + size + (size & 1);
        }
    }

    // Sun/NeXT AU
    if verbatim.len() >= 24 && &verbatim[0..4] == b".snd" {
        let data_offset = u32::from_be_bytes(verbatim[4..8].try_into().ok()?) as usize;
        let encoding = u32::from_be_bytes(verbatim[12..16].try_into().ok()?);
        let sample_rate = u32::from_be_bytes(verbatim[16..20].try_into().ok()?);
        let channels = u32::from_be_bytes(verbatim[20..24].try_into().ok()?);
        let bits = match encoding {
            1 => 8,  // mulaw
            2 => 8,  // linear 8
            3 => 16, // linear 16
            4 => 24,
            5 => 32,
            _ => 16,
        };
        let _ = data_offset;
        return Some((
            sample_rate.max(1),
            channels.min(u16::MAX as u32) as u16,
            bits,
        ));
    }
    None
}

fn aiff_extended_rate(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 10 {
        return None;
    }
    let exponent = u16::from_be_bytes([bytes[0], bytes[1]]) & 0x7FFF;
    let mantissa = u64::from_be_bytes([
        bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
    ]);
    if exponent == 0 && mantissa == 0 {
        return None;
    }
    let sign = if bytes[0] & 0x80 != 0 { -1.0 } else { 1.0 };
    Some(sign * mantissa as f64 * 2f64.powi(exponent as i32 - 16383 - 63))
}

fn shorten_stream(
    reader: &SourceReader,
) -> Result<(oxideav_shorten::DecodedStream, u32, u16, u16)> {
    let bytes = reader.read_all()?;
    let stream = oxideav_shorten::decode_stream(&bytes)
        .map_err(|error| anyhow::anyhow!("Shorten: {error}"))?;
    let (sample_rate, channels, bits) = shorten_audio_format(&stream.verbatim)
        .context("Shorten: the stream carries no WAV/AIFF/AU sample-rate header")?;
    let channels = channels.max(1);
    let bits = if bits == 0 {
        match stream.header.filetype {
            2 => 8,
            _ => 16,
        }
    } else {
        bits
    };
    Ok((stream, sample_rate.max(1), channels, bits))
}

fn shorten_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let (stream, sample_rate, channels, _bits) = shorten_stream(reader)?;
    let frames = stream.channels.iter().map(Vec::len).max().unwrap_or(0);
    let duration_secs = frames as f64 / sample_rate as f64;
    Ok(make_info(
        path,
        reader,
        sample_rate,
        channels,
        duration_secs,
        "Shorten",
    ))
}

fn decode_shorten(
    reader: &SourceReader,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let (stream, sample_rate, channels, bits) = shorten_stream(reader)?;
    if stream.channels.is_empty() {
        bail!("Shorten: no decoded samples");
    }
    let scale = pcm_scale(bits);
    // Shorten's `u8` file type stores unsigned samples 0..=255; the
    // other in-scope types are signed.
    let offset = if stream.header.filetype == 2 { 128 } else { 0 };
    emit_planar_i32(&stream.channels, None, scale, offset, &mut *on_chunk);
    Ok((sample_rate, channels))
}

// ───────────────────────── shared helpers ─────────────────────────

fn drain_decoder<D: Decoder + ?Sized>(
    decoder: &mut D,
    format: SampleFormat,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<u16> {
    let mut channels = 0u16;
    loop {
        match decoder.receive_frame() {
            Ok(Frame::Audio(frame)) => {
                if let Some(found) = emit_audio_frame(frame, format, &mut *on_chunk) {
                    channels = found;
                }
            }
            Ok(_) => {}
            Err(oxideav_core::Error::NeedMore) | Err(oxideav_core::Error::Eof) => break,
            Err(error) => return Err(anyhow::anyhow!("{error}")),
        }
    }
    Ok(channels)
}

fn emit_audio_frame(
    frame: AudioFrame,
    format: SampleFormat,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Option<u16> {
    if frame.samples == 0 || frame.data.is_empty() {
        return None;
    }
    let bytes_per_sample = format.bytes_per_sample();
    let plane = &frame.data[0];
    let total_samples = plane.len() / bytes_per_sample;
    let channels = (total_samples / frame.samples.max(1) as usize).max(1);
    let channels_u16 = checked_channels(channels);
    let mut samples = Vec::with_capacity(total_samples);
    match format {
        SampleFormat::F32 => {
            for chunk in plane.chunks_exact(4) {
                samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        SampleFormat::S16 => {
            for chunk in plane.chunks_exact(2) {
                samples.push(i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32_768.0);
            }
        }
        SampleFormat::U8 => {
            for &byte in plane {
                samples.push((byte as f32 - 128.0) / 128.0);
            }
        }
        _ => return Some(channels_u16),
    }
    emit_interleaved_f32(&samples, channels_u16, &mut *on_chunk);
    Some(channels_u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_oxideav_extensions() {
        for extension in [
            "tta", "mp1", "mp2", "spx", "ac3", "eac3", "ec3", "ac4", "dts", "dtshd", "wma", "asf",
            "mpc", "mpp", "mp+", "shn",
        ] {
            assert!(
                is_source(Path::new(&format!("track.{extension}"))),
                "extension {extension}"
            );
        }
        assert!(!is_source(Path::new("track.flac")));
    }

    #[test]
    fn speex_ogg_round_trip_decodes() {
        use ogg::writing::{PacketWriteEndInfo, PacketWriter};

        let mut encoder = oxideav_speex::SpeexStreamEncoder::new(8_000, 8).unwrap();
        let mut writer = PacketWriter::new(Vec::new());
        writer
            .write_packet(
                encoder.header().write_bytes().to_vec(),
                1,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .unwrap();
        writer
            .write_packet(b"\0\0\0\0".to_vec(), 1, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        let mut granule = 0;
        for frame in 0..4 {
            let pcm = (0..encoder.frame_samples())
                .map(|sample| {
                    (((frame * encoder.frame_samples() + sample) as f32 * 0.08).sin() * 12_000.0)
                        as i16
                })
                .collect::<Vec<_>>();
            let packet = encoder.encode_frame(&pcm).unwrap();
            granule += encoder.frame_samples() as u64;
            let end = if frame == 3 {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            writer.write_packet(packet, 1, end, granule).unwrap();
        }
        let bytes = writer.into_inner();
        let path = Path::new("roundtrip.spx");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "Speex");
        assert_eq!(info.sample_rate, 8_000);
        assert_eq!(info.channels, 1);
        assert!((info.duration_secs - 0.08).abs() < 0.001);
        let mut count = 0;
        let (rate, channels) = decode_chunks(path, &reader, |chunk| {
            count += chunk.len();
            true
        })
        .unwrap();
        assert_eq!((rate, channels), (8_000, 1));
        assert_eq!(count, 4 * 160);
    }

    #[test]
    fn reads_sample_rate_from_a_shorten_wav_header() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&176_400u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        assert_eq!(shorten_audio_format(&wav), Some((44_100, 2, 16)));
    }

    #[test]
    fn reads_sample_rate_from_a_shorten_aiff_header() {
        let mut aiff = Vec::new();
        aiff.extend_from_slice(b"FORM");
        aiff.extend_from_slice(&0u32.to_be_bytes());
        aiff.extend_from_slice(b"AIFFCOMM");
        aiff.extend_from_slice(&18u32.to_be_bytes());
        aiff.extend_from_slice(&2u16.to_be_bytes());
        aiff.extend_from_slice(&0u32.to_be_bytes());
        aiff.extend_from_slice(&16u16.to_be_bytes());
        aiff.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        assert_eq!(shorten_audio_format(&aiff), Some((44_100, 2, 16)));
    }

    #[test]
    fn mp1_round_trip_decodes_layer_one() {
        let params = oxideav_mp1::EncodeParams {
            bitrate: oxideav_mp1::Bitrate::Fixed(192),
            free_format_kbps: None,
            sampling_frequency: 44_100,
            mode: oxideav_mp1::Mode::Stereo,
            emit_crc: false,
            layer: oxideav_mp1::LayerSelect::LayerI,
            psychoacoustic: false,
            psy_model: Default::default(),
            vbr_target_mnr_db: None,
        };
        let mut encoder = oxideav_mp1::Mp1FrameEncoder::new(params);
        let mut bytes = Vec::new();
        for frame in 0..8 {
            let mut pcm = Vec::with_capacity(384 * 2);
            for index in 0..384 {
                let phase = (frame * 384 + index) as f64 * 0.01;
                pcm.push(phase.sin() * 0.5);
                pcm.push((phase + 0.7).sin() * 0.5);
            }
            bytes.extend(encoder.encode_frame(&pcm).unwrap());
        }
        let path = Path::new("roundtrip.mp1");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "MP1");
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.channels, 2);
        let mut count = 0;
        let (rate, channels) = decode_chunks(path, &reader, |chunk| {
            count += chunk.len();
            true
        })
        .unwrap();
        assert_eq!((rate, channels), (44_100, 2));
        assert_eq!(count, 8 * 384 * 2);
    }

    #[test]
    fn shorten_round_trip_uses_the_wav_header_sample_rate() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&176_400u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());

        let mut samples = Vec::new();
        for frame in 0..1024 {
            for channel in 0..2 {
                let value = ((frame as f64 * 0.01 + channel as f64).sin() * 12_000.0) as i32;
                samples.push(value);
            }
        }
        let header = oxideav_shorten::ShortenStreamHeader {
            version: 2,
            filetype: 5,
            channels: 2,
            blocksize: 256,
            maxlpcorder: 0,
            meanblocks: 4,
            skipbytes: 0,
        };
        let bytes = oxideav_shorten::encode_stream(&header, &samples, &wav).unwrap();
        let path = Path::new("roundtrip.shn");
        let reader = SourceReader::from_bytes_for_test(path, bytes);
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "Shorten");
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.channels, 2);
        assert!((info.duration_secs - 1024.0 / 44_100.0).abs() < 0.001);
        let mut count = 0;
        let (rate, channels) = decode_chunks(path, &reader, |chunk| {
            count += chunk.len();
            true
        })
        .unwrap();
        assert_eq!((rate, channels), (44_100, 2));
        assert_eq!(count, 2048);
    }

    #[test]
    fn musepack_round_trip_decodes_sv8() {
        let mut pcm = Vec::new();
        for frame in 0..4410 {
            for channel in 0..2 {
                let value = ((frame as f64 * 0.05 + channel as f64).sin() * 8_000.0) as i16;
                pcm.push(value);
            }
        }
        let encoded = oxideav_musepack::sv8_file_encode::encode_sv8_from_pcm_s16(
            &pcm,
            2,
            0,
            &oxideav_musepack::sv8_file_encode::Sv8EncoderSettings::default(),
        )
        .unwrap();
        let path = Path::new("roundtrip.mpc");
        let reader = SourceReader::from_bytes_for_test(path, encoded.bytes);
        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "Musepack");
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.channels, 2);
        let mut count = 0;
        let (rate, channels) = decode_chunks(path, &reader, |chunk| {
            count += chunk.len();
            true
        })
        .unwrap();
        assert_eq!((rate, channels), (44_100, 2));
        assert!(count > 0);
    }

    #[test]
    fn ac4_frame_length_is_scaled_for_high_rates() {
        let info = |rate, length| oxideav_ac4::toc::Ac4FrameInfo {
            bitstream_version: 2,
            sequence_counter: 0,
            fs_index: 1,
            base_sample_rate: 48_000,
            sample_rate: rate,
            frame_rate_index: 0,
            frame_rate_milli: 24_000,
            frame_length: length,
            b_iframe_global: true,
            channels: 2,
            n_presentations: 1,
            n_substreams: 1,
            substream_sizes: Vec::new(),
            payload_base: 0,
            presentations: Vec::new(),
            toc_size: 0,
            ajoc_substreams: Vec::new(),
            obj_substreams: Vec::new(),
            oamd_substreams: Vec::new(),
            first_chan_mode: None,
            immersive_presence: None,
        };
        assert_eq!(ac4_samples(&info(48_000, 1024)), 1024);
        assert_eq!(ac4_samples(&info(96_000, 1024)), 2048);
        assert_eq!(ac4_samples(&info(192_000, 1024)), 4096);
    }
}
