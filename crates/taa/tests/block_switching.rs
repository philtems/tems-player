//! Block switching: a loud burst must produce short blocks and still round-trip.

use std::f64::consts::PI;

use taa::container::{decode_wav, encode_wav, nominal_frame_bytes};
use taa::wav::{read_wav, write_wav, WavInfo};

fn burst_signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x1234_5678u64;
    let mut out = vec![0i16; len];
    for (i, slot) in out.iter_mut().enumerate() {
        let burst = (4096..6144).contains(&i);
        let value = if burst {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 12000.0;
            let tone = (2.0 * PI * 1000.0 * i as f64 / sample_rate as f64).sin() * 6000.0;
            tone + noise
        } else {
            0.0
        };
        *slot = value.clamp(-32768.0, 32767.0) as i16;
    }
    out
}

fn burst_signal_stereo(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x9E37_79B9u64;
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        let burst = (4096..6144).contains(&i);
        let (left, right) = if burst {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 10000.0;
            let tone_l = (2.0 * PI * 700.0 * i as f64 / sample_rate as f64).sin() * 6000.0;
            let tone_r = (2.0 * PI * 1100.0 * i as f64 / sample_rate as f64).sin() * 6000.0;
            (tone_l + noise, tone_r - noise)
        } else {
            (0.0, 0.0)
        };
        out.push(left.clamp(-32768.0, 32767.0) as i16);
        out.push(right.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

fn parse_block_types(taa: &[u8], sample_rate: u32) -> Vec<u8> {
    let nominal = nominal_frame_bytes(128_000, sample_rate);
    let mut pos = 21;
    let mut block_types = Vec::new();
    while pos + 4 <= taa.len() {
        let value = u32::from_be_bytes(taa[pos..pos + 4].try_into().unwrap());
        assert_eq!((value >> 20) & 0xFFF, 0xFFF, "frame sync");
        let block_type = ((value >> 5) & 0x3) as u8;
        let padding = (value >> 4) & 1 != 0;
        block_types.push(block_type);
        pos += nominal + usize::from(padding);
    }
    block_types
}

fn check_sequence(block_types: &[u8]) {
    for i in 0..block_types.len() {
        match block_types[i] {
            1 => assert_eq!(
                block_types.get(i + 1),
                Some(&2),
                "start without short at {i}"
            ),
            2 => {
                assert!(
                    i > 0 && matches!(block_types[i - 1], 1 | 2),
                    "short without start at {i}"
                );
                assert!(
                    matches!(block_types.get(i + 1), Some(2) | Some(3)),
                    "short without stop at {i}"
                );
            }
            3 => assert!(
                i > 0 && block_types[i - 1] == 2,
                "stop without short at {i}"
            ),
            _ => {}
        }
    }
}

#[test]
fn transients_use_short_blocks() {
    let sample_rate = 44_100;
    let len = 8192;
    let samples = burst_signal(len, sample_rate);
    let info = WavInfo {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        total_samples: len as u64,
    };
    let mut wav = Vec::new();
    write_wav(&mut wav, &info, &samples).expect("write wav");

    let mut taa = Vec::new();
    encode_wav(&wav[..], &mut taa, 128_000).expect("encode");

    let block_types = parse_block_types(&taa, sample_rate);
    println!("block types: {block_types:?}");
    assert!(block_types.contains(&2), "no short block");
    check_sequence(&block_types);

    let mut out_wav = Vec::new();
    decode_wav(&taa[..], &mut out_wav).expect("decode");
    let (out_info, decoded) = read_wav(&out_wav[..]).expect("read wav");
    assert_eq!(out_info.channels, 1);
    assert_eq!(decoded.len(), samples.len());

    let (mut sig_power, mut err_power) = (0.0f64, 0.0f64);
    for (&a, &b) in samples.iter().zip(decoded.iter()) {
        let a = f64::from(a);
        let b = f64::from(b);
        sig_power += a * a;
        err_power += (a - b) * (a - b);
    }
    let snr = 10.0 * (sig_power / err_power).log10();
    println!("burst SNR: {snr:.1} dB");
    assert!(snr > 5.0, "SNR too low: {snr:.1} dB");
}

#[test]
fn stereo_transients_use_short_blocks() {
    let sample_rate = 44_100;
    let len = 8192;
    let samples = burst_signal_stereo(len, sample_rate);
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

    let block_types = parse_block_types(&taa, sample_rate);
    println!("stereo block types: {block_types:?}");
    assert!(block_types.contains(&2), "no short block");
    check_sequence(&block_types);

    let mut out_wav = Vec::new();
    decode_wav(&taa[..], &mut out_wav).expect("decode");
    let (out_info, decoded) = read_wav(&out_wav[..]).expect("read wav");
    assert_eq!(out_info.channels, 2);
    assert_eq!(decoded.len(), samples.len());

    let (mut sig_power, mut err_power) = (0.0f64, 0.0f64);
    for (&a, &b) in samples.iter().zip(decoded.iter()) {
        let a = f64::from(a);
        let b = f64::from(b);
        sig_power += a * a;
        err_power += (a - b) * (a - b);
    }
    let snr = 10.0 * (sig_power / err_power).log10();
    println!("stereo burst SNR: {snr:.1} dB");
    assert!(snr > 5.0, "SNR too low: {snr:.1} dB");
}
