//! End-to-end `.taa` container round trip: WAV -> TAA -> WAV.

use std::f64::consts::PI;

use taa::container::{decode_wav, encode_wav};
use taa::wav::{read_wav, write_wav, WavInfo};

fn test_signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x1234_5678u64;
    (0..len)
        .map(|i| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 2000.0;
            let tone = (2.0 * PI * 440.0 * i as f64 / sample_rate as f64).sin() * 8000.0;
            (tone + noise).clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}

fn round_trip(sample_rate: u32, bitrate: u32, len: usize) -> (f64, f64) {
    let samples = test_signal(len, sample_rate);
    let info = WavInfo {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        total_samples: len as u64,
    };
    let mut wav = Vec::new();
    write_wav(&mut wav, &info, &samples).expect("write wav");

    let mut taa = Vec::new();
    encode_wav(&wav[..], &mut taa, bitrate).expect("encode");

    let mut out_wav = Vec::new();
    decode_wav(&taa[..], &mut out_wav).expect("decode");
    let (out_info, decoded) = read_wav(&out_wav[..]).expect("read wav");

    assert_eq!(out_info.sample_rate, sample_rate);
    assert_eq!(out_info.channels, 1);
    assert_eq!(decoded.len(), samples.len(), "sample count");

    let (mut sig_power, mut err_power) = (0.0f64, 0.0f64);
    for (&a, &b) in samples.iter().zip(decoded.iter()) {
        let a = f64::from(a);
        let b = f64::from(b);
        sig_power += a * a;
        err_power += (a - b) * (a - b);
    }
    let snr = 10.0 * (sig_power / err_power).log10();
    let seconds = len as f64 / sample_rate as f64;
    let kbps = taa.len() as f64 * 8.0 / seconds / 1000.0;
    (snr, kbps)
}

#[test]
fn container_round_trip_44k_128() {
    let (snr, kbps) = round_trip(44_100, 128_000, 44_100);
    println!("44.1 kHz / 128k: SNR={snr:.1} dB, {kbps:.1} kbps");
    assert!(snr > 10.0, "SNR too low: {snr:.1} dB");
    // Priming and the stream header add a little overhead on a 1 s file.
    assert!(
        (125.0..145.0).contains(&kbps),
        "unexpected bitrate: {kbps:.1}"
    );
}

#[test]
fn container_round_trip_48k_192() {
    let (snr, kbps) = round_trip(48_000, 192_000, 24_000);
    println!("48 kHz / 192k: SNR={snr:.1} dB, {kbps:.1} kbps");
    assert!(snr > 10.0, "SNR too low: {snr:.1} dB");
}

fn stereo_signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x9E37_79B9u64;
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 1000.0;
        let left = (2.0 * PI * 440.0 * i as f64 / sample_rate as f64).sin() * 8000.0 + noise;
        let right = (2.0 * PI * 880.0 * i as f64 / sample_rate as f64).sin() * 8000.0 - noise;
        out.push(left.clamp(-32768.0, 32767.0) as i16);
        out.push(right.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

#[test]
fn container_round_trip_stereo() {
    let sample_rate = 44_100;
    let len = 44_100;
    let samples = stereo_signal(len, sample_rate);
    let info = WavInfo {
        channels: 2,
        sample_rate,
        bits_per_sample: 16,
        total_samples: samples.len() as u64,
    };
    let mut wav = Vec::new();
    write_wav(&mut wav, &info, &samples).expect("write wav");

    let mut taa = Vec::new();
    encode_wav(&wav[..], &mut taa, 128_000).expect("encode");

    let mut out_wav = Vec::new();
    decode_wav(&taa[..], &mut out_wav).expect("decode");
    let (out_info, decoded) = read_wav(&out_wav[..]).expect("read wav");

    assert_eq!(out_info.channels, 2);
    assert_eq!(decoded.len(), samples.len(), "sample count");

    for ch in 0..2 {
        let (mut sig_power, mut err_power) = (0.0f64, 0.0f64);
        for i in 0..len {
            let a = f64::from(samples[i * 2 + ch]);
            let b = f64::from(decoded[i * 2 + ch]);
            sig_power += a * a;
            err_power += (a - b) * (a - b);
        }
        let snr = 10.0 * (sig_power / err_power).log10();
        println!("stereo channel {ch}: SNR={snr:.1} dB");
        assert!(snr > 10.0, "channel {ch} SNR too low: {snr:.1} dB");
    }
    let kbps = taa.len() as f64 * 8.0 / (len as f64 / sample_rate as f64) / 1000.0;
    println!("stereo 44.1 kHz / 128k: {kbps:.1} kbps");
    assert!(
        (125.0..145.0).contains(&kbps),
        "unexpected bitrate: {kbps:.1}"
    );
}
