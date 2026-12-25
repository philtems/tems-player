use std::io::Cursor;

use oac::ogg::{OacHead, OacTags, OggReader, OggWriter};
use oac::{Application, Decoder, DecoderConfig, Encoder, EncoderConfig, Format};

#[test]
fn ogg_roundtrip_preserves_audio_and_duration() {
    let rate = 48_000u32;
    let channels = 2u16;
    let frame = 960usize;
    let packets = 5usize;
    let total = frame * packets;
    let mut encoder = Encoder::new(EncoderConfig {
        application: Application::Audio,
        bitrate_bps: 96_000,
        ..EncoderConfig::new(rate, channels, Application::Audio)
    })
    .unwrap();
    let mut decoder =
        Decoder::new(DecoderConfig::new(rate, channels).with_format(Format::Standard)).unwrap();

    let head = OacHead::new(channels, rate, Format::Standard, 120);
    let mut tags = OacTags::new("oac-rs test");
    tags.push("OAC_FORMAT=standard");
    let mut writer = OggWriter::new(Vec::new(), head.clone(), tags.clone()).unwrap();
    writer.set_total_samples(total as u64).unwrap();
    assert_eq!(writer.status().duration_samples, Some(total as u64));

    let pcm: Vec<f32> = (0..total * usize::from(channels))
        .map(|i| 0.2 * (i as f32 * 0.03).sin())
        .collect();
    let mut packet = [0u8; 1500];
    let mut last_status = writer.status();
    for _ in 0..packets {
        let len = encoder
            .encode(&pcm[..frame * usize::from(channels)], frame, &mut packet)
            .unwrap();
        writer
            .write_packet_with_progress(&packet[..len], &mut |status| last_status = status)
            .unwrap();
    }
    assert_eq!(last_status.packets_written, packets as u64);
    assert_eq!(last_status.samples_written, total as u64);
    assert_eq!(last_status.fraction(), Some(1.0));
    writer.finish().unwrap();
    assert!(writer.status().finished);

    let bytes = writer.into_inner();
    assert_eq!(&bytes[..4], b"OggS");

    let mut reader = OggReader::new(Cursor::new(bytes)).unwrap();
    assert_eq!(reader.head(), &head);
    assert_eq!(reader.tags(), &tags);
    assert_eq!(reader.head().pre_skip, 120);
    assert_eq!(reader.duration_samples(), total as u64);
    assert!((reader.duration_seconds() - 0.1).abs() < 1e-9);
    assert_eq!(reader.status().fraction(), 0.0);

    let mut decoded = Vec::new();
    let mut out = vec![0.0f32; frame * usize::from(channels)];
    let mut packets_read = 0usize;
    while let Some(samples) = reader.read_audio_packet(&mut decoder, &mut out).unwrap() {
        assert_eq!(samples, frame);
        decoded.extend_from_slice(&out[..samples * usize::from(channels)]);
        packets_read += 1;
    }
    assert_eq!(packets_read, packets);
    assert!(reader.status().finished);
    assert_eq!(reader.status().fraction(), 1.0);
    assert_eq!(decoded.len(), pcm.len());
}

#[test]
fn ogg_header_never_masquerades_as_opus() {
    let head = OacHead::new(4, 48_000, Format::Ambisonics, 120);
    let bytes = head.to_bytes().unwrap();
    assert_eq!(&bytes[..8], b"OacHead\0");
    assert_ne!(&bytes[..8], b"OpusHead");
    let parsed = OacHead::parse(&bytes).unwrap();
    assert_eq!(parsed.format, Format::Ambisonics);
    assert_eq!(parsed.ambisonics_order, 1);
}
