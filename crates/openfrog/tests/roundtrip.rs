use openfrog::{
    decode_file, decode_wav, encode_pcm, encode_pcm_with_preset, encode_pcm_with_progress,
    encode_wav, encode_wav_with_preset, AudioFormat, ChannelConfig, CompressionPreset, Decoder,
    EncodeState, Encoder, EncoderConfig, SampleType,
};

fn make_pcm(format: AudioFormat, frames: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as i64
    };
    let bps = format.bytes_per_sample();
    let mut out = Vec::with_capacity(frames * format.channels as usize * bps);
    for i in 0..frames {
        for ch in 0..format.channels {
            // Mix a periodic component, random noise and occasional large impulses
            // to exercise the residual coder's escape path as well.
            let phase = (i as f64 * 0.017 + ch as f64 * 0.31).sin();
            let amp = 1i64 << (format.bits_per_sample().min(31) - 2);
            let mut v = (phase * amp as f64) as i64 + (next() % (amp / 8 + 1)) - amp / 16;
            if i % 997 == 5 {
                v = if (i / 997) % 2 == 0 { amp * 2 } else { -amp * 2 };
            }
            if i == 1 {
                v = amp * 2 - 3;
            }
            let min = if format.bits_per_sample() == 32 {
                i32::MIN as i64
            } else {
                -(1i64 << (format.bits_per_sample() - 1))
            };
            let max = if format.bits_per_sample() == 32 {
                i32::MAX as i64
            } else {
                (1i64 << (format.bits_per_sample() - 1)) - 1
            };
            v = v.clamp(min, max);
            let u = match format.sample_type {
                SampleType::Uint8 => (v + 128) as u8 as u64,
                SampleType::Sint8 => (v as i8 as u8) as u64,
                SampleType::Uint16 => (v + 32768) as u16 as u64,
                SampleType::Sint16 => (v as i16 as u16) as u64,
                SampleType::Uint24 => (v + 0x80_0000) as u32 as u64,
                SampleType::Sint24 => ((v as u32) & 0xFF_FFFF) as u64,
                SampleType::Uint32 => ((v as i64 + 0x8000_0000) as u32) as u64,
                SampleType::Sint32 => (v as i32 as u32) as u64,
                _ => unreachable!(),
            };
            for k in 0..bps {
                out.push(((u >> (8 * k)) & 0xFF) as u8);
            }
        }
    }
    out
}

