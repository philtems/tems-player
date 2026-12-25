use std::f32::consts::PI;

use tems_mp3::mp3pro::{Mp3ProExtension, SbrHeader};
use tems_mp3::{
    AudioFlavor, EncodeStatus, EncoderOptions, FileKind, OutputFormat, ProgressReporter, decode,
    detect, encode_pcm,
};

fn sine_pcm(sample_rate: u32, channels: u16, seconds: f32, freq: f32) -> Vec<i16> {
    let frames = (sample_rate as f32 * seconds) as usize;
    let mut out = Vec::with_capacity(frames * usize::from(channels));
    for i in 0..frames {
        let t = i as f32 / sample_rate as f32;
        let v = ((2.0 * PI * freq * t).sin() * 12000.0) as i16;
        for ch in 0..usize::from(channels) {
            let s = if ch == 0 { v } else { v / 2 };
            out.push(s);
        }
    }
    out
}

#[test]
fn classic_mp3_detect_encode_decode_roundtrip() {
    let sr = 44_100u32;
    for channels in [1u16, 2u16] {
        let pcm = sine_pcm(sr, channels, 0.25, 440.0);
        let opts = EncoderOptions::mp3().with_bitrate(if channels == 1 { 64 } else { 128 });
        let monitor = tems_mp3::EncodeMonitor::new();
        let mut reporter = monitor.clone();
        let encoded = encode_pcm(
            &pcm,
            sr,
            channels,
            &opts,
            Some(&mut reporter as &mut dyn ProgressReporter),
        )
        .expect("classic encode");
        assert_eq!(encoded.summary.format, AudioFlavor::Mp3);
        assert!(!encoded.bytes.is_empty());
        assert!(monitor.is_finished());
        assert!(matches!(monitor.status(), EncodeStatus::Completed(_)));

        let report = detect(&encoded.bytes);
        assert_eq!(report.kind, FileKind::ClassicMp3);
        assert!(!report.is_mp3pro);
        assert_eq!(report.flavor, AudioFlavor::Mp3);
        assert_eq!(report.core_sample_rate, Some(sr));
        assert_eq!(report.output_sample_rate, Some(sr));
        assert_eq!(report.channels, Some(channels as u8));
        assert!(report.frames_scanned >= 1);

        let decoded = decode(&encoded.bytes, &Default::default()).expect("classic decode");
        assert_eq!(decoded.format, AudioFlavor::Mp3);
        assert_eq!(decoded.sample_rate, sr);
        assert_eq!(decoded.channels, channels);
        assert!(!decoded.pcm.is_empty());
        assert!(decoded.frames >= 1);
    }
}

#[test]
fn mp3pro_mono_roundtrip_with_extension_and_progress() {
    let output_sr = 44_100u32;
    let pcm = sine_pcm(output_sr, 1, 0.30, 330.0);
    let opts = EncoderOptions {
        format: OutputFormat::Mp3Pro,
        bitrate_kbps: 32,
        stereo_mode: tems_mp3::StereoMode::Auto,
        quality: None,
        enable_info_frame: false,
        mp3pro_header_every_frame: true,
        mp3pro_crc_enabled: true,
        auto_adjust_bitrate: true,
    };
    let monitor = tems_mp3::EncodeMonitor::new();
    let mut reporter = monitor.clone();
    let enc = encode_pcm(
        &pcm,
        output_sr,
        1,
        &opts,
        Some(&mut reporter as &mut dyn ProgressReporter),
    )
    .expect("mp3pro encode");

    assert_eq!(enc.summary.format, AudioFlavor::Mp3Pro);
    assert_eq!(enc.summary.output_sample_rate, 44_100);
    assert_eq!(enc.summary.channels, 1);
    assert!(matches!(monitor.status(), EncodeStatus::Completed(_)));
    assert_eq!(monitor.progress(), None);

    let report = detect(&enc.bytes);
    assert_eq!(report.kind, FileKind::Mp3Pro);
    assert!(report.is_mp3pro);
    assert_eq!(report.flavor, AudioFlavor::Mp3Pro);
    assert_eq!(report.core_sample_rate, Some(22_050));
    assert_eq!(report.output_sample_rate, Some(44_100));
    let mp3 = report.mp3pro.as_ref().expect("mp3pro details");
    assert!(mp3.extension_frames >= 1);
    assert!(mp3.crc_valid_frames >= 1);
    assert!(mp3.header.is_some());

    let dec = decode(&enc.bytes, &Default::default()).expect("mp3pro decode");
    assert_eq!(dec.format, AudioFlavor::Mp3Pro);
    assert_eq!(dec.sample_rate, 44_100);
    assert_eq!(dec.channels, 1);
    assert!(dec.extension_frames >= 1);
    assert!(dec.sbr_header.is_some());
    assert!(!dec.pcm.is_empty());
    // Output is 2x upsampled, so at least roughly twice the core sample count.
    assert!(dec.pcm.len() >= pcm.len());
}

