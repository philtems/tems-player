//! QMF SBR profile 5: half-rate core + SBR, 64/96/128 kb/s.

use std::f64::consts::PI;

use taa::container::{read_stream_header, sbr_nominal_frame_bytes};
use taa::{decode_pcm, encode_pcm, EncodeConfig, PcmFormat};

fn signal(len: usize, sample_rate: u32, channels: u8) -> Vec<i16> {
    let mut state = 0x9E37_79B9u64;
    let mut out = Vec::with_capacity(len * usize::from(channels));
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 500.0;
        let left = (2.0 * PI * 440.0 * t).sin() * 7000.0
            + (2.0 * PI * 3500.0 * t).sin() * 2500.0
            + (2.0 * PI * 12_000.0 * t).sin() * 1500.0
            + noise;
        if channels == 1 {
            out.push(left.clamp(-32768.0, 32767.0) as i16);
        } else {
            let right = (2.0 * PI * 660.0 * t).sin() * 6500.0
                + (2.0 * PI * 5200.0 * t).sin() * 2200.0
                + (2.0 * PI * 14_000.0 * t).sin() * 1200.0
                - noise;
            out.push(left.clamp(-32768.0, 32767.0) as i16);
            out.push(right.clamp(-32768.0, 32767.0) as i16);
        }
    }
    out
}

fn psnr(reference: &[i16], decoded: &[i16]) -> f64 {
    let (mut signal_power, mut error_power) = (0.0f64, 0.0f64);
    for (&a, &b) in reference.iter().zip(decoded.iter()) {
        let a = f64::from(a);
        let b = f64::from(b);
        signal_power += a * a;
        error_power += (a - b) * (a - b);
    }
    10.0 * (signal_power / error_power.max(1e-30)).log10()
}

fn frame_block_types(taa: &[u8], bitrate: u32, sample_rate: u32) -> Vec<u8> {
    let nominal = sbr_nominal_frame_bytes(bitrate, sample_rate);
    let mut pos = 21;
    let mut out = Vec::new();
    while pos + 4 <= taa.len() {
        let value = u32::from_be_bytes(taa[pos..pos + 4].try_into().unwrap());
        out.push(((value >> 5) & 0x3) as u8);
        let padding = (value >> 4) & 1 != 0;
        pos += nominal + usize::from(padding);
    }
    out
}

#[test]
fn sbr_profile_roundtrip_rates_channels_and_bitrates() {
    for &(sample_rate, channels, bitrate) in &[
        (44_100u32, 2u8, 64_000u32),
        (44_100, 1, 96_000),
        (48_000, 2, 128_000),
        (48_000, 1, 64_000),
    ] {
        let len = sample_rate as usize / 4;
        let pcm = signal(len, sample_rate, channels);
        let config = EncodeConfig::new(bitrate).with_sbr(true);
        let mut taa = Vec::new();
        encode_pcm(
            &pcm,
            PcmFormat::new(sample_rate, channels),
            config,
            &mut taa,
        )
        .expect("encode SBR");

        let header = read_stream_header(&mut &taa[..]).expect("header");
        assert_eq!(header.profile, 5);
        assert_eq!(header.bitrate, bitrate);
        assert_eq!(header.channels, channels);
        assert_eq!(header.sample_rate, sample_rate);
        let types = frame_block_types(&taa, bitrate, sample_rate);
        assert!(!types.is_empty());

        let mut decoded_bytes = Vec::new();
        let info = decode_pcm(&taa[..], &mut decoded_bytes).expect("decode SBR");
        assert_eq!(info.sample_rate, sample_rate);
        assert_eq!(info.channels, channels);
        assert_eq!(info.samples_per_channel, len as u64);
        let decoded: Vec<i16> = decoded_bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(decoded.len(), pcm.len());
        let snr = psnr(&pcm, &decoded);
        assert!(snr > 6.0, "SBR SNR too low: {snr:.1} dB");
        assert!(decoded.iter().any(|&v| v != 0));
    }
}

#[test]
fn sbr_profile_handles_short_blocks() {
    let sample_rate = 44_100u32;
    let len = sample_rate as usize / 4;
    let mut pcm = vec![0i16; len * 2];
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        let burst = (4096..5120).contains(&i) || (6144..7168).contains(&i);
        let value = if burst {
            ((2.0 * PI * 1000.0 * t).sin() * 15000.0) as i16
        } else {
            ((2.0 * PI * 440.0 * t).sin() * 1200.0) as i16
        };
        pcm[2 * i] = value;
        pcm[2 * i + 1] = value / 2;
    }
    let config = EncodeConfig::new(64_000).with_sbr(true);
    let mut taa = Vec::new();
    encode_pcm(&pcm, PcmFormat::new(sample_rate, 2), config, &mut taa).expect("encode");
    let types = frame_block_types(&taa, 64_000, sample_rate);
    assert!(
        types.iter().any(|&t| t == 2),
        "expected short blocks in SBR stream"
    );
    let mut decoded = Vec::new();
    let info = decode_pcm(&taa[..], &mut decoded).expect("decode");
    assert_eq!(info.samples_per_channel, len as u64);
    assert_eq!(decoded.len(), pcm.len() * 2);
}

#[test]
fn sbr_profile_rejects_invalid_configurations() {
    let pcm = signal(2048, 44_100, 2);
    let format = PcmFormat::new(44_100, 2);
    let mut out = Vec::new();
    assert!(encode_pcm(
        &pcm,
        format,
        EncodeConfig::new(192_000).with_sbr(true),
        &mut out
    )
    .is_err());
    let mut out = Vec::new();
    assert!(encode_pcm(
        &pcm,
        format,
        EncodeConfig::new(64_000)
            .with_sbr(true)
            .with_parametric_stereo(true),
        &mut out
    )
    .is_err());
    let mut out = Vec::new();
    assert!(encode_pcm(
        &pcm,
        format,
        EncodeConfig::new(64_000)
            .with_sbr(true)
            .with_lightweight(true),
        &mut out
    )
    .is_err());
}
