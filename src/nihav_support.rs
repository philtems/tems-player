//! RealAudio and RealMedia support through the NihAV crates.
//!
//! NihAV supplies the RealMedia/RealAudio demuxers and the audio decoders for
//! every audio stream type found in those containers:
//!
//! * RealAudio 1.0 (14.4 kbit/s)
//! * RealAudio 2.0 (28.8 kbit/s)
//! * RealAudio Cook
//! * RealAudio Lossless (RALF)
//! * RealAudio SIPR
//! * ATRAC3
//! * AC-3 (`dnet`)
//! * AAC (`raac`/`racp`)
//!
//! Video streams are registered neither for demuxing nor decoding: a
//! RealMedia file that also contains video is handled by selecting and
//! decoding its first audio stream only.

use anyhow::{anyhow, bail, Context, Result};
use nihav_commonfmt::generic_register_all_decoders;
use nihav_core::codecs::{NADecoderSupport, RegisteredDecoders};
use nihav_core::demuxers::{create_demuxer, Demuxer, DemuxerError, RegisteredDemuxers};
use nihav_core::frame::{
    FrameType, NABufferType, NACodecInfoRef, NAPacket, NAStreamRef, NATimeInfo, StreamType,
};
use nihav_core::io::byteio::{ByteReader, FileReader};
use nihav_mpeg::mpeg_register_all_decoders;
use nihav_realmedia::{realmedia_register_all_decoders, realmedia_register_all_demuxers};
use std::io::Read;
use std::path::Path;

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Container {
    RealAudio,
    RealMedia,
    RealIvr,
}

/// Extensions owned by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    matches!(
        audio_extension(path).as_deref(),
        Some("ra" | "rm" | "rmvb" | "rma" | "ivr")
    )
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    with_demuxer(reader, |dmx| {
        let stream = select_audio_stream(dmx).context("No audio stream found in RealMedia file")?;
        let info = stream.get_info();
        let ainfo = match info.get_properties() {
            nihav_core::frame::NACodecTypeInfo::Audio(ainfo) => ainfo,
            _ => bail!("The selected RealMedia stream is not audio"),
        };

        let mut duration_secs = stream_duration_secs(&stream);
        if duration_secs <= 0.0 {
            duration_secs = dmx.get_duration() as f64 / 1000.0;
        }

        let file_size = reader.len().unwrap_or(0);
        if !duration_is_plausible(duration_secs, file_size)
            || matches!(info.get_name(), "ra14.4" | "ra28.8" | "aac")
        {
            duration_secs = scan_duration_secs(
                dmx,
                stream.get_id(),
                info.get_name(),
                ainfo.sample_rate,
                ainfo.block_len,
            )?
            .or_else(|| estimated_duration_secs(info.get_name(), file_size))
            .unwrap_or(0.0);
        }
        Ok(FileInfo {
            path: path.to_path_buf(),
            sample_rate: ainfo.sample_rate.max(1),
            channels: ainfo.channels.max(1) as u16,
            duration_secs,
            codec: codec_label(info.get_name()).to_string(),
            file_size,
            bitrate: bitrate_for(file_size, duration_secs),
        })
    })
}

