//! Parametric-stereo profile 4: 64 kb/s stereo only, PS on long blocks.

use std::f64::consts::PI;

use taa::container::{nominal_frame_bytes, read_stream_header};
use taa::{decode_pcm, encode_pcm, EncodeConfig, PcmFormat};

fn signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x1234_5678u64;
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise_l = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 900.0;
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise_r = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 900.0;
        let left = (2.0 * PI * 440.0 * t).sin() * 7000.0
            + (2.0 * PI * 5200.0 * t).sin() * 2500.0
            + noise_l;
        let right = (2.0 * PI * 660.0 * t).sin() * 6500.0
            + (2.0 * PI * 7100.0 * t).sin() * 2000.0
            + noise_r;
        out.push(left.clamp(-32768.0, 32767.0) as i16);
        out.push(right.clamp(-32768.0, 32767.0) as i16);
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

fn frame_modes(taa: &[u8], bitrate: u32, sample_rate: u32) -> Vec<(u8, u32)> {
    let nominal = nominal_frame_bytes(bitrate, sample_rate);
    let mut pos = 21;
    let mut out = Vec::new();
    while pos + 4 <= taa.len() {
        let value = u32::from_be_bytes(taa[pos..pos + 4].try_into().unwrap());
        let block_type = (value >> 5) & 0x3;
        let padding = (value >> 4) & 1 != 0;
        let size = nominal + usize::from(padding);
        if pos + 4 < taa.len() {
            out.push((taa[pos + 4], block_type));
        }
        pos += size;
    }
    out
}

#[test]
fn ps_profile_roundtrip_and_modes() {
    for &sample_rate in &[44_100u32, 48_000] {
        let len = sample_rate as usize / 2;
        let pcm = signal(len, sample_rate);
        let config = EncodeConfig::new(64_000).with_parametric_stereo(true);
        let mut taa = Vec::new();
        encode_pcm(&pcm, PcmFormat::new(sample_rate, 2), config, &mut taa)
            .expect("encode parametric stereo");

        let header = read_stream_header(&mut &taa[..]).expect("header");
        assert_eq!(header.profile, 4);
        assert_eq!(header.bitrate, 64_000);
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, sample_rate);

        let modes = frame_modes(&taa, 64_000, sample_rate);
        assert!(!modes.is_empty());
        assert!(
            modes.iter().any(|&(mode, _)| mode == 1),
            "no parametric-stereo long frame was produced"
        );
        assert!(
            modes
                .iter()
                .all(|&(mode, block)| mode <= 1 && (mode == 0 || block != 2)),
            "invalid frame mode"
        );

        let mut decoded_bytes = Vec::new();
        let info = decode_pcm(&taa[..], &mut decoded_bytes).expect("decode parametric stereo");
        assert_eq!(info.sample_rate, sample_rate);
        assert_eq!(info.channels, 2);
        assert_eq!(info.samples_per_channel, len as u64);
        let decoded: Vec<i16> = decoded_bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(decoded.len(), pcm.len());
        let snr = psnr(&pcm, &decoded);
        assert!(snr > 8.0, "parametric stereo SNR too low: {snr:.1} dB");

        let stereo_diff: f64 = decoded
            .chunks_exact(2)
            .map(|pair| {
                let d = f64::from(pair[0]) - f64::from(pair[1]);
                d * d
            })
            .sum();
        let total: f64 = decoded.iter().map(|&v| f64::from(v).powi(2)).sum();
        assert!(
            stereo_diff > 0.001 * total,
            "parametric stereo collapsed to mono"
        );
    }
}

#[test]
fn ps_profile_handles_short_blocks() {
    let sample_rate = 44_100u32;
    let len = sample_rate as usize / 4;
    let mut pcm = vec![0i16; len * 2];
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        let burst = (4096..5120).contains(&i) || (6144..7168).contains(&i);
        let value = if burst {
            ((2.0 * PI * 1000.0 * t).sin() * 14000.0) as i16
        } else {
            ((2.0 * PI * 440.0 * t).sin() * 1500.0) as i16
        };
        pcm[2 * i] = value;
        pcm[2 * i + 1] = value / 2;
    }
    let config = EncodeConfig::new(64_000).with_parametric_stereo(true);
    let mut taa = Vec::new();
    encode_pcm(&pcm, PcmFormat::new(sample_rate, 2), config, &mut taa).expect("encode");
    let modes = frame_modes(&taa, 64_000, sample_rate);
    assert!(
        modes.iter().any(|&(mode, block)| block == 2 && mode == 0),
        "expected a short-block fallback frame"
    );
    let mut decoded = Vec::new();
    let info = decode_pcm(&taa[..], &mut decoded).expect("decode");
    assert_eq!(info.samples_per_channel, len as u64);
    assert_eq!(decoded.len(), pcm.len() * 2);
    assert!(decoded.chunks_exact(2).any(|pair| pair != [0, 0]));
}

#[test]
fn ps_profile_differs_from_scalar_profile() {
    let sample_rate = 44_100;
    let pcm = signal(8_192, sample_rate);
    let mut scalar = Vec::new();
    encode_pcm(
        &pcm,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(64_000),
        &mut scalar,
    )
    .unwrap();
    let mut ps = Vec::new();
    encode_pcm(
        &pcm,
        PcmFormat::new(sample_rate, 2),
        EncodeConfig::new(64_000).with_parametric_stereo(true),
        &mut ps,
    )
    .unwrap();
    assert_ne!(scalar, ps);
    assert_eq!(read_stream_header(&mut &scalar[..]).unwrap().profile, 0);
    assert_eq!(read_stream_header(&mut &ps[..]).unwrap().profile, 4);
}

#[test]
fn ps_profile_rejects_invalid_configurations() {
    let pcm = signal(1024, 44_100);
    let format = PcmFormat::new(44_100, 2);

    let mut out = Vec::new();
    let wrong_rate = EncodeConfig::new(96_000).with_parametric_stereo(true);
    assert!(encode_pcm(&pcm, format, wrong_rate, &mut out).is_err());

    let mono = vec![0i16; 1024];
    let mut out = Vec::new();
    let ps = EncodeConfig::new(64_000).with_parametric_stereo(true);
    assert!(encode_pcm(&mono, PcmFormat::new(44_100, 1), ps, &mut out).is_err());

    let mut out = Vec::new();
    let conflict = EncodeConfig::new(64_000)
        .with_parametric_stereo(true)
        .with_lightweight(true);
    assert!(encode_pcm(&pcm, format, conflict, &mut out).is_err());
}