#[test]
fn mp3pro_stereo_roundtrip() {
    let output_sr = 44_100u32;
    let pcm = sine_pcm(output_sr, 2, 0.25, 880.0);
    let opts = EncoderOptions::mp3pro().with_bitrate(64);
    let enc = encode_pcm(&pcm, output_sr, 2, &opts, None).expect("mp3pro stereo encode");
    let report = detect(&enc.bytes);
    assert_eq!(report.kind, FileKind::Mp3Pro);
    assert_eq!(report.channels, Some(2));
    assert_eq!(report.core_sample_rate, Some(22_050));
    assert_eq!(report.output_sample_rate, Some(44_100));
    let dec = decode(&enc.bytes, &Default::default()).expect("mp3pro stereo decode");
    assert_eq!(dec.channels, 2);
    assert_eq!(dec.sample_rate, 44_100);
    assert_eq!(dec.format, AudioFlavor::Mp3Pro);
}

#[test]
fn extension_builder_parser_crc_and_escape() {
    let header = SbrHeader::default_mp3pro(22_050);
    let data = tems_mp3::mp3pro::minimal_sbr_data_bits();
    let mut content = tems_mp3::bitstream::BitWriter::new();
    header.write_bits(&mut content, false);
    content.write_bool_slice(&data);
    let bytes = Mp3ProExtension::build(true, false, content.bits(), true).unwrap();
    let ext = Mp3ProExtension::parse(&bytes, Some(false)).unwrap();
    assert_eq!(ext.ext_type_hi & 0b1100, 0b1100);
    assert!(ext.header_present);
    assert!(!ext.mono);
    assert!(ext.crc_enabled);
    assert_eq!(ext.crc_valid, Some(true));
    assert_eq!(ext.sbr_header.as_ref().unwrap(), &header);

    let mut corrupted = bytes.clone();
    corrupted[2] ^= 0x04;
    let ext_bad = Mp3ProExtension::parse(&corrupted, Some(false)).unwrap();
    assert_eq!(ext_bad.crc_valid, Some(false));

    // Force the 8-bit length escape (>= 255 payload bytes after low nibble).
    let big_content = vec![false; 2040];
    let big = Mp3ProExtension::build(true, true, &big_content, true).unwrap();
    assert!(big.len() > 257);
    let parsed = Mp3ProExtension::parse(&big, Some(true)).unwrap();
    assert!(parsed.ext_len >= 255);
    assert_eq!(parsed.consumed_bytes, big.len());
}

#[test]
fn detection_rejects_random_and_detects_progress_reporter_callback() {
    let random = vec![0u8; 4096];
    let report = detect(&random);
    assert_eq!(report.kind, FileKind::Unknown);
    assert_eq!(report.frames_scanned, 0);

    let pcm = sine_pcm(32_000, 1, 0.1, 500.0);
    let opts = EncoderOptions::mp3().with_bitrate(64);
    let mut events = Vec::new();
    let mut cb = |p: &tems_mp3::EncodeProgress| events.push((p.phase, p.samples_done, p.bytes_written));
    encode_pcm(&pcm, 32_000, 1, &opts, Some(&mut cb)).unwrap();
    assert!(events.iter().any(|(phase, _, _)| *phase == tems_mp3::EncodePhase::Finalizing));
    assert!(events.iter().any(|(phase, _, _)| *phase == tems_mp3::EncodePhase::Preparing));
    // Enable info frame and verify it is detected.
    let mut opts_info = opts.clone();
    opts_info.enable_info_frame = true;
    let enc = encode_pcm(&pcm, 32_000, 1, &opts_info, None).unwrap();
    let report = detect(&enc.bytes);
    assert!(report.has_info_tag || report.has_xing_tag);
}