pub(crate) fn decode_chunks(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    with_demuxer(reader, |dmx| {
        let stream = select_audio_stream(dmx).context("No audio stream found in RealMedia file")?;
        let stream_id = stream.get_id();
        let info = stream.get_info();
        let codec_name = info.get_name();

        if codec_name == "ac3" {
            return decode_realaudio_ac3(dmx, stream_id, &mut on_chunk);
        }
        if codec_name == "aac" {
            return decode_realaudio_aac(dmx, stream_id, &info, &mut on_chunk);
        }
        if matches!(codec_name, "cook" | "ralf" | "atrac3") && info.get_extradata().is_none() {
            bail!("RealMedia stream '{codec_name}' is missing its codec configuration");
        }

        let registry = decoder_registry();
        let create = registry
            .find_decoder(codec_name)
            .with_context(|| format!("Unsupported RealAudio codec '{codec_name}'"))?;
        let mut decoder = create();
        let mut support = NADecoderSupport::new();
        decoder.init(&mut support, info.clone()).map_err(|error| {
            anyhow!("Could not initialise RealAudio decoder '{codec_name}': {error:?}")
        })?;

        let mut sample_rate = match info.get_properties() {
            nihav_core::frame::NACodecTypeInfo::Audio(ainfo) => ainfo.sample_rate.max(1),
            _ => 0,
        };
        let mut channels = match info.get_properties() {
            nihav_core::frame::NACodecTypeInfo::Audio(ainfo) => ainfo.channels.max(1) as u16,
            _ => 0,
        };
        let mut decoded_any = false;

        loop {
            let packet = match dmx.get_frame() {
                Ok(packet) => packet,
                Err(DemuxerError::EOF) => break,
                Err(DemuxerError::TryAgain) => continue,
                Err(error) => {
                    if decoded_any {
                        break;
                    }
                    return Err(anyhow!("RealMedia demuxing failed: {error:?}"));
                }
            };
            if packet.get_stream().get_id() != stream_id || packet.get_buffer().is_empty() {
                continue;
            }

            let frame = match decoder.decode(&mut support, &packet) {
                Ok(frame) => frame,
                Err(_) => continue,
            };
            if matches!(frame.get_frame_type(), FrameType::Skip) {
                continue;
            }

            let buffer = frame.get_buffer();
            if let Some(ainfo) = buffer.get_audio_info() {
                if ainfo.sample_rate != 0 {
                    sample_rate = ainfo.sample_rate;
                }
                if ainfo.channels != 0 {
                    channels = ainfo.channels as u16;
                }
            }
            let Some(samples) = audio_buffer_to_f32(&buffer) else {
                continue;
            };
            if samples.is_empty() {
                continue;
            }
            decoded_any = true;
            if !on_chunk(samples) {
                break;
            }
        }

        if !decoded_any {
            bail!("No decodable audio frame found in RealMedia file");
        }
        Ok((sample_rate.max(1), channels.max(1)))
    })
}

