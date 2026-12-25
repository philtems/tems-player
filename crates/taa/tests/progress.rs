//! The progress API must report monotonic, consistent status and still produce
//! a byte-identical stream to the plain entry points.

use std::f64::consts::PI;

use taa::wav::{read_wav, write_wav, WavInfo};
use taa::{
    decode_wav, decode_wav_with_progress, encode_wav, encode_wav_with_progress, DecodeStatus,
    EncodeStatus,
};

fn tone_stereo(len: usize, sample_rate: u32) -> Vec<i16> {
    let mut out = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f64 / sample_rate as f64;
        let left = (2.0 * PI * 440.0 * t).sin() * 8000.0;
        let right = (2.0 * PI * 660.0 * t).sin() * 6000.0;
        out.push(left as i16);
        out.push(right as i16);
    }
    out
}

fn wav_bytes(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let info = WavInfo {
        channels,
        sample_rate,
        bits_per_sample: 16,
        total_samples: samples.len() as u64,
    };
    let mut bytes = Vec::new();
    write_wav(&mut bytes, &info, samples).unwrap();
    bytes
}

#[test]
fn encode_progress_is_monotonic_and_complete() {
    let sample_rate = 44_100;
    let samples = tone_stereo(44_100, sample_rate);
    let input = wav_bytes(&samples, sample_rate, 2);

    let mut statuses: Vec<EncodeStatus> = Vec::new();
    let mut encoded = Vec::new();
    encode_wav_with_progress(&input[..], &mut encoded, 128_000, |status| {
        statuses.push(*status);
    })
    .unwrap();

    assert!(statuses.len() > 2);
    let first = statuses.first().unwrap();
    assert_eq!(first.samples_encoded, 0);
    assert_eq!(first.progress(), 0.0);
    assert_eq!(first.frames_encoded, 0);

    let last = statuses.last().unwrap();
    assert!(last.is_complete());
    assert_eq!(last.progress(), 1.0);
    assert_eq!(last.samples_encoded, 44_100);
    assert_eq!(last.frames_encoded, last.total_frames);
    assert_eq!(last.bytes_written(), encoded.len() as u64);
    assert_eq!(last.header_bytes, 21);
    assert_eq!(last.sample_rate, sample_rate);
    assert_eq!(last.channels, 2);
    assert_eq!(last.bitrate, 128_000);
    assert!((last.duration_seconds() - 1.0).abs() < 1e-9);
    assert!(last.compression_ratio() > 4.0);
    assert!(last.bitrate_kbps() > 100.0);

    for window in statuses.windows(2) {
        let (a, b) = (&window[0], &window[1]);
        assert!(b.samples_encoded >= a.samples_encoded);
        assert!(b.frames_encoded >= a.frames_encoded);
        assert!(b.bytes_written() >= a.bytes_written());
        assert!(b.progress() >= a.progress());
        assert_eq!(a.total_samples, b.total_samples);
        assert_eq!(a.total_frames, b.total_frames);
    }

    // The callback form must not change the output.
    let mut reference = Vec::new();
    encode_wav(&input[..], &mut reference, 128_000).unwrap();
    assert_eq!(reference, encoded);
}

#[test]
fn decode_progress_is_monotonic_and_complete() {
    let sample_rate = 44_100;
    let samples = tone_stereo(44_100, sample_rate);
    let input = wav_bytes(&samples, sample_rate, 2);

    let mut encoded = Vec::new();
    encode_wav(&input[..], &mut encoded, 128_000).unwrap();

    let mut statuses: Vec<DecodeStatus> = Vec::new();
    let mut decoded = Vec::new();
    decode_wav_with_progress(&encoded[..], &mut decoded, |status| {
        statuses.push(*status);
    })
    .unwrap();

    assert!(statuses.len() > 2);
    let first = statuses.first().unwrap();
    assert_eq!(first.samples_decoded, 0);
    assert_eq!(first.progress(), 0.0);

    let last = statuses.last().unwrap();
    assert!(last.is_complete());
    assert_eq!(last.progress(), 1.0);
    assert_eq!(last.samples_decoded, 44_100);
    assert_eq!(last.frames_decoded, last.total_frames);
    assert_eq!(last.bytes_read(), encoded.len() as u64);
    assert_eq!(last.sample_rate, sample_rate);
    assert_eq!(last.channels, 2);
    assert_eq!(last.bitrate, 128_000);
    assert!((last.duration_seconds() - 1.0).abs() < 1e-9);
    assert!(last.compression_ratio() > 4.0);

    for window in statuses.windows(2) {
        let (a, b) = (&window[0], &window[1]);
        assert!(b.samples_decoded >= a.samples_decoded);
        assert!(b.frames_decoded >= a.frames_decoded);
        assert!(b.bytes_read() >= a.bytes_read());
        assert!(b.progress() >= a.progress());
    }

    let mut reference = Vec::new();
    decode_wav(&encoded[..], &mut reference).unwrap();
    assert_eq!(reference, decoded);

    let (info, pcm) = read_wav(&decoded[..]).unwrap();
    assert_eq!(info.channels, 2);
    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(pcm.len(), samples.len());
}
