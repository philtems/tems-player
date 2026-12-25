//! PVQ-style joint coding of the already-quantized coefficient vectors.
//!
//! A band produces an integer vector `q` whose L1 norm is `K`. Instead of
//! coding each coefficient separately, we code the weak composition of the
//! magnitudes (`C(n+K-1, K)` possibilities) plus one sign per non-zero
//! coefficient. This is the combinatorial core of PVQ, used as an entropy
//! coder: the decoder reconstructs the exact same `q`.

/// One encoded band vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PvqCode {
    /// L1 norm of the vector.
    pub k: u32,
    /// Rank of the magnitude composition.
    pub index: u128,
    /// Number of bits needed for `index` (`ceil(log2(codespace))`).
    pub bits: u32,
    /// Number of non-zero coefficients (one sign each).
    pub nonzero: u32,
    /// Number of possible magnitude compositions.
    pub codespace: u128,
}

/// `n` choose `k` in `u128`, or `None` on overflow.
pub fn binomial(n: u32, k: u32) -> Option<u128> {
    if k > n {
        return Some(0);
    }
    let k = k.min(n - k);
    let mut result = 1u128;
    for i in 1..=k {
        result = result.checked_mul(u128::from(n - k + i))?;
        result /= u128::from(i);
    }
    Some(result)
}

#[inline]
fn ceil_log2(value: u128) -> u32 {
    if value <= 1 {
        0
    } else {
        128 - (value - 1).leading_zeros()
    }
}

/// Encode one integer vector. Returns `None` for an all-zero vector or when
/// the combinatorial code space does not fit in `u128`.
pub fn encode(vector: &[i32]) -> Option<PvqCode> {
    let n = vector.len();
    if n == 0 {
        return None;
    }
    let mut k = 0u32;
    let mut nonzero = 0u32;
    let mut positions: Vec<u32> = Vec::new();
    for (i, &q) in vector.iter().enumerate() {
        let magnitude = q.unsigned_abs();
        if magnitude == 0 {
            continue;
        }
        nonzero += 1;
        k = k.checked_add(magnitude)?;
        for _ in 0..magnitude {
            positions.push(i as u32);
        }
    }
    if k == 0 {
        return None;
    }
    let codespace = binomial(n as u32 + k - 1, k)?;
    let mut index = 0u128;
    for (i, &position) in positions.iter().enumerate() {
        let combination = position + i as u32;
        let term = binomial(combination, i as u32 + 1)?;
        index = index.checked_add(term)?;
    }
    if index >= codespace {
        return None;
    }
    Some(PvqCode {
        k,
        index,
        bits: ceil_log2(codespace),
        nonzero,
        codespace,
    })
}

/// Decode the magnitude composition of one vector.
pub fn unrank(n: usize, k: u32, index: u128) -> Option<Vec<u32>> {
    if n == 0 || k == 0 {
        return None;
    }
    let big_n = n as u32 + k - 1;
    let codespace = binomial(big_n, k)?;
    if index >= codespace {
        return None;
    }
    let mut rank = index;
    let mut combination = vec![0u32; k as usize];
    for i in (0..k as usize).rev() {
        let choose = i as u32 + 1;
        let mut lo = i as u32;
        let mut hi = big_n - 1;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            match binomial(mid, choose) {
                Some(value) if value <= rank => lo = mid,
                _ => hi = mid - 1,
            }
        }
        combination[i] = lo;
        rank -= binomial(lo, choose)?;
    }
    let mut magnitudes = vec![0u32; n];
    for (i, &value) in combination.iter().enumerate() {
        let position = value.checked_sub(i as u32)? as usize;
        if position >= n {
            return None;
        }
        magnitudes[position] += 1;
    }
    Some(magnitudes)
}

