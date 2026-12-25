//! Regression tests for buffer aliasing, multi-frame state, stereo splits,
//! floating-point paths and packet-loss concealment.

use celt::{Decoder, DecoderConfig, Encoder, EncoderConfig};

fn noise_pcm(frames: usize, frame_size: usize, channels: usize, seed: u32) -> Vec<i16> {
    let mut state = seed;
    let mut out = Vec::with_capacity(frames * frame_size * channels);
    for i in 0..frames * frame_size * channels {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let v = ((state >> 16) as i32 - 32768) / 4;
        let _ = i;
        out.push(v as i16);
    }
    out
}

fn encode_decode_roundtrip(config: EncoderConfig, frames: usize, identical_channels: bool) {
    let channels = config.channels as usize;
    let frame_size = config.frame_size;
    let expected = frame_size * channels;
    let decoder_config =
        DecoderConfig::new(config.sample_rate, config.channels, frame_size);

    let mut encoder = Encoder::new(config).unwrap();
    let mut decoder = Decoder::new(decoder_config).unwrap();
    let mut pcm = noise_pcm(frames, frame_size, channels, 0x1234_5678);
    if identical_channels && channels == 2 {
        for frame in pcm.chunks_exact_mut(expected) {
            let left: Vec<i16> = frame.iter().step_by(2).copied().collect();
            for (idx, value) in frame.chunks_exact_mut(2).enumerate() {
                value[1] = left[idx];
            }
        }
    }

    let mut packets = Vec::new();
    for frame in pcm.chunks_exact(expected) {
        let packet = encoder.encode_frame(frame).unwrap().to_vec();
        assert!(!packet.is_empty());
        packets.push(packet);
    }
    assert_eq!(encoder.status().frames_encoded, frames as u64);

    for packet in &packets {
        let mut out = vec![0i16; expected];
        let n = decoder.decode(packet, &mut out).unwrap();
        assert_eq!(n, frame_size);
        assert!(out.iter().all(|v| *v != i16::MIN));
    }
    assert_eq!(decoder.status().frames_decoded, frames as u64);

    // Determinism across independent encoders.
    let mut encoder2 = Encoder::new(encoder.config().clone()).unwrap();
    let mut packets2 = Vec::new();
    for frame in pcm.chunks_exact(expected) {
        packets2.push(encoder2.encode_frame(frame).unwrap().to_vec());
    }
    assert_eq!(packets, packets2);
}

#[test]
fn stereo_and_mono_standard_modes() {
    for frame_size in [120, 240, 480, 960] {
        for channels in [1u16, 2u16] {
            for identical in [false, true] {
                if channels == 1 && identical {
                    continue;
                }
                let config = EncoderConfig {
                    channels,
                    frame_size,
                    bitrate: if channels == 2 { 96_000 } else { 64_000 },
                    max_packet_bytes: Some(1275),
                    ..EncoderConfig::default()
                };
                encode_decode_roundtrip(config, 8, identical);
            }
        }
    }
}

#[test]
fn custom_mode_stereo_and_mono() {
    for &(rate, frame_size) in &[(44_100u32, 256usize), (32_000, 320), (96_000, 960), (16_000, 160)] {
        for channels in [1u16, 2u16] {
            let config = EncoderConfig {
                sample_rate: rate,
                channels,
                frame_size,
                bitrate: if channels == 2 { 96_000 } else { 64_000 },
                max_packet_bytes: Some(1275),
                ..EncoderConfig::default()
            };
            encode_decode_roundtrip(config, 6, channels == 2);
        }
    }
}

#[test]
fn float_paths_and_channel_coverage() {
    let config = EncoderConfig {
        channels: 2,
        frame_size: 480,
        bitrate: 96_000,
        max_packet_bytes: Some(1275),
        ..EncoderConfig::default()
    };
    let decoder_config = DecoderConfig::new(48_000, 2, 480);
    let mut encoder = Encoder::new(config).unwrap();
    let mut decoder = Decoder::new(decoder_config).unwrap();
    let pcm = noise_pcm(6, 480, 2, 0x0bad_f00d);
    for frame in pcm.chunks_exact(960) {
        let float_frame: Vec<f32> = frame.iter().map(|&v| v as f32 / 32768.0).collect();
        let packet = encoder.encode_frame_float(&float_frame).unwrap().to_vec();
        let mut out = vec![0f32; 960];
        let n = decoder.decode_float(&packet, &mut out).unwrap();
        assert_eq!(n, 480);
        assert!(out.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn multi_frame_packet_loss_concealment() {
    let config = EncoderConfig {
        frame_size: 480,
        bitrate: 64_000,
        max_packet_bytes: Some(1275),
        ..EncoderConfig::default()
    };
    let mut encoder = Encoder::new(config).unwrap();
    let mut decoder = Decoder::new(DecoderConfig::default()).unwrap();
    let pcm = noise_pcm(8, 480, 1, 0xdead_beef);
    let mut frames: Vec<&[i16]> = pcm.chunks_exact(480).collect();

    let first = encoder.encode_frame(frames.remove(0)).unwrap().to_vec();
    let mut out = vec![0i16; 480];
    assert_eq!(decoder.decode(&first, &mut out).unwrap(), 480);

    // Exercise loss_count == 0, < 5 and >= 5 branches (pitch/LPC/PLC paths).
    for _ in 0..8 {
        let mut lost = vec![0i16; 480];
        assert_eq!(decoder.decode_lost(&mut lost).unwrap(), 480);
        assert!(lost.iter().all(|v| *v != i16::MIN));
    }

    let next = encoder.encode_frame(frames[0]).unwrap().to_vec();
    let mut recovered = vec![0i16; 480];
    assert_eq!(decoder.decode(&next, &mut recovered).unwrap(), 480);
    assert_eq!(decoder.status().lost_packets, 8);
}

#[test]
fn auto_traits_without_unsafe_impls() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Encoder>();
    assert_send_sync::<Decoder>();
}
