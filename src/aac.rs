//! AAC decoding through the pure-Rust `fdk-aac-rs` port of the Fraunhofer FDK
//! AAC Codec Library.
//!
//! The module supports:
//!
//! * AAC files with an ADTS, ADIF or LATM/LOAS transport header;
//! * AAC access units stored in MP4/M4A/M4B, Matroska/WebM and other containers
//!   handled by the player's Symphonia demuxers (the AudioSpecificConfig is
//!   read from the container's codec private data).
//!
//! FDK itself selects the Audio Object Type from the stream: AAC-LC, HE-AAC,
//! HE-AAC v2, AAC-LD, AAC-ELD (with LD-SBR), ELDv2 and USAC/xHE-AAC are all
//! decoded by the same decoder.  MPEG-D DRC, DVB/MPEG metadata, downmixing,
//! the limiter and error concealment are enabled by the port with their
//! standard defaults.

use anyhow::{anyhow, bail, Result};
use fdk_aac_rs::decoder::{DecodeFlags, Decoder, DecoderError, StreamInfo, Transport};

use symphonia::core::codecs::CODEC_TYPE_AAC;
use symphonia::core::formats::{FormatReader, Track};

use std::path::Path;

use super::{audio_extension, bitrate_for, channel_count_or_stereo, FileInfo, SourceReader};

/// Maximum number of interleaved `i16` samples FDK may write for one frame.
/// The largest AAC frame is 2048 samples per channel; eight output channels
/// (including MPEG Surround) fit comfortably.
const PCM_CAPACITY: usize = 8 * 2048;

/// Extensions decoded directly from a raw AAC transport stream.
pub(crate) fn is_source(path: &Path) -> bool {
    matches!(
        audio_extension(path).as_deref(),
        Some("aac" | "adif" | "latm" | "loas")
    )
}

/// The transport carried by a raw AAC file.
pub(crate) fn detect_transport(bytes: &[u8]) -> Transport {
    let probe = &bytes[..bytes.len().min(64 * 1024)];
    if probe.starts_with(b"ADIF") {
        Transport::Adif
    } else if is_adts(probe) {
        Transport::Adts
    } else if is_loas(probe) {
        Transport::Loas
    } else if probe.windows(4).any(|window| window == b"ADIF") {
        // Some .aac files start with an ID3 tag before the ADIF header.
        Transport::Adif
    } else if find_adts_sync(probe, 0).is_some() {
        Transport::Adts
    } else if find_loas_sync(probe).is_some() {
        // LOAS/LATM syncword 0x2B7 (11 bits).
        Transport::Loas
    } else {
        // LATM with in-band StreamMuxConfig.  This is also the least
        // surprising fallback for a headerless .aac file.
        Transport::LatmMcp1
    }
}

fn is_adts(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] & 0xF6 == 0xF0
}

fn is_loas(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x56 && bytes[1] & 0xE0 == 0xE0
}

fn find_adts_sync(bytes: &[u8], from: usize) -> Option<usize> {
    let mut offset = from;
    while offset + 2 <= bytes.len() {
        if is_adts(&bytes[offset..]) {
            return Some(offset);
        }
        offset += 1;
    }
    None
}

fn find_loas_sync(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(2)
        .position(|window| window[0] == 0x56 && window[1] & 0xE0 == 0xE0)
}

/// The AudioSpecificConfig of an AAC track, or a minimal AAC-LC config built
/// from the container's sample rate and channel count when the container does
/// not carry one.
pub(crate) fn config_for_track(track: &Track) -> Result<Vec<u8>> {
    if let Some(extra_data) = &track.codec_params.extra_data {
        if !extra_data.is_empty() {
            return Ok(extra_data.to_vec());
        }
    }

    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| anyhow!("AAC track has no sample rate"))?;
    let channels = track
        .codec_params
        .channels
        .map(|channels| channels.count())
        .unwrap_or(2)
        .clamp(1, 7);
    build_lc_config(sample_rate, channels as u8)
}

