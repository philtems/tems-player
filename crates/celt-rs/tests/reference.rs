//! Bit-exactness tests against vectors produced by the reference C
//! implementation of CELT 0.11.4.
//!
//! The fixtures in `tests/data/` were generated with the original `libcelt`
//! sources using a 48 kHz mono stream, 480-sample frames and 80-byte packets.

use celt::{Decoder, DecoderConfig, Encoder, EncoderConfig, Prediction};

fn read_i16le(path: &str) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap();
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

fn reference_config() -> EncoderConfig {
    EncoderConfig {
        sample_rate: 48_000,
        channels: 1,
        frame_size: 480,
        bitrate: 255_000,
        vbr: false,
        constrained_vbr: true,
        complexity: 5,
        prediction: Prediction::LongTerm,
        loss_rate: 0,
        max_packet_bytes: Some(80),
    }
}

#[test]
fn encoder_matches_reference_bitstream() {
    let pcm = read_i16le("tests/data/reference_in.pcm");
    let expected = std::fs::read("tests/data/reference.celt").unwrap();
    let config = reference_config();
    let mut encoder = Encoder::new(config).unwrap();

    let mut produced = Vec::new();
    for frame in pcm.chunks(480) {
        produced.extend_from_slice(encoder.encode_frame(frame).unwrap());
    }

    assert_eq!(produced.len(), expected.len());
    assert_eq!(produced, expected, "encoded bitstream differs from libcelt");
    assert_eq!(encoder.status().frames_encoded, 2);
    assert_eq!(encoder.status().bytes_encoded, 160);
}

#[test]
fn decoder_matches_reference_pcm() {
    let packets = std::fs::read("tests/data/reference.celt").unwrap();
    let expected = read_i16le("tests/data/reference_decoded.pcm");
    let mut decoder = Decoder::new(DecoderConfig::default()).unwrap();
    let mut pcm = Vec::new();

    for packet in packets.chunks(80) {
        let mut frame = vec![0i16; 480];
        let samples = decoder.decode(packet, &mut frame).unwrap();
        assert_eq!(samples, 480);
        pcm.extend_from_slice(&frame);
    }

    assert_eq!(pcm.len(), expected.len());
    assert_eq!(pcm, expected, "decoded PCM differs from libcelt");
    assert_eq!(decoder.lookahead(), 120);
}

#[test]
fn custom_mode_matches_reference() {
    let pcm = read_i16le("tests/data/reference_custom_in.pcm");
    let expected_stream = std::fs::read("tests/data/reference_custom.celt").unwrap();
    let expected_pcm = read_i16le("tests/data/reference_custom_decoded.pcm");
    let config = EncoderConfig {
        sample_rate: 44_100,
        channels: 1,
        frame_size: 256,
        bitrate: 255_000,
        vbr: false,
        constrained_vbr: true,
        complexity: 5,
        prediction: Prediction::LongTerm,
        loss_rate: 0,
        max_packet_bytes: Some(200),
    };

    let mut encoder = Encoder::new(config.clone()).unwrap();
    assert_eq!(encoder.mode_info().sample_rate, 44_100);
    assert_eq!(encoder.mode_info().overlap, 128);
    let mut produced = Vec::new();
    for frame in pcm.chunks(256) {
        produced.extend_from_slice(encoder.encode_frame(frame).unwrap());
    }
    assert_eq!(produced, expected_stream);

    let mut decoder = Decoder::new(DecoderConfig::new(44_100, 1, 256)).unwrap();
    let mut decoded = Vec::new();
    for packet in expected_stream.chunks(185) {
        let mut frame = vec![0i16; 256];
        decoder.decode(packet, &mut frame).unwrap();
        decoded.extend_from_slice(&frame);
    }
    assert_eq!(decoded, expected_pcm);

    // The Ogg writer must also handle custom modes.
    let mut ogg = Vec::new();
    celt::encode_ogg(config, &pcm, &mut ogg).unwrap();
    let decoded = celt::decode_ogg(std::io::Cursor::new(ogg)).unwrap();
    assert_eq!(decoded.sample_rate(), 44_100);
    // The first `overlap` samples are codec delay and are discarded, as in
    // the reference decoder.
    assert_eq!(decoded.frames(), pcm.len() - decoded.header.overlap);
}

#[test]
fn vbr_roundtrip() {
    let pcm = read_i16le("tests/data/reference_in.pcm");
    let config = EncoderConfig {
        vbr: true,
        constrained_vbr: true,
        max_packet_bytes: Some(1275),
        ..reference_config()
    };
    let mut ogg = Vec::new();
    let status = celt::encode_ogg(config, &pcm, &mut ogg).unwrap();
    assert_eq!(status.samples_encoded, pcm.len() as u64);
    assert!(status.packets_encoded > 0);
    let decoded = celt::decode_ogg(std::io::Cursor::new(ogg)).unwrap();
    assert_eq!(decoded.frames(), pcm.len() - 120);
}

#[test]
fn ogg_packets_roundtrip_and_trim_lookahead() {
    let pcm = read_i16le("tests/data/reference_in.pcm");
    let mut ogg = Vec::new();
    let status = celt::encode_ogg(reference_config(), &pcm, &mut ogg).unwrap();
    assert_eq!(status.samples_encoded, pcm.len() as u64);

    let decoded = celt::decode_ogg(std::io::Cursor::new(ogg)).unwrap();
    assert_eq!(decoded.channels(), 1);
    assert_eq!(decoded.frames(), pcm.len() - 120);
    assert_eq!(decoded.header.frame_size, 480);
    assert_eq!(decoded.header.overlap, 120);
    assert_eq!(decoded.final_granule, Some(pcm.len() as u64));
}
