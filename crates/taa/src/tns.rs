//! Temporal Noise Shaping (TNS).
//!
//! A short LPC filter is applied along the frequency axis of the long-block
//! MDCT spectrum. The encoder filters the spectrum before quantization with an
//! FIR analysis filter; the decoder applies the all-pole synthesis filter
//! after dequantization. This shapes the quantization noise in time without
//! spending extra bits on the envelope.

/// Filter order.
pub const ORDER: usize = 4;
/// First long-block band covered by TNS (about 5.4 kHz at 44.1 kHz).
pub const START_BAND: usize = 36;
/// Minimum prediction gain, in dB, to enable TNS.
pub const MIN_GAIN_DB: f64 = 1.0;

/// Quantized reflection coefficients, four bits each in `[-7, 7]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tns {
    pub coeffs: [i8; ORDER],
}

impl Tns {
    pub const fn from_codes(coeffs: [i8; ORDER]) -> Self {
        Self { coeffs }
    }
}

/// Reconstruct the LPC coefficients from the quantized reflection
/// coefficients.
pub fn lpc(coeffs: &[i8; ORDER]) -> [f64; ORDER + 1] {
    let mut a = [0.0f64; ORDER + 1];
    a[0] = 1.0;
    for m in 0..ORDER {
        let k = f64::from(coeffs[m]) / 8.0;
        let previous = a;
        for j in 1..=m {
            a[j] = previous[j] + k * previous[m + 1 - j];
        }
        a[m + 1] = k;
    }
    a
}

fn range(edges: &[usize]) -> Option<(usize, usize)> {
    if START_BAND >= edges.len() - 1 {
        return None;
    }
    Some((edges[START_BAND], *edges.last().unwrap()))
}

/// Analyse a long-block spectrum and, when prediction gain is sufficient,
/// filter it in place. Returns the parameters to transmit.
pub fn analyze(spectrum: &mut [f64], edges: &[usize]) -> Option<Tns> {
    let (start, end) = range(edges)?;
    if end <= start + 2 * ORDER {
        return None;
    }
    let x = &spectrum[start..end];
    let mut r = [0.0f64; ORDER + 1];
    for lag in 0..=ORDER {
        let mut sum = 0.0;
        for n in lag..x.len() {
            sum += x[n] * x[n - lag];
        }
        r[lag] = sum;
    }
    if r[0] <= 1e-30 {
        return None;
    }
    // Levinson-Durbin.
    let mut a = [0.0f64; ORDER + 1];
    a[0] = 1.0;
    let mut reflection = [0.0f64; ORDER];
    let mut error = r[0];
    for m in 1..=ORDER {
        let mut acc = r[m];
        for j in 1..m {
            acc += a[j] * r[m - j];
        }
        let k = -acc / error;
        reflection[m - 1] = k;
        let previous = a;
        for j in 1..m {
            a[j] = previous[j] + k * previous[m - j];
        }
        a[m] = k;
        error *= 1.0 - k * k;
        if error <= 1e-30 {
            return None;
        }
    }

    let mut coeffs = [0i8; ORDER];
    for (slot, &k) in coeffs.iter_mut().zip(reflection.iter()) {
        *slot = (k * 8.0).round().clamp(-7.0, 7.0) as i8;
    }
    // Prediction gain from the quantized reflection coefficients.
    let mut gain_energy = r[0];
    for &q in &coeffs {
        let k = f64::from(q) / 8.0;
        gain_energy *= 1.0 - k * k;
    }
    if gain_energy <= 0.0 {
        return None;
    }
    let gain_db = 10.0 * (r[0] / gain_energy).log10();
    if gain_db < MIN_GAIN_DB {
        return None;
    }
    let tns = Tns { coeffs };
    apply_analysis(spectrum, edges, &tns);
    Some(tns)
}

/// FIR analysis filter, applied in place to the TNS range.
pub fn apply_analysis(spectrum: &mut [f64], edges: &[usize], tns: &Tns) {
    let Some((start, end)) = range(edges) else {
        return;
    };
    let a = lpc(&tns.coeffs);
    let mut history = [0.0f64; ORDER];
    for slot in &mut spectrum[start..end] {
        let x = *slot;
        let mut y = x;
        for i in 1..=ORDER {
            y += a[i] * history[i - 1];
        }
        for i in (1..ORDER).rev() {
            history[i] = history[i - 1];
        }
        history[0] = x;
        *slot = y;
    }
}

/// All-pole synthesis filter, applied in place to the TNS range.
pub fn apply_synthesis(spectrum: &mut [f64], edges: &[usize], tns: &Tns) {
    let Some((start, end)) = range(edges) else {
        return;
    };
    let a = lpc(&tns.coeffs);
    let mut history = [0.0f64; ORDER];
    for slot in &mut spectrum[start..end] {
        let y = *slot;
        let mut x = y;
        for i in 1..=ORDER {
            x -= a[i] * history[i - 1];
        }
        for i in (1..ORDER).rev() {
            history[i] = history[i - 1];
        }
        history[0] = x;
        *slot = x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: [usize; 50] = [
        0, 3, 5, 8, 10, 12, 15, 17, 20, 23, 25, 28, 31, 34, 37, 40, 44, 47, 51, 55, 60, 64, 69, 75,
        80, 87, 94, 101, 110, 119, 130, 141, 154, 168, 183, 200, 219, 238, 260, 283, 308, 336, 367,
        403, 445, 496, 562, 652, 788, 1024,
    ];

    fn make_spectrum() -> Vec<f64> {
        let mut spectrum = vec![0.0f64; 1024];
        let mut state = 0x1234_5678u64;
        for (k, slot) in spectrum.iter_mut().enumerate() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 10.0;
            // Strongly correlated high band so TNS has something to predict.
            let high = (k as f64 * 0.09).sin() * 500.0;
            *slot = if k >= EDGES[START_BAND] {
                high + noise
            } else {
                noise
            };
        }
        spectrum
    }

    #[test]
    fn analysis_synthesis_round_trip_without_quantization_error() {
        let original = make_spectrum();
        let mut filtered = original.clone();
        let tns = analyze(&mut filtered, &EDGES).expect("TNS should be enabled");
        let mut restored = filtered.clone();
        apply_synthesis(&mut restored, &EDGES, &tns);
        for (a, b) in original.iter().zip(&restored) {
            assert!((a - b).abs() <= 1e-6, "a={a} b={b}");
        }
    }

    #[test]
    fn tns_codes_are_stable() {
        for code in -7..=7 {
            let tns = Tns::from_codes([code, code, code, code]);
            let a = lpc(&tns.coeffs);
            assert!(a.iter().all(|x| x.is_finite()));
        }
    }

    #[test]
    fn low_energy_signal_is_left_alone() {
        let mut spectrum = vec![0.0f64; 1024];
        assert!(analyze(&mut spectrum, &EDGES).is_none());
        assert!(spectrum.iter().all(|&x| x == 0.0));
    }
}
