//! Compare the allocated quantization noise to the masking thresholds.
//!
//! Mono only. For each frame: MDCT, psychoacoustic thresholds, allocation,
//! dequantization, then the per-band noise/threshold ratio.

use std::fs::File;
use std::io::BufReader;

use taa::alloc::{allocate_mono, BandSource, ShapeSmoothing};
use taa::container::{band_edges, nominal_frame_bytes};
use taa::entropy::{encode_mono_long_frame, MonoLongFrame};
use taa::mdct::{long_window, mdct, WindowSequence};
use taa::psy::PsyConfig;
use taa::quantize::{dequantize, quantize, step};
use taa::wav::read_wav;

fn build_frame(
    spectrum: &[f64],
    edges: &[usize],
    widths: &[usize],
    gain: u8,
    sf: &[i32],
) -> MonoLongFrame {
    let bands = widths.len();
    let mut band_active = vec![false; bands];
    let mut coefficients = vec![Vec::new(); bands];
    for b in 0..bands {
        let delta = step(gain, sf[b]);
        let mut band = Vec::with_capacity(widths[b]);
        let mut any = false;
        for &x in &spectrum[edges[b]..edges[b + 1]] {
            let q = quantize(x, delta);
            any |= q != 0;
            band.push(q);
        }
        if any {
            band_active[b] = true;
            coefficients[b] = band;
        }
    }
    MonoLongFrame {
        global_gain: gain,
        pns_start_band: None,
        tns: None,
        scalefactors: sf.to_vec(),
        band_active,
        pns: vec![None; bands],
        coefficients,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: psynoise <input.wav> <kbps> [frames]");
        return Ok(());
    }
    let kbps: u32 = args[1].parse()?;
    let bitrate = kbps * 1000;
    let frame_count: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);

    let (info, samples) = read_wav(BufReader::new(File::open(&args[0])?))?;
    if info.channels != 1 {
        return Err("this tool handles mono WAV files only".into());
    }
    let sample_rate = info.sample_rate;
    let edges = band_edges(sample_rate)?;
    let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let config = PsyConfig::new(sample_rate, edges);
    let window = long_window(WindowSequence::OnlyLong, 1024);
    let capacity = nominal_frame_bytes(bitrate, sample_rate).saturating_sub(4);
    let total = samples.len();

    let mut worst = 0.0f64;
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
        let allocation = allocate_mono(
            BandSource::Long {
                spectrum: &spectrum,
            },
            &psy,
            edges,
            &widths,
            capacity,
            true,
            0,
            ShapeSmoothing::None,
            |gain, sf| {
                encode_mono_long_frame(&build_frame(&spectrum, edges, &widths, gain, sf), &widths)
            },
        );

        let mut max_ratio = 0.0f64;
        let mut max_band = 0usize;
        let mut max_noise = 0.0f64;
        let mut max_threshold = 0.0f64;
        let mut sum_ratio = 0.0f64;
        let mut over = 0usize;
        let mut counted = 0usize;
        for b in 0..widths.len() {
            let delta = step(allocation.global_gain, allocation.scalefactors[b]);
            let mut noise = 0.0f64;
            for k in edges[b]..edges[b + 1] {
                let q = quantize(spectrum[k], delta);
                let y = dequantize(q, delta);
                noise += (spectrum[k] - y).powi(2);
            }
            if psy.threshold[b] > 0.0 {
                let ratio = noise / psy.threshold[b];
                if ratio > max_ratio {
                    max_ratio = ratio;
                    max_band = b;
                    max_noise = noise;
                    max_threshold = psy.threshold[b];
                }
                sum_ratio += ratio;
                counted += 1;
                if ratio > 1.0 {
                    over += 1;
                }
            }
        }
        worst = worst.max(max_ratio);
        println!(
            "frame {frame:3} offset={:4} gain={:3} bytes={:4}/{capacity}  max={max_ratio:7.2}  mean={:7.2}  over={over}/{counted}",
            allocation.offset,
            allocation.global_gain,
            allocation.payload.len(),
            sum_ratio / counted.max(1) as f64
        );
        if max_ratio > 1.0 {
            println!(
                "    worst band {max_band}: sf={:4} noise={max_noise:.3e} threshold={max_threshold:.3e}",
                allocation.scalefactors[max_band]
            );
        }
    }
    println!("worst max ratio: {worst:.2}");
    Ok(())
}
