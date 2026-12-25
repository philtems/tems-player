//! Encode a WAV file to Ogg/CELT.
//!
//! Usage:
//!
//! ```text
//! cargo run --example encode_wav -- input.wav output.ogg [bitrate_kbps] [frame_size]
//! ```
//!
//! `frame_size` must be 120, 240, 480 (default) or 960.

mod support;

use celt::{EncoderConfig, OggEncoder, Prediction};

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or("missing input.wav")?;
    let output = args.next().ok_or("missing output.ogg")?;
    let bitrate_kbps: u32 = args
        .next()
        .map(|s| s.parse().map_err(|e| format!("bad bitrate: {e}")))
        .transpose()?
        .unwrap_or(64);
    let frame_size: usize = args
        .next()
        .map(|s| s.parse().map_err(|e| format!("bad frame size: {e}")))
        .transpose()?
        .unwrap_or(480);

    let (pcm, channels, sample_rate) = support::read_wav(&input)?;
    let config = EncoderConfig {
        sample_rate,
        channels,
        frame_size,
        bitrate: bitrate_kbps * 1000,
        prediction: Prediction::LongTerm,
        ..EncoderConfig::default()
    };
    let total_samples = (pcm.len() / channels as usize) as u64;

    let file = std::fs::File::create(&output).map_err(|e| e.to_string())?;
    let mut encoder = OggEncoder::new(file, config.clone()).map_err(|e| e.to_string())?;
    encoder.set_total_samples(Some(total_samples));
    let mut last_percent = -1i32;
    encoder.set_progress_callback(move |progress| {
        if let Some(percent) = progress.percent() {
            let whole = percent.floor() as i32;
            if whole != last_percent {
                eprint!("\rEncoding: {percent:5.1}%");
                last_percent = whole;
            }
        }
    });

    // Feed the PCM in blocks to demonstrate streaming.
    let block_samples = config.samples_per_frame() * 8;
    for block in pcm.chunks(block_samples.max(1)) {
        encoder.write_pcm(block).map_err(|e| e.to_string())?;
    }
    let (_, status) = encoder.finish_with_status().map_err(|e| e.to_string())?;
    eprintln!();
    println!(
        "Wrote {} ({:.1} KiB, {:.1} kbit/s, {} frames, {:.2} s)",
        output,
        std::fs::metadata(&output)
            .map(|m| m.len() as f64 / 1024.0)
            .unwrap_or(0.0),
        status.average_bitrate_kbps(),
        status.frames_encoded,
        status.duration_secs()
    );
    Ok(())
}
