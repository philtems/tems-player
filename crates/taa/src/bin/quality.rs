//! Perceptual noise analysis: compare a decoded WAV to its original.
//!
//! Both signals are analysed with the codec's long MDCT and psychoacoustic
//! model. The error spectrum is compared to the original masking threshold,
//! which gives noise-to-mask ratios that are much closer to perception than a
//! plain SNR.

use std::fs::File;
use std::io::BufReader;

use taa::container::band_edges;
use taa::mdct::{long_window, mdct, WindowSequence};
use taa::psy::PsyConfig;
use taa::wav::read_wav;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: quality <original.wav> <decoded.wav> [cutoff_hz]");
        return Ok(());
    }
    let cutoff = args
        .get(2)
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|&value| value > 0.0);
    let (ref_info, reference) = read_wav(BufReader::new(File::open(&args[0])?))?;
    let (dec_info, decoded) = read_wav(BufReader::new(File::open(&args[1])?))?;
    if ref_info.channels != dec_info.channels
        || ref_info.sample_rate != dec_info.sample_rate
        || reference.len() != decoded.len()
    {
        return Err("the two files have different formats or lengths".into());
    }
    let channels = ref_info.channels as usize;
    let sample_rate = ref_info.sample_rate;
    let edges = band_edges(sample_rate)?;
    let psy = PsyConfig::new(sample_rate, edges);
    let win = long_window(WindowSequence::OnlyLong, 1024);
    let per_channel = reference.len() / channels;
    let frames = per_channel.saturating_sub(2048) / 1024 + 1;

    let mut log_sum = 0.0f64;
    let mut log_count = 0usize;
    let mut over1 = 0usize;
    let mut over2 = 0usize;
    let mut over4 = 0usize;
    let mut worst = 0.0f64;
    let mut excess = 0.0f64;
    let mut total_noise = 0.0f64;
    let mut total_threshold = 0.0f64;
    let mut fidelity_sum = 0.0f64;

    for ch in 0..channels {
        for frame in 0..frames {
            let base = frame * 1024;
            let mut original_buf = vec![0.0f64; 2048];
            let mut error_buf = vec![0.0f64; 2048];
            for i in 0..2048 {
                let a = f64::from(reference[(base + i) * channels + ch]);
                let b = f64::from(decoded[(base + i) * channels + ch]);
                original_buf[i] = a * win[i];
                error_buf[i] = (a - b) * win[i];
            }
            let original = mdct(&original_buf);
            let error = mdct(&error_buf);
            let psy_frame = psy.analyze(&original);
            let bin_hz = f64::from(sample_rate) / 2048.0;
            for b in 0..edges.len() - 1 {
                if cutoff.is_some_and(|limit| edges[b] as f64 * bin_hz >= limit) {
                    continue;
                }
                let mut noise = 0.0f64;
                for k in edges[b]..edges[b + 1] {
                    noise += error[k] * error[k];
                }
                let threshold = psy_frame.threshold[b].max(1e-30);
                let ratio = noise / threshold;
                log_sum += ratio.max(1e-30).ln();
                let audibility = (ratio - 1.0).max(0.0);
                fidelity_sum += 1.0 / (1.0 + audibility);
                log_count += 1;
                if ratio > 1.0 {
                    over1 += 1;
                }
                if ratio > 2.0 {
                    over2 += 1;
                }
                if ratio > 4.0 {
                    over4 += 1;
                }
                worst = worst.max(ratio);
                excess += (ratio - 1.0).max(0.0);
                total_noise += noise;
                total_threshold += threshold;
            }
        }
    }
    println!(
        "frames={frames} bands={} log_mean={:.2} over1={over1} over2={over2} over4={over4} worst={worst:.1} excess={:.2} noise/thr={:.4} fidelity={:.2}%",
        log_count,
        log_sum / log_count.max(1) as f64,
        excess / log_count.max(1) as f64,
        total_noise / total_threshold.max(1e-30),
        100.0 * fidelity_sum / log_count.max(1) as f64,
    );
    Ok(())
}
