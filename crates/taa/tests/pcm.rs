//! Raw PCM API: parity with the WAV path, round-trip, configuration and
//! validation.

use std::f64::consts::PI;

use taa::container::{nominal_frame_bytes, read_stream_header};
use taa::wav::{read_wav, write_wav, WavInfo};
use taa::{
    decode_pcm, decode_pcm_with_progress, decode_wav, encode_pcm, encode_pcm_with_progress,
    encode_wav, DecodeStatus, EncodeConfig, EncodeStatus, Error, PcmFormat, ShapeSmoothing,
};

fn stereo_signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x1234_5678u64;
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 80.0;
        let left = (2.0 * PI * 440.0 * t).sin() * 9000.0 + noise;
        let right = (2.0 * PI * 660.0 * t).sin() * 7000.0 - noise;
        out.push(left.clamp(-32768.0, 32767.0) as i16);
        out.push(right.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

fn burst_signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut out = vec![0i16; len * 2];
    for i in 0..len {
        let burst = (2048..3072).contains(&i);
        let value = if burst {
            let t = i as f64 / sample_rate as f64;
            (2.0 * PI * 1000.0 * t).sin() * 12000.0
        } else {
            0.0
        };
        out[2 * i] = value as i16;
        out[2 * i + 1] = value as i16;
    }
    out
}

fn wav_bytes(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let info = WavInfo {
        channels,
        sample_rate,
        bits_per_sample: 16,
        total_samples: samples.len() as u64,
    };
    let mut bytes = Vec::new();
    write_wav(&mut bytes, &info, samples).unwrap();
    bytes
}

fn block_types(taa: &[u8], sample_rate: u32) -> Vec<u8> {
    let nominal = nominal_frame_bytes(128_000, sample_rate);
    let mut pos = 21;
    let mut out = Vec::new();
    while pos + 4 <= taa.len() {
        let value = u32::from_be_bytes(taa[pos..pos + 4].try_into().unwrap());
        assert_eq!((value >> 20) & 0xFFF, 0xFFF, "frame sync");
        out.push(((value >> 5) & 0x3) as u8);
        let padding = (value >> 4) & 1 != 0;
        pos += nominal + usize::from(padding);
    }
    out
}

#[test]
fn pcm_encode_is_identical_to_wav_encode() {
    let sample_rate = 44_100u32;
    let samples = stereo_signal(sample_rate as usize, sample_rate);
    let wav = wav_bytes(&samples, sample_rate, 2);

    let mut from_wav = Vec::new();
    encode_wav(&wav[..], &mut from_wav, 128_000).unwrap();

    let mut from_pcm = Vec::new();
    encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        128_000,
        &mut from_pcm,
    )
    .unwrap();

    assert_eq!(from_wav, from_pcm);

    let header = read_stream_header(&mut &from_pcm[..]).unwrap();
    assert_eq!(header.sample_rate, sample_rate);
    assert_eq!(header.channels, 2);
    assert_eq!(header.bitrate, 128_000);
    assert_eq!(header.total_samples, sample_rate as u64);
}

#[test]
fn pcm_roundtrip_matches_wav_roundtrip() {
    let sample_rate = 48_000u32;
    let samples = stereo_signal(sample_rate as usize / 2, sample_rate);

    let mut taa = Vec::new();
    encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(192_000),
        &mut taa,
    )
    .unwrap();

    let mut raw = Vec::new();
    let info = decode_pcm(&taa[..], &mut raw).unwrap();
    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(info.channels, 2);
    assert_eq!(info.samples_per_channel, samples.len() as u64 / 2);
    assert_eq!(info.total_samples(), samples.len() as u64);
    assert!((info.duration_seconds() - 0.5).abs() < 1e-12);

    let decoded: Vec<i16> = raw
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    let mut wav = Vec::new();
    decode_wav(&taa[..], &mut wav).unwrap();
    let (_, from_wav) = read_wav(&wav[..]).unwrap();
    assert_eq!(decoded, from_wav);
    assert_eq!(decoded.len(), samples.len());
}

#[test]
fn pvq_profile_roundtrip_and_scalar_default() {
    let sample_rate = 48_000u32;
    let samples = stereo_signal(sample_rate as usize / 4, sample_rate);

    let mut scalar = Vec::new();
    encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(96_000),
        &mut scalar,
    )
    .unwrap();
    assert_eq!(read_stream_header(&mut &scalar[..]).unwrap().profile, 0);

    let mut pvq = Vec::new();
    encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(96_000).with_pvq(true),
        &mut pvq,
    )
    .unwrap();
    assert_eq!(read_stream_header(&mut &pvq[..]).unwrap().profile, 1);

    let mut raw = Vec::new();
    let info = decode_pcm(&pvq[..], &mut raw).unwrap();
    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(raw.len(), samples.len() * 2);
}