pub(crate) fn build_lc_config(sample_rate: u32, channels: u8) -> Result<Vec<u8>> {
    const RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let mut bits: Vec<bool> = Vec::new();
    // audioObjectType = 2 (AAC-LC), 5 bits.
    push_bits(&mut bits, 2, 5);
    if let Some(index) = RATES.iter().position(|rate| *rate == sample_rate) {
        push_bits(&mut bits, index as u32, 4);
        push_bits(&mut bits, channels as u32, 4);
    } else {
        // Escape value 15 followed by the explicit 24-bit sampling frequency.
        push_bits(&mut bits, 15, 4);
        push_bits(&mut bits, sample_rate, 24);
        push_bits(&mut bits, channels as u32, 4);
    }
    // GASpecificConfig: frameLengthFlag, dependsOnCoreCoder, extensionFlag.
    push_bits(&mut bits, 0, 3);

    let mut config = Vec::with_capacity(bits.len().div_ceil(8));
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for (index, bit) in chunk.iter().enumerate() {
            if *bit {
                byte |= 1 << (7 - index);
            }
        }
        config.push(byte);
    }
    Ok(config)
}

fn push_bits(bits: &mut Vec<bool>, value: u32, count: u32) {
    for shift in (0..count).rev() {
        bits.push((value >> shift) & 1 != 0);
    }
}

/// A human-readable name for the Audio Object Type reported by FDK.
pub(crate) fn codec_label(aot: i32) -> &'static str {
    match aot {
        1 => "AAC Main",
        2 => "AAC-LC",
        3 => "AAC SSR",
        4 => "AAC LTP",
        5 => "HE-AAC",
        17 => "AAC-ER LC",
        19 => "AAC-ER LTP",
        20 => "AAC-ER Scalable",
        23 => "AAC-LD",
        29 => "HE-AAC v2",
        39 => "AAC-ELD",
        42 => "xHE-AAC (USAC)",
        _ => "AAC",
    }
}

/// One FDK decoder, fed with access units and producing interleaved `f32`.
pub(crate) struct AacFrameDecoder {
    decoder: Decoder,
    pcm: Vec<i16>,
    sample_rate: u32,
    channels: u16,
    aot: i32,
    aac_sample_rate: u32,
    aac_samples_per_frame: u32,
    fed_bytes: u64,
    decoded_samples: u64,
}

impl AacFrameDecoder {
    pub(crate) fn new(transport: Transport) -> Result<Self> {
        Ok(Self {
            decoder: Decoder::new(transport)?,
            pcm: vec![0i16; PCM_CAPACITY],
            sample_rate: 0,
            channels: 0,
            aot: 0,
            aac_sample_rate: 0,
            aac_samples_per_frame: 0,
            fed_bytes: 0,
            decoded_samples: 0,
        })
    }

    pub(crate) fn with_config(config: &[u8]) -> Result<Self> {
        let mut decoder = Decoder::new(Transport::Raw)?;
        decoder.config_raw(config)?;
        Ok(Self {
            decoder,
            pcm: vec![0i16; PCM_CAPACITY],
            sample_rate: 0,
            channels: 0,
            aot: 0,
            aac_sample_rate: 0,
            aac_samples_per_frame: 0,
            fed_bytes: 0,
            decoded_samples: 0,
        })
    }

    pub(crate) fn from_track(track: &Track) -> Result<Self> {
        let config = config_for_track(track)?;
        Self::with_config(&config)
    }

    pub(crate) fn stream_info(&self) -> StreamInfo {
        self.decoder.stream_info()
    }

    pub(crate) fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub(crate) fn channels(&self) -> u16 {
        self.channels
    }

    pub(crate) fn aot(&self) -> i32 {
        self.aot
    }

    pub(crate) fn aac_sample_rate(&self) -> u32 {
        self.aac_sample_rate
    }

    pub(crate) fn aac_samples_per_frame(&self) -> u32 {
        self.aac_samples_per_frame
    }

    pub(crate) fn fed_bytes(&self) -> u64 {
        self.fed_bytes
    }

    pub(crate) fn format(&self) -> (u32, u16) {
        (self.sample_rate.max(1), self.channels.max(1))
    }

    /// Duration estimated from the bytes decoded so far.  Useful for raw
    /// transports whose frame headers do not carry a frame count.
    pub(crate) fn estimated_duration(&self, total_bytes: u64) -> Option<f64> {
        if self.decoded_samples == 0 || self.sample_rate == 0 || self.fed_bytes == 0 {
            return None;
        }
        let decoded_seconds = self.decoded_samples as f64 / self.sample_rate as f64;
        if decoded_seconds <= 0.0 {
            return None;
        }
        let bytes_per_second = self.fed_bytes as f64 / decoded_seconds;
        Some(total_bytes as f64 / bytes_per_second)
    }