fn with_demuxer<R>(
    reader: &SourceReader,
    action: impl FnOnce(&mut Demuxer<'_>) -> Result<R>,
) -> Result<R> {
    let container = detect_container(reader)?;
    let demuxer_name = match container {
        Container::RealAudio => "realaudio",
        Container::RealMedia => "realmedia",
        Container::RealIvr => "real_ivr",
    };

    let mut registry = RegisteredDemuxers::new();
    realmedia_register_all_demuxers(&mut registry);
    let creator = registry
        .find_demuxer(demuxer_name)
        .with_context(|| format!("NihAV demuxer '{demuxer_name}' is not available"))?;

    let file = reader.open_read()?;
    let mut file_reader = FileReader::new_read(file);
    let mut byte_reader = ByteReader::new(&mut file_reader);
    let mut demuxer = create_demuxer(creator, &mut byte_reader)
        .map_err(|error| anyhow!("Could not open RealMedia file: {error:?}"))?;
    action(&mut demuxer)
}

fn detect_container(reader: &SourceReader) -> Result<Container> {
    let mut magic = [0u8; 4];
    reader
        .open_read()?
        .read_exact(&mut magic)
        .context("The RealMedia/RealAudio file is too short")?;
    match &magic {
        b".ra\xFD" => Ok(Container::RealAudio),
        b".RMF" | b".RMP" => Ok(Container::RealMedia),
        b".R1M" | b".REC" => Ok(Container::RealIvr),
        _ => bail!("Not a RealMedia or RealAudio file"),
    }
}

fn decoder_registry() -> RegisteredDecoders {
    let mut registry = RegisteredDecoders::new();
    // SIPR, ATRAC3 and AC-3 live in the common format crate.
    generic_register_all_decoders(&mut registry);
    // RealMedia AAC uses the MPEG AAC decoder.
    mpeg_register_all_decoders(&mut registry);
    // RealAudio 14.4/28.8, Cook and RealAudio Lossless.
    realmedia_register_all_decoders(&mut registry);
    registry
}

fn select_audio_stream(dmx: &mut Demuxer<'_>) -> Option<NAStreamRef> {
    let mut selected = None;
    for index in 0..dmx.get_num_streams() {
        let stream = dmx.get_stream(index)?;
        let is_audio = stream.get_media_type() == StreamType::Audio && stream.get_info().is_audio();
        if selected.is_none() && is_audio {
            selected = Some(stream);
        } else {
            // Do not waste time demuxing and decoding video or extra audio
            // streams. NihAV's Demuxer then only returns the selected stream.
            dmx.set_ignored_stream(index);
        }
    }
    selected
}

fn stream_duration_secs(stream: &NAStreamRef) -> f64 {
    let (tb_num, tb_den) = stream.get_timebase();
    let duration_ms = NATimeInfo::ts_to_time(stream.get_duration(), 1000, tb_num, tb_den);
    duration_ms as f64 / 1000.0
}

fn duration_is_plausible(duration_secs: f64, file_size: u64) -> bool {
    if duration_secs <= 0.0 || file_size == 0 {
        return false;
    }
    let bits_per_second = file_size as f64 * 8.0 / duration_secs;
    (1_000.0..=20_000_000.0).contains(&bits_per_second)
}

fn estimated_duration_secs(codec: &str, file_size: u64) -> Option<f64> {
    // RealAudio 14.4 and 28.8 have fixed bitrates, which lets us recover a
    // usable duration when a container header carries a bogus byte count
    // (some encoders write placeholder values in standalone .ra files).
    let bitrate = match codec {
        "ra14.4" => 14_400.0,
        "ra28.8" => 28_800.0,
        _ => return None,
    };
    (file_size > 0).then_some(file_size as f64 * 8.0 / bitrate)
}

/// Counts demultiplexed packets and derives the duration from the samples
/// each codec produces per packet.  This only reads container headers and
/// packet payloads; no audio is decoded.
fn scan_duration_secs(
    dmx: &mut Demuxer<'_>,
    stream_id: u32,
    codec: &str,
    sample_rate: u32,
    block_len: usize,
) -> Result<Option<f64>> {
    let sample_rate = sample_rate.max(1) as f64;
    let mut samples = 0.0f64;
    while let Some(packet) = next_audio_packet(dmx, stream_id)? {
        let packet_len = packet.get_buffer().len();
        let packet_samples = match codec {
            "ra14.4" => (packet_len / 20 * 160) as f64,
            "ra28.8" => (packet_len / 38 * 160) as f64,
            "ac3" => 1_536.0,
            "aac" | "atrac3" => 1_024.0,
            "sipr" => match block_len {
                20 => 160.0,
                19 => 144.0,
                29 => 288.0,
                37 => 480.0,
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        if packet_samples <= 0.0 {
            return Ok(None);
        }
        samples += packet_samples;
    }
    Ok((samples > 0.0).then_some(samples / sample_rate))
}

fn next_audio_packet(dmx: &mut Demuxer<'_>, stream_id: u32) -> Result<Option<NAPacket>> {
    loop {
        match dmx.get_frame() {
            Ok(packet) => {
                if packet.get_stream().get_id() == stream_id {
                    return Ok(Some(packet));
                }
            }
            Err(DemuxerError::EOF) => return Ok(None),
            Err(DemuxerError::TryAgain) => continue,
            Err(error) => return Err(anyhow!("RealMedia demuxing failed: {error:?}")),
        }
    }
}

/// RealMedia stores AC-3 (`dnet`) syncframes with 16-bit words in reverse
/// byte order.  OxideAV's AC-3 decoder expects the normal 0x0B77 ordering, so
/// the packets are copied and, when necessary, words are swapped back before
/// decoding.  Using OxideAV here also avoids the NihAV AC-3 decoder's
/// instability on some valid streams.
fn decode_realaudio_ac3(
    dmx: &mut Demuxer<'_>,
    stream_id: u32,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut bytes = Vec::new();
    let mut swap_words = None;
    while let Some(packet) = next_audio_packet(dmx, stream_id)? {
        let buffer = packet.get_buffer();
        if buffer.is_empty() {
            continue;
        }
        let packet_swapped = buffer.len() >= 2 && buffer[0] == 0x77 && buffer[1] == 0x0B;
        let swap = *swap_words.get_or_insert(packet_swapped);
        let start = bytes.len();
        bytes.extend_from_slice(&buffer);
        if swap {
            let end = bytes.len() - (bytes.len() - start) % 2;
            for index in (start..end).step_by(2) {
                bytes.swap(index, index + 1);
            }
        }
    }
    if bytes.is_empty() {
        bail!("No AC-3 packet found in RealMedia file");
    }
    crate::oxideav_support::decode_ac3_bytes(bytes, on_chunk)
}

/// RealMedia AAC (`raac`/`racp`) access units are decoded with the same FDK
/// port as the other AAC paths.  Some RealMedia files omit the
/// AudioSpecificConfig, so a minimal AAC-LC configuration is built from the
/// stream's sample rate and channel count in that case.
fn decode_realaudio_aac(
    dmx: &mut Demuxer<'_>,
    stream_id: u32,
    info: &NACodecInfoRef,
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let ainfo = match info.get_properties() {
        nihav_core::frame::NACodecTypeInfo::Audio(ainfo) => ainfo,
        _ => bail!("The selected RealMedia AAC stream has no audio parameters"),
    };
    let fallback_config =
        crate::aac::build_lc_config(ainfo.sample_rate.max(1), ainfo.channels.clamp(1, 7))?;

    let mut decoder = info
        .get_extradata()
        .filter(|extra| !extra.is_empty())
        .and_then(|extra| crate::aac::AacFrameDecoder::with_config(extra.as_slice()).ok())
        .map(Ok)
        .unwrap_or_else(|| crate::aac::AacFrameDecoder::with_config(&fallback_config))?;

    let mut packets = 0usize;
    while let Some(packet) = next_audio_packet(dmx, stream_id)? {
        let buffer = packet.get_buffer();
        if buffer.is_empty() {
            continue;
        }
        packets += 1;
        if !decoder.push(&buffer, on_chunk)? {
            break;
        }
    }
    if packets == 0 || decoder.sample_rate() == 0 {
        bail!("No decodable AAC packet found in RealMedia file");
    }
    Ok(decoder.format())
}

fn codec_label(name: &str) -> &'static str {
    match name {
        "ra14.4" => "RealAudio 1.0 (14.4)",
        "ra28.8" => "RealAudio 2.0 (28.8)",
        "cook" => "RealAudio Cook",
        "ralf" => "RealAudio Lossless",
        "sipro" => "RealAudio SIPR",
        "atrac3" => "ATRAC3",
        "ac3" => "AC-3",
        "aac" => "AAC",
        _ => "RealAudio",
    }
}

fn audio_buffer_to_f32(buffer: &NABufferType) -> Option<Vec<f32>> {
    let ainfo = buffer.get_audio_info()?;
    let channels = ainfo.channels as usize;
    if channels == 0 {
        return None;
    }
    let frames = buffer.get_audio_length();
    let mut output = Vec::with_capacity(frames.saturating_mul(channels));

    match buffer {
        NABufferType::AudioU8(buf) => {
            let data = buf.get_data();
            for frame in 0..frames {
                for channel in 0..channels {
                    let index = buf.get_offset(channel) + frame * buf.get_step();
                    let sample = data.get(index).copied().unwrap_or(128);
                    output.push((sample as f32 - 128.0) / 128.0);
                }
            }
        }
        NABufferType::AudioI16(buf) => {
            let data = buf.get_data();
            for frame in 0..frames {
                for channel in 0..channels {
                    let index = buf.get_offset(channel) + frame * buf.get_step();
                    let sample = data.get(index).copied().unwrap_or(0);
                    output.push(sample as f32 / 32_768.0);
                }
            }
        }
        NABufferType::AudioI32(buf) => {
            let data = buf.get_data();
            for frame in 0..frames {
                for channel in 0..channels {
                    let index = buf.get_offset(channel) + frame * buf.get_step();
                    let sample = data.get(index).copied().unwrap_or(0);
                    output.push(sample as f32 / 2_147_483_648.0);
                }
            }
        }
        NABufferType::AudioF32(buf) => {
            let data = buf.get_data();
            for frame in 0..frames {
                for channel in 0..channels {
                    let index = buf.get_offset(channel) + frame * buf.get_step();
                    let sample = data.get(index).copied().unwrap_or(0.0);
                    output.push(sample.clamp(-1.0, 1.0));
                }
            }
        }
        // Packed audio is not produced by any of the RealMedia decoders.
        _ => return None,
    }

    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_realaudio_extensions() {
        for extension in ["ra", "rm", "rmvb", "rma", "ivr"] {
            assert!(
                is_source(Path::new(&format!("track.{extension}"))),
                "extension {extension}"
            );
        }
        assert!(!is_source(Path::new("track.mp3")));
    }

    #[test]
    fn detects_the_container_from_its_magic() {
        for (magic, expected) in [
            (b".ra\xFD\0".as_slice(), Container::RealAudio),
            (b".RMF\0\0\0".as_slice(), Container::RealMedia),
            (b".RMP\0\0\0".as_slice(), Container::RealMedia),
            (b".R1M\0\0\0".as_slice(), Container::RealIvr),
        ] {
            let path = Path::new("track.ra");
            let reader = SourceReader::from_bytes_for_test(path, magic.to_vec());
            assert_eq!(detect_container(&reader).unwrap(), expected);
        }
    }

    #[test]
    fn falls_back_to_a_realistic_duration_for_bad_headers() {
        assert!(!duration_is_plausible(333.12, 3_499));
        let estimated = estimated_duration_secs("ra14.4", 3_499).unwrap();
        assert!((estimated - 1.94).abs() < 0.05);
        assert_eq!(estimated_duration_secs("cook", 3_499), None);
    }
}