#[test]
fn reservoir_profile_roundtrip_and_validation() {
    let sample_rate = 44_100u32;
    let samples = stereo_signal(sample_rate as usize / 2, sample_rate);

    let mut taa = Vec::new();
    encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(64_000).with_reservoir(true),
        &mut taa,
    )
    .unwrap();
    let header = read_stream_header(&mut &taa[..]).unwrap();
    assert_eq!(header.profile, 2);

    let mut raw = Vec::new();
    let info = decode_pcm(&taa[..], &mut raw).unwrap();
    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(info.channels, 2);
    assert_eq!(info.samples_per_channel, samples.len() as u64 / 2);
    assert_eq!(raw.len(), samples.len() * 2);

    // A corrupted first-frame back pointer must be rejected, not panic.
    let mut bad = taa.clone();
    bad[25] = 0xFF;
    bad[24] &= !0x03;
    assert!(decode_pcm(&bad[..], &mut Vec::new()).is_err());

    // PVQ-lite and reservoir cannot be combined in profile 2.
    let config = EncodeConfig::new(64_000)
        .with_reservoir(true)
        .with_pvq(true);
    assert!(encode_pcm(
        &samples,
        PcmFormat::new(sample_rate, 2),
        config,
        &mut Vec::new()
    )
    .is_err());
}

#[test]
fn pcm_progress_reports_monotonic_status() {
    let sample_rate = 44_100u32;
    let samples = stereo_signal(20_000, sample_rate);

    let mut taa = Vec::new();
    let mut encode_statuses: Vec<EncodeStatus> = Vec::new();
    encode_pcm_with_progress(
        &samples,
        PcmFormat::new(sample_rate, 2),
        128_000,
        &mut taa,
        |status| encode_statuses.push(*status),
    )
    .unwrap();

    assert!(encode_statuses.len() > 2);
    assert_eq!(encode_statuses.first().unwrap().samples_encoded, 0);
    let last = encode_statuses.last().unwrap();
    assert!(last.is_complete());
    assert_eq!(last.samples_encoded, 20_000);
    assert_eq!(last.bytes_written(), taa.len() as u64);
    for pair in encode_statuses.windows(2) {
        assert!(pair[1].samples_encoded >= pair[0].samples_encoded);
        assert!(pair[1].bytes_written() >= pair[0].bytes_written());
    }

    let mut raw = Vec::new();
    let mut decode_statuses: Vec<DecodeStatus> = Vec::new();
    let info = decode_pcm_with_progress(&taa[..], &mut raw, |status| {
        decode_statuses.push(*status);
    })
    .unwrap();

    assert_eq!(info.samples_per_channel, 20_000);
    assert!(decode_statuses.len() > 2);
    let last = decode_statuses.last().unwrap();
    assert!(last.is_complete());
    assert_eq!(last.samples_decoded, 20_000);
    assert_eq!(last.bytes_read(), taa.len() as u64);
    for pair in decode_statuses.windows(2) {
        assert!(pair[1].samples_decoded >= pair[0].samples_decoded);
        assert!(pair[1].bytes_read() >= pair[0].bytes_read());
    }
}

#[test]
fn config_defaults_and_bare_bitrate() {
    let config = EncodeConfig::default();
    assert_eq!(config.bitrate, 128_000);
    assert!(config.block_switching);
    assert!(config.stereo_ms);
    assert!(config.intensity_stereo);
    assert!(!config.pns);
    assert!(config.per_band);
    assert!(config.tns);
    assert!(!config.pvq);
    assert!(!config.reservoir);
    assert!(!config.lightweight);
    assert_eq!(config.spectral_tilt, 8);
    assert_eq!(config.shape_smoothing, ShapeSmoothing::Median7);
    assert_eq!(EncodeConfig::from(256_000), EncodeConfig::new(256_000));
    assert_eq!(
        EncodeConfig::new(64_000).shape_smoothing,
        ShapeSmoothing::Median7Round2
    );
}

#[test]
fn config_can_disable_block_switching_and_ms() {
    let sample_rate = 44_100u32;
    let samples = burst_signal(sample_rate as usize / 2, sample_rate);
    let config = EncodeConfig::new(128_000)
        .with_block_switching(false)
        .with_stereo_ms(false);

    let mut taa = Vec::new();
    encode_pcm(&samples, PcmFormat::new(sample_rate, 2), config, &mut taa).unwrap();
    assert!(block_types(&taa, sample_rate).iter().all(|&t| t == 0));

    let mut raw = Vec::new();
    let info = decode_pcm(&taa[..], &mut raw).unwrap();
    assert_eq!(info.samples_per_channel, samples.len() as u64 / 2);
}

#[test]
fn pcm_validation_rejects_invalid_parameters() {
    let samples = vec![0i16; 2048];
    let mut out = Vec::new();

    assert!(matches!(
        encode_pcm(&samples[..3], PcmFormat::new(44_100, 2), 128_000, &mut out),
        Err(Error::InvalidConfig(_))
    ));
    assert!(matches!(
        encode_pcm(&samples, PcmFormat::new(44_100, 3), 128_000, &mut out),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        encode_pcm(&samples, PcmFormat::new(32_000, 2), 128_000, &mut out),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        encode_pcm(&samples, PcmFormat::new(44_100, 2), 100_000, &mut out),
        Err(Error::Unsupported(_))
    ));
}