#[test]
fn roundtrip_all_pcm_formats() {
    let types = [
        SampleType::Uint8,
        SampleType::Sint8,
        SampleType::Uint16,
        SampleType::Sint16,
        SampleType::Uint24,
        SampleType::Sint24,
        SampleType::Uint32,
        SampleType::Sint32,
    ];
    for channels in [1u32, 2] {
        for ty in types {
            let format = AudioFormat::new(channels, 44100, ty).unwrap();
            let frames = 5000;
            let pcm = make_pcm(format, frames, channels as u64 * 17 + ty as u64);
            let header = b"TESTHEADER";
            let tail = b"TESTTAIL";
            let mut enc = Encoder::new(format);
            enc.set_header(header.to_vec());
            enc.set_tail(tail.to_vec());
            let mut updates = 0usize;
            let ofr = enc
                .encode(&pcm, |status| {
                    assert_eq!(status.total_points, frames as u64);
                    assert!(status.percent >= 0.0 && status.percent <= 100.0);
                    updates += 1;
                })
                .unwrap();
            assert!(updates >= 2);
            assert_eq!(enc.status().state, EncodeState::Completed);
            assert_eq!(enc.status().processed_points, frames as u64);
            assert!((enc.status().percent - 100.0).abs() < 1e-9);

            let path = std::env::temp_dir().join(format!(
                "optimfrog_test_{}_{:?}.ofr",
                channels, ty
            ));
            std::fs::write(&path, &ofr).unwrap();
            let decoded = decode_file(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(decoded.head, header);
            assert_eq!(decoded.tail, tail);
            assert_eq!(decoded.info.channels, channels);
            assert_eq!(decoded.info.sample_rate, 44100);
            assert_eq!(decoded.info.no_points, frames as u64);
            assert_eq!(decoded.info.bits_per_sample, format.bits_per_sample());
            assert_eq!(decoded.info.channel_config, if channels == 1 { "MONO" } else { "STEREO_LR" });
            assert_eq!(decoded.pcm.len(), pcm.len());
            assert_eq!(decoded.pcm, pcm, "PCM mismatch for {channels} ch {:?}", ty);
        }
    }
}

#[test]
fn wav_roundtrip_and_progress() {
    let format = AudioFormat::new(2, 48000, SampleType::Sint16).unwrap();
    let pcm = make_pcm(format, 1000, 123);
    let mut wav = openfrog::make_wav_header(&format, pcm.len() as u32);
    wav.extend_from_slice(&pcm);
    wav.extend_from_slice(b"trailing!");
    let ofr = encode_wav(&wav).unwrap();
    let path = std::env::temp_dir().join("optimfrog_test_wav_roundtrip.ofr");
    std::fs::write(&path, &ofr).unwrap();
    let out = decode_wav(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(out, wav);
}

#[test]
fn decoder_reads_reference_files_and_seeks() {
    // These files are generated by the real OptimFROG encoder when present.
    let base = "/tmp/opencode/ofr_test";
    for (name, orig) in [
        ("m_fast.ofr", "sine.wav"),
        ("m_normal.ofr", "sine.wav"),
        ("m_high.ofr", "sine.wav"),
        ("m_extra.ofr", "sine.wav"),
        ("m_best.ofr", "sine.wav"),
        ("m_ultra.ofr", "sine.wav"),
        ("m_insane.ofr", "sine.wav"),
        ("m_extrafast.ofr", "sine.wav"),
        ("m_highnew.ofr", "sine.wav"),
        ("m_extranew.ofr", "sine.wav"),
        ("m_bestnew.ofr", "sine.wav"),
        ("m_ultranew.ofr", "sine.wav"),
        ("m_turbonew.ofr", "sine.wav"),
        ("m_fastnew.ofr", "sine.wav"),
        ("m_normalnew.ofr", "sine.wav"),
    ] {
        let path = format!("{base}/{name}");
        if !std::path::Path::new(&path).exists() {
            continue;
        }
        let expected = std::fs::read(format!("{base}/{orig}")).unwrap();
        let mut dec = Decoder::open(&path).unwrap();
        let _head = dec.read_head().unwrap();
        let pcm = dec.read_all(false).unwrap();
        assert_eq!(pcm, expected[44..]);
        assert!(dec.is_seekable());
        dec.seek_point(1000).unwrap();
        assert_eq!(dec.position(), 1000);
        let first = dec.read_points(100, false).unwrap();
        let frame = 4usize;
        assert_eq!(first, expected[44 + 1000 * frame..44 + 1100 * frame]);
    }
}

#[test]
fn compression_presets_roundtrip_and_report_method() {
    let format = AudioFormat::new(2, 44100, SampleType::Sint16).unwrap();
    let frames = 1200;
    let pcm = make_pcm(format, frames, 4242);
    for preset in CompressionPreset::ALL {
        let ofr = encode_pcm_with_preset(format, &pcm, preset).unwrap();
        let path = std::env::temp_dir().join(format!(
            "optimfrog_preset_{}.ofr",
            preset.name()
        ));
        std::fs::write(&path, &ofr).unwrap();
        let decoded = decode_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(decoded.pcm, pcm, "preset {} did not roundtrip", preset);
        assert_eq!(decoded.info.method, preset.name());
        assert_eq!(decoded.info.speedup, "4x");
    }

    assert_eq!("best".parse::<CompressionPreset>().unwrap(), CompressionPreset::Best);
    assert_eq!(
        CompressionPreset::from_name("FaStNeW"),
        Some(CompressionPreset::FastNew)
    );
    assert!(CompressionPreset::from_name("not-a-preset").is_none());

    let mut enc = Encoder::with_preset(format, CompressionPreset::Fast);
    assert_eq!(enc.preset(), CompressionPreset::Fast);
    enc.set_preset(CompressionPreset::Insane);
    assert_eq!(enc.preset(), CompressionPreset::Insane);
}

#[test]
fn engine_presets_cover_all_pcm_formats() {
    let types = [
        SampleType::Uint8,
        SampleType::Sint8,
        SampleType::Uint16,
        SampleType::Sint16,
        SampleType::Uint24,
        SampleType::Sint24,
        SampleType::Uint32,
        SampleType::Sint32,
    ];
    for preset in [
        CompressionPreset::ExtraFast, // filter 2 + reader 2
        CompressionPreset::Best,      // filter 1 + reader 1
        CompressionPreset::HighNew,   // filter 3 + reader 2
    ] {
        for channels in [1u32, 2] {
            for ty in types {
                let format = AudioFormat::new(channels, 44100, ty).unwrap();
                let pcm = make_pcm(format, 320, 9001 + channels as u64 + ty as u64);
                let ofr = encode_pcm_with_preset(format, &pcm, preset).unwrap();
                let path = std::env::temp_dir().join(format!(
                    "optimfrog_engine_{}_{}_{:?}.ofr",
                    preset.name(),
                    channels,
                    ty
                ));
                std::fs::write(&path, &ofr).unwrap();
                let decoded = decode_file(&path).unwrap();
                let _ = std::fs::remove_file(&path);
                assert_eq!(
                    decoded.pcm, pcm,
                    "engine preset {} failed for {} ch {:?}",
                    preset, channels, ty
                );
                assert_eq!(decoded.info.method, preset.name());
            }
        }
    }
}

#[test]
fn engine_presets_short_blocks() {
    let format = AudioFormat::new(2, 44100, SampleType::Sint16).unwrap();
    for preset in [
        CompressionPreset::ExtraFast,
        CompressionPreset::Best,
        CompressionPreset::HighNew,
    ] {
        for frames in [1usize, 17, 129] {
            let pcm = make_pcm(format, frames, 31 + frames as u64);
            let ofr = encode_pcm_with_preset(format, &pcm, preset).unwrap();
            let path = std::env::temp_dir().join(format!(
                "optimfrog_short_{}_{}.ofr",
                preset.name(),
                frames
            ));
            std::fs::write(&path, &ofr).unwrap();
            let decoded = decode_file(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(
                decoded.pcm, pcm,
                "short block failed for {} frames with {}",
                frames, preset
            );
        }
    }
}

#[test]
fn wav_with_preset_roundtrip() {
    let format = AudioFormat::new(2, 44100, SampleType::Sint16).unwrap();
    let pcm = make_pcm(format, 1000, 77);
    let mut wav = openfrog::make_wav_header(&format, pcm.len() as u32);
    wav.extend_from_slice(&pcm);
    let ofr = encode_wav_with_preset(&wav, CompressionPreset::High).unwrap();
    let path = std::env::temp_dir().join("optimfrog_test_wav_preset.ofr");
    std::fs::write(&path, &ofr).unwrap();
    let out = decode_wav(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(out, wav);
}

#[test]
fn free_functions_work() {
    let format = AudioFormat::new(1, 22050, SampleType::Sint16).unwrap();
    let pcm = make_pcm(format, 2000, 9);
    let mut last = None;
    let ofr = encode_pcm_with_progress(
        format,
        b"H",
        &pcm,
        b"T",
        EncoderConfig::default(),
        |s| last = Some(s.clone()),
    )
    .unwrap();
    let status = last.unwrap();
    assert_eq!(status.state, EncodeState::Completed);
    assert_eq!(status.percent, 100.0);
    let _ = encode_pcm(format, &pcm).unwrap();
    assert_eq!(ChannelConfig::from_channels(1).unwrap(), ChannelConfig::Mono);
    assert!(!ofr.is_empty());
}