/// Apply one sign per non-zero magnitude, in increasing frequency order.
pub fn apply_signs(magnitudes: &[u32], signs: &[bool]) -> Option<Vec<i32>> {
    let mut sign_iter = signs.iter();
    let mut out = Vec::with_capacity(magnitudes.len());
    for &magnitude in magnitudes {
        if magnitude == 0 {
            out.push(0);
        } else {
            let negative = *sign_iter.next()?;
            out.push(if negative {
                -(magnitude as i32)
            } else {
                magnitude as i32
            });
        }
    }
    if sign_iter.next().is_some() {
        return None;
    }
    Some(out)
}

/// Quantize a real vector to a PVQ shape with `k` pulses.
///
/// The magnitudes are allocated by the largest-remainder method on the
/// L1-normalized shape, then the signs of `x` are applied. The returned
/// vector has L1 norm exactly `k` and can be passed to [`encode`].
pub fn quantize_shape(x: &[f64], k: u32) -> Option<Vec<i32>> {
    if x.is_empty() || k == 0 {
        return None;
    }
    let norm2 = x.iter().map(|&value| value * value).sum::<f64>().sqrt();
    if !norm2.is_finite() || norm2 <= 0.0 {
        return None;
    }
    let abs: Vec<f64> = x.iter().map(|&value| (value / norm2).abs()).collect();
    let l1: f64 = abs.iter().sum();
    if !l1.is_finite() || l1 <= 0.0 {
        return None;
    }
    let mut q: Vec<i32> = Vec::with_capacity(x.len());
    let mut frac: Vec<(f64, f64, usize)> = Vec::with_capacity(x.len());
    let mut sum = 0u32;
    for (i, &value) in abs.iter().enumerate() {
        let ideal = k as f64 * value / l1;
        let base = ideal.floor().max(0.0) as u32;
        q.push(base as i32);
        sum += base;
        frac.push((ideal - base as f64, value, i));
    }
    frac.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut slot = 0usize;
    while sum < k {
        let index = frac[slot % frac.len()].2;
        q[index] += 1;
        sum += 1;
        slot += 1;
    }
    for (i, &value) in x.iter().enumerate() {
        if value.is_sign_negative() {
            q[i] = -q[i];
        }
    }
    Some(q)
}

/// Quantize a real vector with a greedy correlation search, following the
/// same idea as CELT's `alg_quant`. This is slower than
/// [`quantize_shape`] but usually gives a better shape for the same `k`.
pub fn quantize_shape_greedy(x: &[f64], k: u32) -> Option<Vec<i32>> {
    let n = x.len();
    if n == 0 || k == 0 {
        return None;
    }
    let a: Vec<f64> = x.iter().map(|value| value.abs()).collect();
    let signs: Vec<f64> = x
        .iter()
        .map(|value| if value.is_sign_negative() { -1.0 } else { 1.0 })
        .collect();
    let sum: f64 = a.iter().sum();
    if !sum.is_finite() || sum <= 0.0 {
        return None;
    }
    let mut iy = vec![0i32; n];
    let mut y = vec![0.0f64; n];
    let mut pulses_left = k as i32;
    let mut yy = 0.0f64;
    let mut xy = 0.0f64;
    if k as usize > n / 2 {
        let rcp = (k as f64 - 1.0) / sum;
        for j in 0..n {
            let pulse = (rcp * a[j]).floor() as i32;
            iy[j] = pulse;
            y[j] = f64::from(pulse);
            yy += y[j] * y[j];
            xy += a[j] * y[j];
            y[j] *= 2.0;
            pulses_left -= pulse;
        }
    }
    if pulses_left > n as i32 + 3 {
        let extra = f64::from(pulses_left);
        yy += extra * extra + extra * y[0];
        iy[0] += pulses_left;
        pulses_left = 0;
    }
    for _ in 0..pulses_left.max(0) {
        let mut best_id = 0usize;
        let mut best_num = -f64::INFINITY;
        let mut best_den = 0.0f64;
        yy += 1.0;
        for j in 0..n {
            let rxy = xy + a[j];
            let ryy = yy + y[j];
            let num = rxy * rxy;
            if best_den * num > ryy * best_num {
                best_den = ryy;
                best_num = num;
                best_id = j;
            }
        }
        xy += a[best_id];
        yy += y[best_id];
        y[best_id] += 2.0;
        iy[best_id] += 1;
    }
    // Guard against arithmetic edge cases; the search should already have
    // spent exactly k pulses.
    let total: u32 = iy.iter().map(|value| value.unsigned_abs()).sum();
    if total != k {
        // Fall back to the deterministic largest-remainder allocation.
        return quantize_shape(x, k);
    }
    for (pulse, &sign) in iy.iter_mut().zip(&signs) {
        if sign < 0.0 {
            *pulse = -*pulse;
        }
    }
    Some(iy)
}

