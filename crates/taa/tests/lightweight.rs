//! Lightweight profile 3: long blocks only, full-band M/S, scalar coding,
//! optional TNS, no PNS/intensity/reservoir/post-processing.

use std::f64::consts::PI;

use taa::container::{nominal_frame_bytes, read_stream_header, write_stream_header};
use taa::{decode_pcm, encode_pcm, EncodeConfig, Error, PcmFormat};

fn signal(len: usize, sample_rate: u32, channels: u8) -> Vec<i16> {
    let mut state = 0x1234_5678u64;
    let mut out = Vec::with_capacity(len * usize::from(channels));
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 400.0;
        let left = (2.0 * PI * 440.0 * t).sin() * 8000.0 + noise;
        if channels == 1 {
            out.push(left.clamp(-32768.0, 32767.0) as i16);
        } else {
            let right = (2.0 * PI * 660.0 * t).sin() * 7000.0 - noise;
            out.push(left.clamp(-32768.0, 32767.0) as i16);
            out.push(right.clamp(-32768.0, 32767.0) as i16);
        }
    }
    out
}

fn frame_block_types(taa: &[u8], bitrate: u32, sample_rate: u32) -> Vec<u8> {
    let nominal = nominal_frame_bytes(bitrate, sample_rate);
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

#[test]
fn lightweight_profile_roundtrip_mono_and_stereo() {
    for &(sample_rate, channels, bitrate) in &[
        (44_100u32, 1u8, 128_000u32),
        (44_100, 2, 128_000),
        (48_000, 2, 192_000),
        (48_000, 1, 256_000),
        (44_100, 2, 384_000),
    ] {
        let len = sample_rate as usize / 4;
        let pcm = signal(len, sample_rate, channels);
        let config = EncodeConfig::new(bitrate).with_lightweight(true);
        let mut taa = Vec::new();
        encode_pcm(
            &pcm,
            PcmFormat::new(sample_rate, channels),
            config,
            &mut taa,
        )
        .expect("encode lightweight");

        let header = read_stream_header(&mut &taa[..]).expect("header");
        assert_eq!(header.profile, 3);
        assert_eq!(header.bitrate, bitrate);
        assert_eq!(header.channels, channels);
        assert_eq!(header.sample_rate, sample_rate);
        let types = frame_block_types(&taa, bitrate, sample_rate);
        assert!(!types.is_empty());
        assert!(
            types.iter().all(|&t| t == 0),
            "lightweight must use long blocks"
        );

        let mut decoded_bytes = Vec::new();
        let info = decode_pcm(&taa[..], &mut decoded_bytes).expect("decode lightweight");
        assert_eq!(info.sample_rate, sample_rate);
        assert_eq!(info.channels, channels);
        assert_eq!(info.samples_per_channel, len as u64);
        let decoded: Vec<i16> = decoded_bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(decoded.len(), pcm.len());
        let snr = psnr(&pcm, &decoded);
        assert!(snr > 8.0, "lightweight SNR too low: {snr:.1} dB");
    }
}

#[test]
fn lightweight_profile_differs_from_scalar_profile() {
    let sample_rate = 44_100;
    let pcm = signal(8_192, sample_rate, 2);
    let mut scalar = Vec::new();
    encode_pcm(
        &pcm,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(128_000).with_lightweight(false),
        &mut scalar,
    )
    .unwrap();
    let mut light = Vec::new();
    encode_pcm(
        &pcm,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(128_000).with_lightweight(true),
        &mut light,
    )
    .unwrap();
    assert_eq!(read_stream_header(&mut &scalar[..]).unwrap().profile, 0);
    assert_eq!(read_stream_header(&mut &light[..]).unwrap().profile, 3);
    assert_ne!(scalar, light);
}

#[test]
fn lightweight_profile_rejects_low_bitrate_and_incompatible_tools() {
    let pcm = signal(2_048, 44_100, 2);
    for bitrate in [64_000, 96_000] {
        let result = encode_pcm(
            &pcm,
            PcmFormat::new(44_100, 2),
            EncodeConfig::new(bitrate).with_lightweight(true),
            &mut Vec::new(),
        );
        assert!(matches!(result, Err(Error::InvalidConfig(_))));
    }
    assert!(matches!(
        encode_pcm(
            &pcm,
            PcmFormat::new(44_100, 2),
            EncodeConfig::new(128_000)
                .with_lightweight(true)
                .with_pvq(true),
            &mut Vec::new(),
        ),
        Err(Error::InvalidConfig(_))
    ));
    assert!(matches!(
        encode_pcm(
            &pcm,
            PcmFormat::new(44_100, 2),
            EncodeConfig::new(128_000)
                .with_lightweight(true)
                .with_reservoir(true),
            &mut Vec::new(),
        ),
        Err(Error::InvalidConfig(_))
    ));
}

#[test]
fn lightweight_stream_header_rejects_low_bitrate() {
    let header = taa::container::StreamHeader {
        sample_rate: 44_100,
        channels: 2,
        bit_depth: 16,
        bitrate: 96_000,
        total_samples: 0,
        profile: 3,
    };
    let mut bytes = Vec::new();
    write_stream_header(&mut bytes, &header).unwrap();
    assert!(read_stream_header(&mut &bytes[..]).is_err());
}

#[test]
fn lightweight_decoder_rejects_short_blocks() {
    let sample_rate = 44_100;
    let pcm = signal(8_192, sample_rate, 2);
    let mut taa = Vec::new();
    encode_pcm(
        &pcm,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(128_000).with_lightweight(true),
        &mut taa,
    )
    .unwrap();
    let pos = 21;
    let mut value = u32::from_be_bytes(taa[pos..pos + 4].try_into().unwrap());
    value = (value & !(0x3 << 5)) | (2 << 5);
    taa[pos..pos + 4].copy_from_slice(&value.to_be_bytes());
    assert!(decode_pcm(&taa[..], &mut Vec::new()).is_err());
}

#[test]
fn lightweight_tns_can_be_disabled() {
    let sample_rate = 48_000;
    let pcm = signal(6_000, sample_rate, 2);
    for tns in [true, false] {
        let mut taa = Vec::new();
        encode_pcm(
            &pcm,
            PcmFormat::new(sample_rate, 2),
            EncodeConfig::new(192_000)
                .with_lightweight(true)
                .with_tns(tns),
            &mut taa,
        )
        .unwrap();
        let mut raw = Vec::new();
        let info = decode_pcm(&taa[..], &mut raw).unwrap();
        assert_eq!(info.samples_per_channel, pcm.len() as u64 / 2);
    }
}