#[test]
fn detect_layer2_id3_vbr_and_monitor_running_state() {
    // Construct two valid MPEG-1 Layer II 128 kbit/s 44.1 kHz stereo frames.
    let header = ((0x7FFu32) << 21)
        | (3 << 19) // MPEG-1
        | (2 << 17) // Layer II
        | (1 << 16) // no CRC
        | (8 << 12) // 128 kbit/s
        | (0 << 10) // 44100 Hz
        | (0 << 6); // stereo
    let hbytes = header.to_be_bytes();
    let mut data = vec![0xFF, 0xFB, 0x90, 0x00];
    // Replace first frame header by the constructed Layer II header.
    data[..4].copy_from_slice(&hbytes);
    data.resize(417, 0);
    data.extend_from_slice(&hbytes);
    data.extend(std::iter::repeat_n(0u8, 413));
    let r = detect(&data);
    assert_eq!(r.kind, FileKind::MpegLayer2);
    assert_eq!(r.flavor, AudioFlavor::Mp2);
    assert_eq!(r.core_sample_rate, Some(44_100));
    assert_eq!(r.channels, Some(2));

    // ID3v2 + ID3v1 wrapping.
    let pcm = sine_pcm(44_100, 1, 0.12, 440.0);
    let enc = encode_pcm(&pcm, 44_100, 1, &EncoderOptions::mp3().with_bitrate(64), None).unwrap();
    let mut with_tags = Vec::new();
    with_tags.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x10");
    with_tags.extend_from_slice(&[0u8; 16]);
    let tag_end = with_tags.len();
    with_tags.extend_from_slice(&enc.bytes);
    with_tags.extend_from_slice(b"TAG");
    with_tags.extend_from_slice(&[0u8; 125]);
    let r = detect(&with_tags);
    assert_eq!(r.kind, FileKind::ClassicMp3);
    assert!(r.has_id3v2);
    assert_eq!(r.id3v2_size, 26);
    assert_eq!(r.first_frame_offset, tag_end);
    assert!(r.has_id3v1);

    // Progress monitor exposes Running during callbacks and Completed after.
    struct CheckReporter {
        monitor: tems_mp3::EncodeMonitor,
        saw_running: bool,
    }
    impl ProgressReporter for CheckReporter {
        fn report(&mut self, progress: &tems_mp3::EncodeProgress) {
            self.monitor.report(progress);
            if matches!(self.monitor.status(), EncodeStatus::Running(_))
                && progress.phase == tems_mp3::EncodePhase::Encoding
            {
                self.saw_running = true;
            }
        }
        fn completed(&mut self, summary: &tems_mp3::EncodeSummary) {
            self.monitor.completed(summary);
        }
        fn failed(&mut self, message: &str) {
            self.monitor.failed(message);
        }
    }
    let mut rep = CheckReporter {
        monitor: tems_mp3::EncodeMonitor::new(),
        saw_running: false,
    };
    encode_pcm(
        &pcm,
        44_100,
        1,
        &EncoderOptions::mp3().with_bitrate(64),
        Some(&mut rep),
    )
    .unwrap();
    assert!(rep.saw_running);
    assert!(rep.monitor.is_finished());
    assert!(matches!(rep.monitor.status(), EncodeStatus::Completed(_)));
    let p = tems_mp3::EncodeProgress {
        phase: tems_mp3::EncodePhase::Encoding,
        samples_done: 50,
        total_samples: Some(100),
        frames_done: 0,
        total_frames: None,
        bytes_written: 0,
            overall_percent: None,
    };
    assert_eq!(p.percent(), Some(50.0));
}

#[test]
fn mp3pro_decode_uses_full_sbr_synthesis() {
    let output_sr = 44_100u32;
    for channels in [1u16, 2u16] {
        let pcm = sine_pcm(output_sr, channels, 0.25, 660.0);
        let mut opts = EncoderOptions::mp3pro().with_bitrate(if channels == 1 { 32 } else { 64 });
        opts.mp3pro_header_every_frame = channels == 1;
        let enc = encode_pcm(&pcm, output_sr, channels, &opts, None).unwrap();
        let report = detect(&enc.bytes);
        assert_eq!(report.kind, FileKind::Mp3Pro);
        let dec = decode(&enc.bytes, &Default::default()).unwrap();
        assert_eq!(dec.sbr_frames, dec.frames);
        assert_eq!(dec.fallback_frames, 0);
        assert_eq!(dec.sample_rate, output_sr);
        assert_eq!(dec.channels, channels);
        assert_eq!(
            dec.pcm.len(),
            dec.frames * 1152 * usize::from(channels)
        );
        // Output must not be silent and must stay finite/within i16 range.
        assert!(dec.pcm.iter().any(|&s| s != 0));
    }
}

