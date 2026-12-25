use oac::{Application, Decoder, DecoderConfig, EncodePhase, Encoder, EncoderConfig, Toc};

fn sine(frames: usize, channels: usize, freq: f32, rate: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let s = (2.0 * std::f32::consts::PI * freq * i as f32 / rate).sin() * 0.4;
        for _ in 0..channels {
            out.push(s);
        }
    }
    out
}

fn encoder(rate: u32, channels: u16) -> Encoder {
    Encoder::new(EncoderConfig {
        application: Application::RestrictedLowDelay,
        bitrate_bps: 96_000,
        ..EncoderConfig::new(rate, channels, Application::RestrictedLowDelay)
    })
    .unwrap()
}

#[test]
fn encode_decode_every_frame_duration() {
    for &(channels, rate) in &[(1u16, 48_000u32), (2, 48_000), (1, 16_000)] {
        for &samples in &[120usize, 240, 480, 960, 1920, 2880, 3840, 5760] {
            // 2.5 ms at 16 kHz is 40 samples, not 120.
            let samples = if rate == 16_000 { samples / 3 } else { samples };
            if samples == 0 {
                continue;
            }
            let mut enc = encoder(rate, channels);
            let mut dec = Decoder::new(DecoderConfig::new(rate, channels)).unwrap();
            let pcm = sine(samples, usize::from(channels), 440.0, rate as f32);
            let mut packet = vec![0u8; 4096];
            let len = enc.encode(&pcm, samples, &mut packet).unwrap();
            let toc = Toc::parse(&packet[..len]).unwrap();
            assert_eq!(
                toc.samples_per_packet(rate),
                samples,
                "{channels} ch, {rate} Hz, {samples} samples"
            );
            let mut out = vec![0.0f32; samples * usize::from(channels)];
            let got = dec.decode_packet(&packet[..len], &mut out).unwrap();
            assert_eq!(got, samples);
        }
    }
}

#[test]
fn celt_roundtrip_has_reasonable_quality() {
    let rate = 48_000;
    let channels = 2;
    let frame = 960;
    let mut enc = encoder(rate, channels);
    let mut dec = Decoder::new(DecoderConfig::new(rate, channels)).unwrap();
    let pcm = sine(frame * 24, usize::from(channels), 440.0, rate as f32);

    let mut decoded = Vec::new();
    let mut packet = vec![0u8; 4096];
    for chunk in pcm.chunks_exact(frame * usize::from(channels)) {
        let len = enc.encode(chunk, frame, &mut packet).unwrap();
        let mut out = vec![0.0f32; frame * usize::from(channels)];
        let got = dec.decode_packet(&packet[..len], &mut out).unwrap();
        assert_eq!(got, frame);
        decoded.extend_from_slice(&out);
    }

    // The CELT path has a fixed algorithmic delay; align the decoded stream
    // before measuring error.
    let skip = frame * 2 * usize::from(channels);
    let mut best = (f64::INFINITY, 0usize);
    for lag in 0..=480usize {
        let mut noise = 0.0f64;
        for i in skip..pcm.len() - lag {
            let d = f64::from(pcm[i]) - f64::from(decoded[i + lag]);
            noise += d * d;
        }
        if noise < best.0 {
            best = (noise, lag);
        }
    }
    let (noise, lag) = best;
    let mut signal = 0.0f64;
    for &sample in &pcm[skip..pcm.len() - lag] {
        signal += f64::from(sample) * f64::from(sample);
    }
    let snr = 10.0 * (signal / noise.max(1e-12)).log10();
    assert!(snr > 15.0, "SNR too low: {snr} dB (lag {lag})");
}

#[test]
fn status_and_progress_report_counters() {
    let mut enc = encoder(48_000, 1);
    let frame = 960;
    let total = frame * 10;
    enc.set_total_samples(total as u64);
    assert_eq!(enc.status().phase, EncodePhase::Buffering);
    assert_eq!(enc.status().fraction(), Some(0.0));

    let pcm = sine(frame, 1, 330.0, 48_000.0);
    let mut packet = [0u8; 1500];
    let mut updates = Vec::new();
    for _ in 0..10 {
        enc.encode_with_progress(&pcm, frame, &mut packet, &mut |status| {
            updates.push(*status);
        })
        .unwrap();
    }
    let last = *updates.last().unwrap();
    assert_eq!(last.samples_done, total as u64);
    assert_eq!(last.frames_done, 10);
    assert!(last.bytes_done > 0);
    assert_eq!(last.fraction(), Some(1.0));
    assert_eq!(last.percent(), Some(100.0));

    enc.finish_with_progress(&mut |status| updates.push(*status));
    assert_eq!(updates.last().unwrap().phase, EncodePhase::Finished);
    assert!(enc.status().is_finished());
}

#[test]
fn packet_header_reports_mode_and_duration() {
    let mut enc = encoder(48_000, 1);
    let pcm = sine(960, 1, 440.0, 48_000.0);
    let mut packet = [0u8; 1500];
    let len = enc.encode(&pcm, 960, &mut packet).unwrap();
    let toc = Toc::parse(&packet[..len]).unwrap();
    assert_eq!(toc.mode, oac::Mode::CeltOnly);
    assert_eq!(toc.channels, 1);
    assert_eq!(toc.frame_duration_ms(), 20.0);
}
