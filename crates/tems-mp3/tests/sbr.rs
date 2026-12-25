use std::f32::consts::PI;

use tems_mp3::bitstream::BitWriter;
use tems_mp3::mp3pro::SbrHeader;
use tems_mp3::sbr::SbrDecoder;
use tems_mp3::sbr::bands::SbrBandTables;
use tems_mp3::sbr::huffman::encode_symbol_bits;
use tems_mp3::sbr::tables::{HUFF_46CE64, HUFF_46CE64 as NOISE_ABS_TABLE};

fn core_sine() -> Vec<i16> {
    (0..576)
        .map(|i| {
            ((2.0 * PI * 1000.0 * i as f32 / 22_050.0).sin() * 12_000.0) as i16
        })
        .collect()
}

fn write_fixfix_low_res(w: &mut BitWriter) {
    w.write_bits(0, 2); // FIXFIX
    w.write_bits(0, 2); // num_env = 1
    w.write_bits(0, 1); // freq_res = 0 (reduced)
}

fn build_payload(include_header: bool, with_harmonic: bool) -> (Vec<bool>, SbrHeader, SbrBandTables) {
    let header = SbrHeader::default_mp3pro(22_050);
    let bands = SbrBandTables::from_header(&header, 44_100).unwrap();
    let mut w = BitWriter::new();
    if include_header {
        header.write_bits(&mut w, true);
    }
    w.write_bits(1, 1); // sync
    w.write_bits(0, 1); // mode bit
    write_fixfix_low_res(&mut w);
    w.write_bits(0, 1); // df_env
    w.write_bits(0, 1); // df_noise
    w.write_bits(2, 2); // invf mode 2
    w.write_bits(2, 2); // reserved D+180
    // Envelope: absolute value 16 (raw 32 in mode 2), zero deltas.
    w.write_bits(16, 5);
    let zero_env = encode_symbol_bits(&HUFF_46CE64, 0).unwrap();
    for _ in 1..bands.n_reduced {
        for &b in &zero_env {
            w.write_bit(b);
        }
    }
    // Noise: absolute 1 (raw 2), zero deltas.
    w.write_bits(1, 5);
    let zero_noise = encode_symbol_bits(&NOISE_ABS_TABLE, 0).unwrap();
    for _ in 1..bands.n_noise_bands {
        for &b in &zero_noise {
            w.write_bit(b);
        }
    }
    if with_harmonic {
        w.write_bits(1, 1); // harmonic flag
        w.write_bits(0, 2); // count = 1
        w.write_bits(30, 6); // band index
        w.write_bits(0, 2); // n_groups = 1
        w.write_bits(3, 2); // flags: full frame [0,18)
        w.write_bits(0, 1); // fade_flag
        w.write_bits(0, 1); // bits = 4
        w.write_bits(20, 5); // amp
        for _ in 0..18 {
            w.write_bits(1, 3); // mag = 1
            w.write_bits(0, 1); // positive sign
        }
    } else {
        w.write_bits(0, 1); // no harmonics
    }
    w.write_bits(0, 1); // no extension padding
    (w.into_bits(), header, bands)
}

#[test]
fn sbr_full_synthesis_with_harmonics_and_persistent_header() {
    let core = core_sine();
    let (bits_with_header, _h, _b) = build_payload(true, true);
    let (bits_without_header, _h2, _b2) = build_payload(false, false);
    let mut sbr = SbrDecoder::new(22_050, 1).unwrap();
    let (out0, stats0) = sbr
        .decode_frame(&bits_with_header, true, true, &[core.clone()])
        .expect("first SBR frame");
    assert_eq!(out0.len(), 1);
    assert_eq!(out0[0].len(), 1152);
    assert!(out0[0].iter().any(|&s| s != 0));
    assert_eq!(stats0.harmonics, 1);
    assert_eq!(stats0.output_samples_per_channel, 1152);
    assert!(stats0.patches >= 1);
    assert_eq!(sbr.sbr_frames(), 1);

    // Subsequent frame without header reuses the parsed header.
    let (out1, stats1) = sbr
        .decode_frame(&bits_without_header, false, true, &[core])
        .expect("second SBR frame");
    assert_eq!(out1[0].len(), 1152);
    assert!(out1[0].iter().any(|&s| s != 0));
    assert_eq!(stats1.harmonics, 0);
    assert_eq!(sbr.sbr_frames(), 2);
    assert!(sbr.header().is_some());
}

#[test]
fn sbr_rejects_truncated_payload() {
    let core = core_sine();
    let mut sbr = SbrDecoder::new(22_050, 1).unwrap();
    let (mut bits, _h, _b) = build_payload(true, true);
    bits.truncate(20);
    assert!(sbr.decode_frame(&bits, true, true, &[core]).is_err());
}

#[test]
fn encoder_detects_and_writes_harmonic_component() {
    use tems_mp3::sbr::encode::{SbrEncoder, detect_harmonics, select_encoder_header};
    use tems_mp3::sbr::qmf::QmfAnalysis64;

    let sr = 44_100u32;
    let frame: Vec<f32> = (0..1152)
        .map(|i| {
            let t = i as f32 / sr as f32;
            ((2.0 * PI * 1000.0 * t).sin() + (2.0 * PI * 15_000.0 * t).sin()) * 6000.0
        })
        .collect();
    let mut analysis = QmfAnalysis64::new();
    // Prime the analysis history with one frame and analyze a second.
    let _ = analysis.analyze_frame(&frame);
    let rows = analysis.analyze_frame(&frame);
    let header = select_encoder_header(22_050, 1, 32);
    let encoder = SbrEncoder::new(header, sr, true).unwrap();
    let comps = detect_harmonics(&rows, encoder.bands(), 2);
    assert!(!comps.is_empty(), "expected a detected high-band component");
    assert!(comps.iter().any(|c| (40..=46).contains(&c.band_index)));

    let bits = encoder
        .build_content_bits(&[rows], true, false, 4096)
        .expect("payload");
    let mut sbr = SbrDecoder::new(22_050, 1).unwrap();
    let core = vec![core_sine()];
    let (_pcm, stats) = sbr
        .decode_frame(&bits, true, true, &core)
        .expect("decode encoded SBR payload");
    assert!(stats.harmonics >= 1);
}