/// Least-squares gain for a shape `q`, i.e. `dot(x, q) / ||q||_2`.
pub fn optimal_gain(x: &[f64], q: &[i32]) -> Option<f64> {
    if x.len() != q.len() {
        return None;
    }
    let mut dot = 0.0;
    let mut norm2 = 0.0;
    for (&value, &pulse) in x.iter().zip(q) {
        dot += value * f64::from(pulse);
        norm2 += f64::from(pulse) * f64::from(pulse);
    }
    if norm2 <= 0.0 {
        return None;
    }
    Some(dot / norm2.sqrt())
}

/// Reconstruct `gain * q / ||q||_2`.
pub fn reconstruct(q: &[i32], gain: f64) -> Vec<f64> {
    let norm2 = q
        .iter()
        .map(|&value| f64::from(value) * f64::from(value))
        .sum::<f64>();
    if norm2 <= 0.0 {
        return vec![0.0; q.len()];
    }
    let scale = gain / norm2.sqrt();
    q.iter().map(|&value| f64::from(value) * scale).collect()
}

/// Quantize a positive gain on a log2 grid (`bits_per_octave = 4` is a
/// quarter-step grid).
pub fn quantize_gain(gain: f64, bits_per_octave: u32) -> f64 {
    if !gain.is_finite() || gain <= 0.0 || bits_per_octave == 0 {
        return 0.0;
    }
    let scale = f64::from(bits_per_octave);
    let exponent = (gain.log2() * scale).round();
    2f64.powf(exponent / scale)
}

/// Decode one vector. `signs` holds one sign per non-zero coefficient, in
/// increasing frequency order (`true` = negative).
pub fn decode(n: usize, k: u32, index: u128, signs: &[bool]) -> Option<Vec<i32>> {
    let magnitudes = unrank(n, k, index)?;
    apply_signs(&magnitudes, signs)
}