    /// Feeds one access unit (or a block of transport frames) and emits every
    /// decoded PCM frame.  Returns `false` when the callback asks to stop.
    pub(crate) fn push(
        &mut self,
        data: &[u8],
        on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
    ) -> Result<bool> {
        if data.is_empty() {
            return Ok(true);
        }
        let mut input = data;
        loop {
            let consumed = self.decoder.fill(input)?;
            self.fed_bytes = self.fed_bytes.saturating_add(consumed as u64);
            input = &input[consumed..];
            let (frames, keep_going) = self.decode_available(on_chunk)?;
            if !keep_going {
                return Ok(false);
            }
            if input.is_empty() {
                return Ok(true);
            }
            if consumed == 0 && frames == 0 {
                bail!("AAC decoder made no progress; access unit exceeds its input buffer");
            }
        }
    }

    fn decode_available(
        &mut self,
        on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
    ) -> Result<(usize, bool)> {
        let mut frames = 0;
        loop {
            match self
                .decoder
                .decode_frame(&mut self.pcm, DecodeFlags::empty())
            {
                Ok(frame) => {
                    frames += 1;
                    let samples: Vec<f32> = frame
                        .samples()
                        .iter()
                        .map(|sample| *sample as f32 / 32768.0)
                        .collect();
                    drop(frame);
                    self.refresh_info();
                    self.decoded_samples = self
                        .decoded_samples
                        .saturating_add((samples.len() / self.channels.max(1) as usize) as u64);
                    if !samples.is_empty() && !on_chunk(samples) {
                        return Ok((frames, false));
                    }
                }
                Err(DecoderError::NotEnoughBits) => return Ok((frames, true)),
                // A concealed frame is returned as Ok above.  Any other decode
                // error means the frame was discarded; tolerate it the same way
                // the streaming player tolerates damaged packets.
                Err(error) if error.is_decode_error() => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn refresh_info(&mut self) {
        let info = self.decoder.stream_info();
        if info.sample_rate() > 0 {
            self.sample_rate = info.sample_rate() as u32;
        }
        if info.num_channels() > 0 {
            self.channels = info.num_channels() as u16;
        }
        if info.aot() > 0 {
            self.aot = info.aot();
        }
        if info.aac_sample_rate() > 0 {
            self.aac_sample_rate = info.aac_sample_rate() as u32;
        }
        if info.aac_samples_per_frame() > 0 {
            self.aac_samples_per_frame = info.aac_samples_per_frame() as u32;
        }
    }
}

/// Metadata for a raw AAC file (`.aac`, `.adif`, `.latm`, `.loas`).
pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let transport = detect_transport(&bytes);
    let mut decoder = AacFrameDecoder::new(transport)?;

    // Decode just enough input to obtain the real output format.  FDK reports
    // SBR/PS/USAC rates and channel layouts after the first frame.  For raw
    // transports without a frame count, keep a little more input so the
    // average bitrate can be measured.
    let mut offset = 0;
    while offset < bytes.len() {
        let end = (offset + 64 * 1024).min(bytes.len());
        decoder.push(&bytes[offset..end], &mut |_| true)?;
        offset = end;
        if decoder.sample_rate() != 0
            && (transport == Transport::Adts || decoder.fed_bytes() >= 64 * 1024)
        {
            break;
        }
    }

    let sample_rate = decoder.sample_rate().max(1);
    let channels = if decoder.channels() == 0 {
        channel_count_or_stereo(0)
    } else {
        decoder.channels()
    };
    let file_size = reader.len().unwrap_or(0);
    let duration_secs = raw_duration(&bytes, transport, &decoder)
        .or_else(|| decoder.estimated_duration(bytes.len() as u64))
        .unwrap_or_else(|| {
            let bit_rate = decoder.stream_info().bit_rate();
            if bit_rate > 0 {
                bytes.len() as f64 * 8.0 / bit_rate as f64
            } else {
                0.0
            }
        });
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: codec_label(decoder.aot()).to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn raw_duration(bytes: &[u8], transport: Transport, decoder: &AacFrameDecoder) -> Option<f64> {
    if transport != Transport::Adts {
        return None;
    }
    let core_rate = decoder.aac_sample_rate().max(1) as f64;
    let samples_per_frame = decoder.aac_samples_per_frame().max(1) as u64;
    let mut offset = 0;
    let mut total_samples = 0u64;
    let mut frames = 0u64;
    while offset + 7 <= bytes.len() {
        if !is_adts(&bytes[offset..]) {
            match find_adts_sync(bytes, offset + 1) {
                Some(next) => offset = next,
                None => break,
            }
            continue;
        }
        let protection_absent = bytes[offset + 1] & 1;
        let header_len = if protection_absent != 0 { 7 } else { 9 };
        let frame_len = (((bytes[offset + 3] & 0x03) as usize) << 11)
            | ((bytes[offset + 4] as usize) << 3)
            | ((bytes[offset + 5] as usize) >> 5);
        if frame_len < header_len || offset + frame_len > bytes.len() {
            break;
        }
        let raw_data_blocks = (bytes[offset + 6] & 0x03) as u64 + 1;
        total_samples += raw_data_blocks * samples_per_frame;
        frames += 1;
        offset += frame_len;
    }
    if frames == 0 {
        None
    } else {
        Some(total_samples as f64 / core_rate)
    }
}

/// Metadata for AAC inside an ISO-BMFF, Matroska/WebM or similar container.
pub(crate) fn get_container_info(
    path: &Path,
    reader: &SourceReader,
    format: &mut dyn FormatReader,
    track: &Track,
) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let mut decoder = AacFrameDecoder::from_track(track)?;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track.id || packet.data.is_empty() {
            continue;
        }
        decoder.push(&packet.data, &mut |_| true)?;
        if decoder.sample_rate() != 0 {
            break;
        }
    }

    let fallback_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let sample_rate = if decoder.sample_rate() == 0 {
        fallback_rate
    } else {
        decoder.sample_rate()
    };
    let channels = if decoder.channels() == 0 {
        channel_count_or_stereo(track.codec_params.channels.unwrap_or_default().count())
    } else {
        decoder.channels()
    };
    let duration_secs = super::track_duration_secs(track, fallback_rate, file_size);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: codec_label(decoder.aot()).to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

/// Decodes a raw AAC file with its ADTS/ADIF/LATM/LOAS transport header.
pub(crate) fn decode_raw(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let mut decoder = AacFrameDecoder::new(detect_transport(&bytes))?;
    decoder.push(&bytes, &mut on_chunk)?;
    Ok(decoder.format())
}

/// Decodes the AAC track of a container.  The container/demuxer is handled by
/// Symphonia; only the codec itself is decoded by FDK.
pub(crate) fn decode_container(
    format: &mut dyn FormatReader,
    track: &Track,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut decoder = AacFrameDecoder::from_track(track)?;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track.id || packet.data.is_empty() {
            continue;
        }
        if !decoder.push(&packet.data, &mut on_chunk)? {
            break;
        }
    }
    Ok(decoder.format())
}

/// Whether a probe result is an AAC track that this module can decode.
pub(crate) fn is_aac_track(track: &Track) -> bool {
    track.codec_params.codec == CODEC_TYPE_AAC
}

#[cfg(test)]
mod tests {
    use super::{build_lc_config, codec_label, detect_transport, is_adts};
    use fdk_aac_rs::decoder::Transport;

    #[test]
    fn detects_raw_aac_transports() {
        assert_eq!(detect_transport(b"ADIF...."), Transport::Adif);
        assert_eq!(
            detect_transport(&[0xFF, 0xF1, 0x50, 0x80, 0, 0, 0]),
            Transport::Adts
        );
        assert_eq!(detect_transport(&[0x56, 0xE0, 0x00]), Transport::Loas);
        assert_eq!(detect_transport(&[0x00, 0x01]), Transport::LatmMcp1);
        assert!(is_adts(&[0xFF, 0xF8, 0x00]));
    }

    #[test]
    fn builds_aac_lc_audio_specific_config() {
        // 44.1 kHz stereo, AAC-LC: 0x12 0x10.
        assert_eq!(build_lc_config(44_100, 2).unwrap(), vec![0x12, 0x10]);
    }

    #[test]
    fn names_common_audio_object_types() {
        assert_eq!(codec_label(2), "AAC-LC");
        assert_eq!(codec_label(5), "HE-AAC");
        assert_eq!(codec_label(29), "HE-AAC v2");
        assert_eq!(codec_label(39), "AAC-ELD");
        assert_eq!(codec_label(42), "xHE-AAC (USAC)");
    }
}
