//! Quantization and dequantization (§9).
//!
//! The step of band `b` is
//! `Delta = 2^((global_gain + scalefactor - 190) / 4)`, and the companding law
//! is a 3/4 power on the analysis side and 4/3 on the synthesis side.

/// Fractional powers of two used by [`step`].
const STEP_PHASE: [f64; 4] = [
    1.0,
    1.189_207_115_002_721,
    1.414_213_562_373_095_1,
    1.681_792_830_507_429,
];

/// Step size from the global gain and a band scalefactor.
#[inline(always)]
pub fn step(global_gain: u8, scalefactor: i32) -> f64 {
    let exponent = i32::from(global_gain) + scalefactor - 190;
    let integer = exponent.div_euclid(4);
    let phase = exponent.rem_euclid(4) as usize;
    // 2^integer for integer in [-64, 32].
    let power = f64::from_bits(((integer + 1023) as u64) << 52);
    power * STEP_PHASE[phase]
}

/// Quantize one MDCT coefficient with the 3/4-power companding law.
#[inline(always)]
pub fn quantize(x: f64, delta: f64) -> i32 {
    quantize_inv(x, 1.0 / delta)
}

/// Quantize with a precomputed reciprocal step.
#[inline(always)]
pub fn quantize_inv(x: f64, inv_delta: f64) -> i32 {
    // a^(3/4) = sqrt(a) * sqrt(sqrt(a)), much cheaper than powf.
    let a = x.abs() * inv_delta;
    let root = a.sqrt();
    let u = root * root.sqrt();
    let q = (u + 0.5).floor().min(i32::MAX as f64) as i32;
    if x.is_sign_negative() {
        -q
    } else {
        q
    }
}

/// Largest magnitude served by the `q^(4/3)` lookup table.
const POW43_LUT: usize = 4096;

fn pow43_lut() -> &'static [f64] {
    use std::sync::OnceLock;
    static LUT: OnceLock<Vec<f64>> = OnceLock::new();
    LUT.get_or_init(|| (0..POW43_LUT).map(|q| (q as f64).powf(4.0 / 3.0)).collect())
}

/// Dequantize one coefficient.
#[inline(always)]
pub fn dequantize(q: i32, delta: f64) -> f64 {
    // a^(4/3) = a * cbrt(a), with a table for the small magnitudes that
    // dominate real spectra.
    let magnitude = q.unsigned_abs() as usize;
    let value = if magnitude < POW43_LUT {
        pow43_lut()[magnitude]
    } else {
        (magnitude as f64).powf(4.0 / 3.0)
    };
    let a = value * delta;
    if q < 0 {
        -a
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_is_a_quarter_power_of_two() {
        assert!((step(190, 0) - 1.0).abs() < 1e-12);
        assert!((step(194, 0) - 2.0).abs() < 1e-12);
        assert!((step(186, 0) - 0.5).abs() < 1e-12);
        assert!((step(190, 4) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn quantize_dequantize_round_trip_is_close() {
        let delta = 0.25;
        for &x in &[-1234.5, -10.0, -1.0, -0.1, 0.0, 0.1, 1.0, 10.0, 1234.5] {
            let q = quantize(x, delta);
            let y = dequantize(q, delta);
            assert!(
                (x - y).abs() <= delta * (x.abs() / delta).powf(0.25) + 1e-9,
                "x={x} q={q} y={y}"
            );
        }
    }
}