/// Number of bits needed to transmit an index in `0..codespace`.
pub fn bits_for_codespace(codespace: u128) -> u32 {
    ceil_log2(codespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compositions(total: u32, parts: usize, prefix: &mut Vec<u32>, out: &mut Vec<Vec<u32>>) {
        if parts == 1 {
            let mut value = prefix.clone();
            value.push(total);
            out.push(value);
            return;
        }
        for value in 0..=total {
            prefix.push(value);
            compositions(total - value, parts - 1, prefix, out);
            prefix.pop();
        }
    }

    #[test]
    fn binomial_matches_small_values() {
        assert_eq!(binomial(5, 2), Some(10));
        assert_eq!(binomial(10, 0), Some(1));
        assert_eq!(binomial(10, 10), Some(1));
        assert_eq!(binomial(2, 5), Some(0));
    }

    #[test]
    fn round_trip_all_small_vectors() {
        for n in 1..=5 {
            for k in 1..=5 {
                let mut parts = Vec::new();
                for total in 1..=k {
                    let mut prefix = Vec::new();
                    let mut compositions_out = Vec::new();
                    compositions(total, n, &mut prefix, &mut compositions_out);
                    parts.extend(compositions_out);
                }
                for magnitudes in &parts {
                    let nonzero = magnitudes.iter().filter(|&&v| v > 0).count();
                    for sign_mask in 0..(1u32 << nonzero) {
                        let mut vector = Vec::with_capacity(n);
                        let mut sign_bit = 0;
                        for &magnitude in magnitudes {
                            if magnitude == 0 {
                                vector.push(0);
                            } else {
                                let negative = sign_mask & (1 << sign_bit) != 0;
                                vector.push(if negative {
                                    -(magnitude as i32)
                                } else {
                                    magnitude as i32
                                });
                                sign_bit += 1;
                            }
                        }
                        let code = encode(&vector).expect("PVQ code");
                        let signs: Vec<bool> =
                            vector.iter().filter(|&&q| q != 0).map(|q| *q < 0).collect();
                        let decoded = decode(n, code.k, code.index, &signs).expect("PVQ decode");
                        assert_eq!(decoded, vector, "n={n} k={k}");
                    }
                }
            }
        }
    }

    #[test]
    fn quantize_shape_has_exact_l1_norm_and_signs() {
        let x = [1.0, -2.0, 0.0, 3.0, -0.5];
        let q = quantize_shape(&x, 7).expect("shape");
        assert_eq!(q.iter().map(|value| value.unsigned_abs()).sum::<u32>(), 7);
        assert!(q[1] <= 0 && q[3] >= 0);
        let gain = optimal_gain(&x, &q).expect("gain");
        assert!(gain > 0.0);
        let y = reconstruct(&q, gain);
        assert_eq!(y.len(), x.len());
        assert!(y.iter().zip(&x).all(|(&a, &b)| (a - b).abs() < 3.0));
    }

    #[test]
    fn greedy_shape_has_exact_norm_and_beats_largest_remainder() {
        let x: Vec<f64> = (0..24)
            .map(|i| (i as f64 * 0.61).sin() * (1.0 + i as f64 / 8.0))
            .collect();
        for k in [2, 4, 8, 16] {
            let simple = quantize_shape(&x, k).expect("simple");
            let greedy = quantize_shape_greedy(&x, k).expect("greedy");
            assert_eq!(
                greedy.iter().map(|value| value.unsigned_abs()).sum::<u32>(),
                k
            );
            let error = |q: &[i32]| {
                let gain = optimal_gain(&x, q).expect("gain");
                let y = reconstruct(q, gain);
                x.iter()
                    .zip(&y)
                    .map(|(&a, &b)| (a - b) * (a - b))
                    .sum::<f64>()
            };
            assert!(error(&greedy) <= error(&simple) + 1e-9, "k={k}");
        }
    }

    #[test]
    fn more_pulses_reduce_shape_error() {
        let x: Vec<f64> = (0..32)
            .map(|i| (i as f64 * 0.37).sin() * (1.0 + i as f64 / 16.0))
            .collect();
        let mut previous = f64::INFINITY;
        for k in [2, 4, 8, 16, 32] {
            let q = quantize_shape(&x, k).expect("shape");
            let gain = optimal_gain(&x, &q).expect("gain");
            let y = reconstruct(&q, gain);
            let error: f64 = x.iter().zip(&y).map(|(&a, &b)| (a - b) * (a - b)).sum();
            assert!(error <= previous + 1e-9, "k={k} error={error}");
            previous = error;
        }
    }

    #[test]
    fn gain_grid_is_a_quarter_step() {
        let gain = 1000.0;
        let quantized = quantize_gain(gain, 4);
        assert!((quantized.log2() * 4.0).fract().abs() < 1e-9);
        assert!((quantized / gain - 1.0).abs() < 0.1);
    }

    #[test]
    fn rejects_out_of_range_index() {
        let code = encode(&[1, 0, 2]).expect("code");
        assert!(decode(3, code.k, code.codespace, &[false, false]).is_none());
    }
}