#[test]
fn sbr_band_tables_match_reference_examples() {
    use tems_mp3::mp3pro::SbrHeader;
    use tems_mp3::sbr::bands::SbrBandTables;

    let mut header = SbrHeader::default_mp3pro(22_050);
    header.start_freq = 5;
    header.stop_freq = 12;
    header.freq_scale = 2;
    header.alter_scale = 1;
    header.noise_bands = 2;
    header.limiter_bands = 2;
    let bands = SbrBandTables::from_header(&header, 44_100).unwrap();
    assert_eq!(bands.k0, 17);
    assert_eq!(bands.k2, 59);
    assert_eq!(bands.n_high, 16);
    assert_eq!(bands.n_reduced, 8);
    assert_eq!(bands.f_high, vec![17, 18, 19, 20, 22, 24, 26, 28, 30, 32, 34, 37, 41, 45, 49, 54, 59]);
    assert_eq!(bands.f_reduced, vec![17, 19, 22, 26, 30, 34, 41, 49, 59]);
    assert_eq!(bands.f_noise, vec![17, 22, 30, 41, 59]);
    assert_eq!(bands.f_limiter_relative, vec![0, 5, 13, 24, 42]);
    assert_eq!(bands.offset_low_to_high, 0);
}

#[test]
fn qmf_analysis_synthesis_roundtrip_preserves_lowband_tone() {
    use tems_mp3::sbr::qmf::{Complex, QmfAnalysis, QmfSynthesis};
    let sr = 22_050u32;
    let frames = 6usize;
    let mut analysis = QmfAnalysis::new();
    let mut synthesis = QmfSynthesis::new();
    let mut input = Vec::new();
    for i in 0..frames * 576 {
        input.push((2.0 * std::f32::consts::PI * 1000.0 * i as f32 / sr as f32).sin() * 0.3);
    }
    let mut output = Vec::new();
    for f in 0..frames {
        let chunk = &input[f * 576..(f + 1) * 576];
        let rows = analysis.analyze_frame(chunk);
        // Only the 32 analyzed low bands are kept (as when SBR has no HF).
        let mut full_rows = rows.clone();
        for row in &mut full_rows {
            for c in row[32..].iter_mut() {
                *c = Complex::ZERO;
            }
        }
        output.extend(synthesis.synthesize_frame(&full_rows, 0, 32));
    }
    // After the filterbank delay, the output must be a clean 1 kHz tone.
    let start = 1200usize;
    let end = output.len().min(start + 1024);
    let seg = &output[start..end];
    let peak = seg.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    assert!((peak - 0.3).abs() < 0.05, "unexpected restored peak {peak}");
    let rms = (seg.iter().map(|v| v * v).sum::<f32>() / seg.len() as f32).sqrt();
    assert!((rms - 0.3 / 2.0f32.sqrt()).abs() < 0.04, "unexpected rms {rms}");
}

#[test]
fn mp3pro_encoder_selects_presets_and_keeps_target_bitrate() {
    use tems_mp3::mp3core::frame::FrameWalker;
    use tems_mp3::mp3core::frame::parse_header;

    let cases = [
        // (input/output rate, channels, bitrate, expected core rate, start, stop, freq_scale)
        (44_100u32, 1u16, 32u32, 22_050u32, 6u8, 9u8, 2u8),
        (44_100, 2, 64, 22_050, 10, 9, 2),
        (32_000, 1, 32, 16_000, 8, 13, 2),
        (48_000, 2, 96, 24_000, 12, 13, 2),
    ];
    for (sr, channels, bitrate, core_rate, start, stop, fscale) in cases {
        let pcm = sine_pcm(sr, channels, 0.25, 440.0);
        let enc = encode_pcm(
            &pcm,
            sr,
            channels,
            &EncoderOptions::mp3pro().with_bitrate(bitrate),
            None,
        )
        .unwrap();
        let report = detect(&enc.bytes);
        assert_eq!(report.kind, FileKind::Mp3Pro);
        assert_eq!(report.core_sample_rate, Some(core_rate));
        let hdr = report.mp3pro.as_ref().unwrap().header.clone().unwrap();
        assert_eq!(hdr.start_freq, start);
        assert_eq!(hdr.stop_freq, stop);
        assert_eq!(hdr.freq_scale, fscale);
        let first = FrameWalker::new(&enc.bytes).next().unwrap();
        let frame_hdr = parse_header(first.data).unwrap();
        assert_eq!(frame_hdr.bitrate_kbps, Some(bitrate));
        let dec = decode(&enc.bytes, &Default::default()).unwrap();
        assert_eq!(dec.sbr_frames, dec.frames);
        assert_eq!(dec.fallback_frames, 0);
    }
}

