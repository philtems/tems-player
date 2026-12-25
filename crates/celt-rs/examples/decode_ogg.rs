//! Decode an Ogg/CELT file to WAV.
//!
//! Usage:
//!
//! ```text
//! cargo run --example decode_ogg -- input.ogg output.wav
//! ```

mod support;

use celt::decode_ogg_with_progress;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or("missing input.ogg")?;
    let output = args.next().ok_or("missing output.wav")?;

    let file = std::fs::File::open(&input).map_err(|e| e.to_string())?;
    let mut last_report = 0u64;
    let decoded = decode_ogg_with_progress(file, |progress| {
        if let Some(fraction) = progress.fraction() {
            let whole = (fraction * 100.0).floor() as u64;
            if whole != last_report {
                eprint!("\rDecoding: {whole:3}%");
                last_report = whole;
            }
        } else if progress.status.frames_decoded / 100 != last_report {
            last_report = progress.status.frames_decoded / 100;
            eprint!("\rDecoding: {} frames", progress.status.frames_decoded);
        }
    })
    .map_err(|e| e.to_string())?;
    eprintln!();

    support::write_wav(
        &output,
        &decoded.samples,
        decoded.channels(),
        decoded.sample_rate(),
    )?;
    println!(
        "Wrote {} ({:.2} s, {} Hz, {} channels, {} frames)",
        output,
        decoded.duration_secs(),
        decoded.sample_rate(),
        decoded.channels(),
        decoded.frames()
    );
    Ok(())
}
