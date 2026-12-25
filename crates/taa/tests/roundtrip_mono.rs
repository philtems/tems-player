//! End-to-end mono, long-block round trip.
//!
//! MDCT -> quantization -> Annex B range coder -> decode -> dequantization
//! -> IMDCT -> overlap-add. Checks that the decoded symbols match and that
//! the reconstruction has a sane SNR.

use taa::entropy::{decode_mono_long_frame, encode_mono_long_frame, MonoLongFrame};
use taa::mdct::{imdct, long_window, mdct, WindowSequence};
use taa::quantize::{dequantize, quantize, step};

const N: usize = 1024;

/// Band edges from Annexe A.1 (44.1 kHz, long blocks).
const EDGES: [usize; 50] = [
    0, 3, 5, 8, 10, 12, 15, 17, 20, 23, 25, 28, 31, 34, 37, 40, 44, 47, 51, 55, 60, 64, 69, 75, 80,
    87, 94, 101, 110, 119, 130, 141, 154, 168, 183, 200, 219, 238, 260, 283, 308, 336, 367, 403,
    445, 496, 562, 652, 788, 1024,
];

fn pseudo_random(len: usize, seed: u64) -> Vec<f64> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((x >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
        })
        .collect()
}

#[test]
fn mono_long_round_trip() {
    let bands = EDGES.len() - 1;
    let widths: Vec<usize> = EDGES.windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(widths.iter().sum::<usize>(), N);

    let frames = 4;
    let signal = pseudo_random(frames * N + 2 * N, 0xDEAD_BEEF);
    let win = long_window(WindowSequence::OnlyLong, N);

    // Analysis: one windowed MDCT per frame.
    let mut spectra = Vec::with_capacity(frames);
    for f in 0..frames {
        let base = f * N;
        let mut buf = vec![0.0; 2 * N];
        for i in 0..2 * N {
            buf[i] = signal[base + i] * win[i];
        }
        spectra.push(mdct(&buf));
    }

    // Pick a global gain from the peak coefficient so that q stays in a
    // reasonable range. One step for all bands (scalefactor = 0).
    let max_abs = spectra
        .iter()
        .flat_map(|s| s.iter())
        .fold(0.0f64, |m, &x| m.max(x.abs()));
    let delta_desired = (max_abs / 64.0).max(1e-12);
    let g = (190.0 + 4.0 * delta_desired.log2())
        .round()
        .clamp(0.0, 255.0) as u8;
    let delta = step(g, 0);

    let mut out = vec![0.0; signal.len()];
    let mut total_bytes = 0usize;

    for (f, spectrum) in spectra.iter().enumerate() {
        let mut band_active = vec![false; bands];
        let mut coefficients = vec![Vec::new(); bands];
        for b in 0..bands {
            let mut band = Vec::with_capacity(widths[b]);
            let mut any = false;
            for &x in &spectrum[EDGES[b]..EDGES[b + 1]] {
                let q = quantize(x, delta);
                any |= q != 0;
                band.push(q);
            }
            if any {
                band_active[b] = true;
                coefficients[b] = band;
            }
        }
        let frame = MonoLongFrame {
            global_gain: g,
            pns_start_band: None,
            tns: None,
            scalefactors: vec![0; bands],
            band_active,
            pns: vec![None; bands],
            coefficients,
        };

        let bytes = encode_mono_long_frame(&frame, &widths);
        total_bytes += bytes.len();
        let decoded = decode_mono_long_frame(&bytes, &widths).expect("decode");
        assert_eq!(decoded, frame, "frame {f}");

        let mut spec2 = vec![0.0; N];
        for b in 0..bands {
            if decoded.band_active[b] {
                for (k, &q) in decoded.coefficients[b].iter().enumerate() {
                    spec2[EDGES[b] + k] = dequantize(q, delta);
                }
            }
        }

        let y = imdct(&spec2);
        let base = f * N;
        for i in 0..2 * N {
            out[base + i] += y[i] * win[i];
        }
    }

    // The first half-frame and the last half-frame are incomplete.
    let (mut sig_power, mut err_power) = (0.0f64, 0.0f64);
    for i in N..(frames - 1) * N {
        sig_power += signal[i] * signal[i];
        let e = out[i] - signal[i];
        err_power += e * e;
    }
    let snr = 10.0 * (sig_power / err_power).log10();
    let seconds = frames as f64 * N as f64 / 44_100.0;
    let kbps = total_bytes as f64 * 8.0 / seconds / 1000.0;

    println!(
        "global_gain={g} delta={delta:.4} bytes={total_bytes} bitrate={kbps:.1} kbps SNR={snr:.1} dB"
    );

    assert!(snr > 15.0, "SNR too low: {snr:.1} dB");
}
