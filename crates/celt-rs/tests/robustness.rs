//! Robustness tests for malformed bitstreams and extreme configurations.
//!
//! Safe Rust cannot exhibit undefined behaviour, but decoder input is
//! untrusted; these tests check that corrupted or random packets return an
//! error instead of panicking, and that extreme encoder configurations behave
//! without arithmetic overflow.

use celt::{Decoder, DecoderConfig, Encoder, EncoderConfig, Prediction};

struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        self.0
    }
}

#[test]
fn random_packets_never_panic() {
    let configs = [
        DecoderConfig::new(48_000, 1, 480),
        DecoderConfig::new(48_000, 2, 480),
        DecoderConfig::new(48_000, 1, 120),
        DecoderConfig::new(48_000, 2, 960),
        DecoderConfig::new(44_100, 1, 256),
        DecoderConfig::new(44_100, 2, 256),
        DecoderConfig::new(16_000, 2, 160),
    ];
    let mut rng = Lcg(0x5eed_cafe);
    for cfg in configs {
        let channels = cfg.channels as usize;
        let frame_size = cfg.frame_size;
        let mut decoder = Decoder::new(cfg).unwrap();
        for case in 0..400 {
            let len = (rng.next() as usize) % 260;
            let mut packet = vec![0u8; len];
            for b in &mut packet {
                *b = rng.next() as u8;
            }
            let mut out_i16 = vec![0i16; frame_size * channels];
            let _ = decoder.decode(&packet, &mut out_i16);
            let mut out_f32 = vec![0f32; frame_size * channels];
            let _ = decoder.decode_float(&packet, &mut out_f32);
            // Also exercise concealment after arbitrary packets.
            if case % 37 == 0 {
                let mut lost = vec![0i16; frame_size * channels];
                let _ = decoder.decode_lost(&mut lost);
            }
            assert!(out_f32.iter().all(|v| v.is_finite() || *v == 0.0));
        }
    }
}

#[test]
fn corrupted_valid_packets_never_panic() {
    let mut rng = Lcg(0x1234_abcd);
    for channels in [1u16, 2u16] {
        for frame_size in [120usize, 480, 960] {
            let enc_cfg = EncoderConfig {
                channels,
                frame_size,
                bitrate: if channels == 2 { 64_000 } else { 32_000 },
                vbr: channels == 2,
                max_packet_bytes: Some(1275),
                ..EncoderConfig::default()
            };
            let dec_cfg = DecoderConfig::new(48_000, channels, frame_size);
            let mut encoder = Encoder::new(enc_cfg).unwrap();
            let mut decoder = Decoder::new(dec_cfg).unwrap();
            let mut pcm = vec![0i16; frame_size * channels as usize];
            for i in 0..pcm.len() {
                pcm[i] = ((i as i32 * 97) % 20000 - 10000) as i16;
            }
            let mut packet = encoder.encode_frame(&pcm).unwrap().to_vec();
            let mut out = vec![0i16; pcm.len()];
            let _ = decoder.decode(&packet, &mut out);

            for _ in 0..120 {
                let mut mutated = packet.clone();
                if mutated.is_empty() {
                    break;
                }
                match rng.next() % 3 {
                    0 => {
                        let idx = (rng.next() as usize) % mutated.len();
                        mutated[idx] ^= 1u8 << (rng.next() % 8);
                    }
                    1 => {
                        let new_len = (rng.next() as usize) % (mutated.len() + 1);
                        mutated.truncate(new_len);
                    }
                    _ => {
                        let idx = (rng.next() as usize) % mutated.len();
                        mutated[idx] = rng.next() as u8;
                    }
                }
                let _ = decoder.decode(&mutated, &mut out);
                let _ = decoder.decode_float(
                    &mutated,
                    &mut vec![0f32; pcm.len()],
                );
            }
            // A valid packet still decodes cleanly after corrupted input.
            packet = encoder.encode_frame(&pcm).unwrap().to_vec();
            assert!(decoder.decode(&packet, &mut out).is_ok());
        }
    }
}

#[test]
fn extreme_encoder_configurations_do_not_panic() {
    let bitrates = [501u32, 1_000, 64_000, 520_000];
    let predictions = [
        Prediction::Independent,
        Prediction::ShortTerm,
        Prediction::LongTerm,
    ];
    let mut rng = Lcg(0xabcd_9876);
    for &bitrate in &bitrates {
        for &max_packet_bytes in &[2usize, 3, 10, 1275] {
            for &complexity in &[0u8, 5, 10] {
                for &loss_rate in &[0u8, 50, 100] {
                    for &prediction in &predictions {
                        for channels in [1u16, 2u16] {
                            let config = EncoderConfig {
                                channels,
                                frame_size: 480,
                                bitrate,
                                vbr: rng.next() & 1 == 0,
                                constrained_vbr: rng.next() & 1 == 0,
                                complexity,
                                prediction,
                                loss_rate,
                                max_packet_bytes: Some(max_packet_bytes),
                                ..EncoderConfig::default()
                            };
                            let mut encoder = Encoder::new(config).unwrap();
                            let mut decoder = Decoder::new(DecoderConfig::new(
                                48_000,
                                channels,
                                480,
                            ))
                            .unwrap();
                            let mut pcm = vec![0i16; 480 * channels as usize];
                            for v in &mut pcm {
                                *v = (rng.next() as i32 % 65536 - 32768) as i16;
                            }
                            match encoder.encode_frame(&pcm) {
                                Ok(packet) => {
                                    let packet = packet.to_vec();
                                    let mut out = vec![0i16; pcm.len()];
                                    let _ = decoder.decode(&packet, &mut out);
                                    let mut lost = vec![0i16; pcm.len()];
                                    let _ = decoder.decode_lost(&mut lost);
                                }
                                Err(_) => {
                                    assert!(max_packet_bytes < 3);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn extreme_custom_mode_configurations_do_not_panic() {
    for &(sample_rate, frame_size) in &[
        (8_000u32, 40usize),
        (12_000, 48),
        (24_000, 120),
        (48_000, 1024),
        (96_000, 1024),
    ] {
        for channels in [1u16, 2u16] {
            let enc_cfg = EncoderConfig {
                sample_rate,
                channels,
                frame_size,
                bitrate: 128_000,
                vbr: true,
                complexity: 10,
                loss_rate: 25,
                max_packet_bytes: Some(1275),
                ..EncoderConfig::default()
            };
            let dec_cfg = DecoderConfig::new(sample_rate, channels, frame_size);
            let mut encoder = Encoder::new(enc_cfg).unwrap();
            let mut decoder = Decoder::new(dec_cfg).unwrap();
            let mut pcm = vec![0i16; frame_size * channels as usize];
            for (i, v) in pcm.iter_mut().enumerate() {
                *v = ((i as i32 * 313) % 24000 - 12000) as i16;
            }
            for _ in 0..3 {
                let packet = encoder.encode_frame(&pcm).unwrap().to_vec();
                let mut out = vec![0i16; pcm.len()];
                let _ = decoder.decode(&packet, &mut out);
                let mut out_f = vec![0f32; pcm.len()];
                let _ = decoder.decode_float(&packet, &mut out_f);
            }
        }
    }
}
