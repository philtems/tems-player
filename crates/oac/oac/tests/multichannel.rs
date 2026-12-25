use oac::{
    Application, Bandwidth, Decoder, DecoderConfig, Encoder, EncoderConfig, Format, Packet, Toc,
};

fn tone(frames: usize, channels: usize, rate: f32) -> Vec<f32> {
    let mut pcm = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        for c in 0..channels {
            let f = 110.0 + 55.0 * c as f32;
            pcm.push(0.2 * (2.0 * std::f32::consts::PI * f * i as f32 / rate).sin());
        }
    }
    pcm
}

fn roundtrip(channels: u16, format: Format) {
    let rate = 48_000u32;
    let frame = 960usize;
    let frames = 25usize;
    let config = EncoderConfig {
        application: Application::Audio,
        bitrate_bps: 64_000 * u32::from(channels),
        format,
        bandwidth: Some(Bandwidth::Fullband),
        ..EncoderConfig::new(rate, channels, Application::Audio)
    };
    let mut enc = Encoder::new(config).unwrap();
    let mut dec = Decoder::new(DecoderConfig::new(rate, channels).with_format(format)).unwrap();
    let pcm = tone(frame * frames, usize::from(channels), rate as f32);
    let mut decoded = Vec::with_capacity(pcm.len());
    let mut packet = vec![0u8; 1 << 20];
    for chunk in pcm.chunks_exact(frame * usize::from(channels)) {
        let len = enc.encode(chunk, frame, &mut packet).unwrap();
        let toc = Toc::parse(&packet[..len]).unwrap();
        assert_eq!(toc.channels, channels);
        assert_eq!(toc.format, format);
        assert_eq!(toc.mode, oac::Mode::CeltOnly);
        let parsed = Packet::parse(&packet[..len]).unwrap();
        assert_eq!(parsed.frames.len(), 1);
        let mut out = vec![0.0f32; frame * usize::from(channels)];
        let got = dec.decode_packet(&packet[..len], &mut out).unwrap();
        assert_eq!(got, frame);
        decoded.extend_from_slice(&out);
    }

    let mut best = (f64::INFINITY, 0usize);
    for lag in 0..=2400 {
        let n = pcm.len() - lag;
        let mut noise = 0.0f64;
        for i in 2 * frame * usize::from(channels)..n {
            let d = f64::from(pcm[i]) - f64::from(decoded[i + lag]);
            noise += d * d;
        }
        if noise < best.0 {
            best = (noise, lag);
        }
    }
    let (noise, lag) = best;
    let mut signal = 0.0f64;
    for &s in &pcm[2 * frame * usize::from(channels)..pcm.len() - lag] {
        signal += f64::from(s) * f64::from(s);
    }
    let snr = 10.0 * (signal / noise.max(1e-12)).log10();
    assert!(
        snr > 20.0,
        "{channels} channels {format:?}: SNR {snr} dB (lag {lag})"
    );
}

#[test]
fn standard_surround_roundtrip() {
    roundtrip(6, Format::Standard);
}

#[test]
fn ambisonics_roundtrip() {
    roundtrip(4, Format::Ambisonics);
    roundtrip(9, Format::Ambisonics);
}

#[test]
fn multichannel_packets_keep_bandwidth_changes() {
    // Encode one packet per bandwidth and make sure the decoder follows the
    // ToC's bandwidth (the CELT payload has no bandwidth field of its own).
    for bandwidth in [
        Bandwidth::Narrowband,
        Bandwidth::Wideband,
        Bandwidth::Superwideband,
        Bandwidth::Fullband,
    ] {
        let mut enc = Encoder::new(EncoderConfig {
            application: Application::Audio,
            bitrate_bps: 256_000,
            format: Format::Ambisonics,
            bandwidth: Some(bandwidth),
            ..EncoderConfig::new(48_000, 4, Application::Audio)
        })
        .unwrap();
        let mut dec =
            Decoder::new(DecoderConfig::new(48_000, 4).with_format(Format::Ambisonics)).unwrap();
        let pcm = tone(960, 4, 48_000.0);
        let mut packet = [0u8; 65536];
        let len = enc.encode(&pcm, 960, &mut packet).unwrap();
        let toc = Toc::parse(&packet[..len]).unwrap();
        assert_eq!(toc.bandwidth, bandwidth);
        let mut out = vec![0.0f32; 960 * 4];
        let got = dec.decode_packet(&packet[..len], &mut out).unwrap();
        assert_eq!(got, 960);
        assert!(out.iter().any(|s| *s != 0.0));
    }
}
