//! Low-bitrate tools: PNS and intensity stereo must round-trip and change the
//! bitstream.

use std::f64::consts::PI;

use taa::{decode_pcm, encode_pcm, EncodeConfig, PcmFormat};

fn signal(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut state = 0x5EED_1234u64;
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 4000.0;
        let left = (2.0 * PI * 440.0 * i as f64 / sample_rate as f64).sin() * 6000.0 + noise;
        let right = 0.8 * left + noise * 0.1;
        out.push(left.clamp(-32768.0, 32767.0) as i16);
        out.push(right.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

fn encode(samples: &[i16], bitrate: u32, tools: bool) -> Vec<u8> {
    let config = EncodeConfig::new(bitrate)
        .with_pns(tools)
        .with_intensity_stereo(tools);
    let mut taa = Vec::new();
    encode_pcm(samples, PcmFormat::new(44_100, 2), config, &mut taa).expect("encode");
    taa
}

#[test]
fn low_bitrate_tools_round_trip() {
    let samples = signal(44_100, 44_100);
    for bitrate in [64_000, 96_000] {
        let with_tools = encode(&samples, bitrate, true);
        let without_tools = encode(&samples, bitrate, false);
        assert_ne!(
            with_tools, without_tools,
            "PNS/intensity did not change the {bitrate} b/s stream"
        );

        let mut pcm = Vec::new();
        let info = decode_pcm(&with_tools[..], &mut pcm).expect("decode");
        assert_eq!(info.channels, 2);
        assert_eq!(info.samples_per_channel, samples.len() as u64 / 2);
        assert_eq!(pcm.len(), samples.len() * 2);

        let nonzero = pcm.chunks_exact(2).any(|pair| pair != [0, 0]);
        assert!(nonzero, "decoded output is silent at {bitrate} b/s");
    }
}
