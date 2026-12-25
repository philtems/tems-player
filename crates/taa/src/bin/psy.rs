//! Dump per-band psychoacoustic thresholds for a WAV file.

use std::fs::File;
use std::io::BufReader;

use taa::container::band_edges;
use taa::mdct::{long_window, mdct, WindowSequence};
use taa::psy::PsyConfig;
use taa::wav::read_wav;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: psy <input.wav> [frames]");
        return Ok(());
    }
    let frame_count: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);

    let (info, samples) = read_wav(BufReader::new(File::open(&args[0])?))?;
    if info.channels != 1 {
        return Err("this tool currently handles mono WAV files only".into());
    }
    let sample_rate = info.sample_rate;
    let edges = band_edges(sample_rate)?;
    let config = PsyConfig::new(sample_rate, edges);
    let window = long_window(WindowSequence::OnlyLong, 1024);
    let total = samples.len();

    for frame in 0..frame_count {
        let base = frame * 1024;
        let mut buf = vec![0.0f64; 2048];
        for (i, slot) in buf.iter_mut().enumerate() {
            let index = base + i;
            let sample = if index < total {
                f64::from(samples[index])
            } else {
                0.0
            };
            *slot = sample * window[i];
        }
        let spectrum = mdct(&buf);
        let psy = config.analyze(&spectrum);

        println!("frame {frame}  pe={:.1}", psy.pe);
        for (b, (&energy, &threshold)) in psy.energy.iter().zip(&psy.threshold).enumerate() {
            let center = 0.5 * (edges[b] + edges[b + 1]) as f64 * sample_rate as f64 / 2048.0;
            let e_db = 10.0 * (energy + 1e-30).log10();
            let t_db = 10.0 * (threshold + 1e-30).log10();
            println!("  band {b:2}  {center:7.0} Hz  E {e_db:8.1} dB  T {t_db:8.1} dB");
        }
    }
    Ok(())
}