#[test]
fn mp3pro_encoder_analyzes_high_band_energy() {
    use tems_mp3::sbr::qmf::QmfAnalysis64;

    fn high_energy(samples: &[i16]) -> f64 {
        let mut analysis = QmfAnalysis64::new();
        let mut total = 0.0f64;
        let mut pos = 0usize;
        while pos + 1152 <= samples.len() {
            let frame: Vec<f32> = samples[pos..pos + 1152]
                .iter()
                .map(|&v| f32::from(v))
                .collect();
            let rows = analysis.analyze_frame(&frame);
            for row in &rows {
                for k in 32..64 {
                    total += f64::from(row[k].norm_sq());
                }
            }
            pos += 1152;
        }
        total
    }

    let sr = 44_100u32;
    let n = sr as usize / 2;
    let pcm: Vec<i16> = (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            (((2.0 * std::f32::consts::PI * 1000.0 * t).sin()
                + (2.0 * std::f32::consts::PI * 15_000.0 * t).sin())
                * 6000.0) as i16
        })
        .collect();
    let enc = encode_pcm(
        &pcm,
        sr,
        1,
        &EncoderOptions::mp3pro().with_bitrate(32),
        None,
    )
    .unwrap();
    let dec = decode(&enc.bytes, &Default::default()).unwrap();
    let input_high = high_energy(&pcm);
    let output_high = high_energy(&dec.pcm);
    assert!(input_high > 0.0);
    let ratio = output_high / input_high;
    assert!(
        (0.4..2.5).contains(&ratio),
        "unexpected high-band energy ratio {ratio}"
    );
}

#[test]
fn mp3pro_progress_reports_sbr_postprocessing_frames() {
    let sample_rate = 44_100u32;
    let pcm = sine_pcm(sample_rate, 1, 0.25, 440.0);
    let opts = EncoderOptions::mp3pro().with_bitrate(32);
    let mut events = Vec::new();
    let mut cb = |p: &tems_mp3::EncodeProgress| events.push(p.clone());
    let enc = encode_pcm(&pcm, sample_rate, 1, &opts, Some(&mut cb)).unwrap();

    assert!(events.iter().any(|p| p.phase == tems_mp3::EncodePhase::Encoding));
    assert!(events.iter().any(|p| p.phase == tems_mp3::EncodePhase::Finalizing));
    assert!(events.iter().any(|p| p.phase == tems_mp3::EncodePhase::Completed));

    let sbr: Vec<_> = events
        .iter()
        .filter(|p| p.phase == tems_mp3::EncodePhase::SbrProcessing)
        .collect();
    assert!(sbr.len() >= 2, "expected incremental SBR post-processing events");
    let first = sbr.first().unwrap();
    let last = sbr.last().unwrap();
    assert_eq!(first.frames_done, 0);
    assert_eq!(first.percent(), Some(30.0));
    let total_frames = first.total_frames.expect("total frame count");
    assert_eq!(total_frames, enc.summary.frames);
    assert_eq!(last.frames_done, total_frames);
    let end_pct = last.percent().unwrap();
    assert!((end_pct - 97.0).abs() < 0.1, "unexpected end SBR percentage {end_pct}");
    assert!(last.samples_done <= enc.summary.samples_in);
    // Overall percentage is monotonic across all phases and only reaches
    // 100% in the final Finalizing/Completed events, after SBR is done.
    let percentages: Vec<f32> = events.iter().filter_map(|p| p.percent()).collect();
    for pair in percentages.windows(2) {
        assert!(pair[1] >= pair[0], "non-monotonic progress {pair:?}");
    }
    assert_eq!(percentages.last().copied(), Some(100.0));
    let finalizing = events
        .iter()
        .rev()
        .find(|p| p.phase == tems_mp3::EncodePhase::Finalizing)
        .expect("finalizing event");
    assert_eq!(finalizing.percent(), Some(100.0));
    assert!(sbr.iter().all(|p| p.percent().unwrap_or(0.0) < 100.0));
    for pair in sbr.windows(2) {
        assert!(pair[1].frames_done >= pair[0].frames_done);
        assert!(pair[1].bytes_written >= pair[0].bytes_written);
    }
    assert_eq!(last.bytes_written, enc.summary.bytes_written);

    // Percent during SBR processing must follow frames, not the already
    // completed PCM sample count.
    let mid = tems_mp3::EncodeProgress {
        phase: tems_mp3::EncodePhase::SbrProcessing,
        samples_done: 100,
        total_samples: Some(100),
        frames_done: 25,
        total_frames: Some(100),
        bytes_written: 0,
            overall_percent: None,
    };
    assert_eq!(mid.percent(), Some(25.0));
}
