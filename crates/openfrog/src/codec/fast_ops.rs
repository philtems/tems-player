//! Explicit SIMD kernels for the hottest predictor loops.
//!
//! The reference decoder relies on SSE for the filter-1/filter-2 dot products,
//! weight updates and gain update.  Keeping those loops in explicit 4-lane
//! SSE2 operations avoids the scalar bounds-checked array accesses generated
//! for the safe fallback while preserving the exact per-lane multiply/add
//! order of the reference.  The pure lane-wise gain and stereo-weight loops
//! also have optional AVX2 kernels selected at runtime (or statically when
//! the crate is compiled with `target-cpu`/`target-feature`).
//!
//! Safe wrappers validate the slice lengths before entering the unsafe inner
//! kernels.  Non-x86 targets use scalar implementations.

#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::*;

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn avx2_enabled() -> bool {
    if cfg!(target_feature = "avx2") {
        return true;
    }
    use core::sync::atomic::{AtomicU8, Ordering};
    static CACHE: AtomicU8 = AtomicU8::new(0);
    let state = CACHE.load(Ordering::Relaxed);
    if state != 0 {
        return state == 2;
    }
    let available = std::arch::is_x86_feature_detected!("avx2");
    CACHE.store(if available { 2 } else { 1 }, Ordering::Relaxed);
    available
}

/// Filter-2 mono prediction dot product.
#[inline]
pub(crate) fn filter2_dot_single(
    iters: usize,
    history: &[f32],
    coeffs: &[f32],
) -> f64 {
    let needed = iters
        .checked_mul(8)
        .expect("filter2 dot-product iteration overflow");
    assert!(history.len() >= needed, "filter2 history slice too short");
    assert!(coeffs.len() >= needed, "filter2 coefficient slice too short");

    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: length assertions guarantee both slices contain the full
        // `iters * 8` prefix; the kernel only reads within it.
        unsafe {
            let acc = accumulate_f32_dot_phase_sse2(
                _mm_setzero_ps(),
                history.as_ptr(),
                coeffs.as_ptr(),
                iters,
            );
            finish_f32_dot_sse2(acc)
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut acc = [0.0f32; 4];
        accumulate_f32_dot_scalar(&mut acc, history, coeffs, iters);
        finish_f32_dot_scalar(acc)
    }
}

/// Filter-2 stereo prediction dot product.
#[inline]
pub(crate) fn filter2_dot_stereo(
    iters1: usize,
    history1: &[f32],
    iters2: usize,
    history2: &[f32],
    coeffs1: &[f32],
    coeffs2: &[f32],
) -> f64 {
    let needed1 = iters1
        .checked_mul(8)
        .expect("filter2 stereo dot-product iteration overflow");
    let needed2 = iters2
        .checked_mul(8)
        .expect("filter2 stereo dot-product iteration overflow");
    assert!(history1.len() >= needed1, "filter2 stereo history1 too short");
    assert!(coeffs1.len() >= needed1, "filter2 stereo coefficients1 too short");
    assert!(history2.len() >= needed2, "filter2 stereo history2 too short");
    assert!(coeffs2.len() >= needed2, "filter2 stereo coefficients2 too short");

    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: length assertions guarantee both phases stay in bounds.
        unsafe {
            let acc1 = accumulate_f32_dot_phase_sse2(
                _mm_setzero_ps(),
                history1.as_ptr(),
                coeffs1.as_ptr(),
                iters1,
            );
            let acc = accumulate_f32_dot_phase_sse2(
                acc1,
                history2.as_ptr(),
                coeffs2.as_ptr(),
                iters2,
            );
            finish_f32_dot_sse2(acc)
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut acc = [0.0f32; 4];
        accumulate_f32_dot_scalar(&mut acc, history1, coeffs1, iters1);
        accumulate_f32_dot_scalar(&mut acc, history2, coeffs2, iters2);
        finish_f32_dot_scalar(acc)
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn accumulate_f32_dot_phase_sse2(
    mut a: __m128,
    history: *const f32,
    coeffs: *const f32,
    iters: usize,
) -> __m128 {
    let mut hp = history;
    let mut cp = coeffs;
    for _ in 0..iters {
        let h0 = unsafe { _mm_loadu_ps(hp) };
        let h1 = unsafe { _mm_loadu_ps(hp.add(4)) };
        let c0 = unsafe { _mm_loadu_ps(cp) };
        let c1 = unsafe { _mm_loadu_ps(cp.add(4)) };
        // Preserve the reference order: acc + h0*c0, then + h1*c1.
        let p0 = unsafe { _mm_mul_ps(h0, c0) };
        let p1 = unsafe { _mm_mul_ps(h1, c1) };
        let sum0 = unsafe { _mm_add_ps(a, p0) };
        a = unsafe { _mm_add_ps(sum0, p1) };
        hp = unsafe { hp.add(8) };
        cp = unsafe { cp.add(8) };
    }
    a
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn finish_f32_dot_sse2(acc: __m128) -> f64 {
    let lo = unsafe { _mm_cvtps_pd(acc) };
    let hi = unsafe { _mm_cvtps_pd(_mm_movehl_ps(acc, acc)) };
    let lo_swap = unsafe { _mm_shuffle_pd(lo, lo, 1) };
    let hi_swap = unsafe { _mm_shuffle_pd(hi, hi, 1) };
    let p0 = unsafe { _mm_add_sd(lo, lo_swap) };
    let p1 = unsafe { _mm_add_sd(hi, hi_swap) };
    let total = unsafe { _mm_add_sd(p0, p1) };
    unsafe { _mm_cvtsd_f64(total) }
}

#[cfg(not(target_arch = "x86_64"))]
fn accumulate_f32_dot_scalar(
    acc: &mut [f32; 4],
    history: &[f32],
    coeffs: &[f32],
    iters: usize,
) {
    for j in 0..iters {
        let base = j * 8;
        for lane in 0..4 {
            acc[lane] = (acc[lane] + history[base + lane] * coeffs[base + lane])
                + history[base + 4 + lane] * coeffs[base + 4 + lane];
        }
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn finish_f32_dot_scalar(acc: [f32; 4]) -> f64 {
    let p0 = acc[0] as f64 + acc[1] as f64;
    let p1 = acc[2] as f64 + acc[3] as f64;
    p0 + p1
}

/// Apply `buffer[i] += history[i] * gain` for `iters * 8` floats.
#[inline]
pub(crate) fn apply_gain(buffer: &mut [f32], history: &[f32], gain: f32, iters: usize) {
    let needed = iters
        .checked_mul(8)
        .expect("filter2 gain iteration overflow");
    assert!(buffer.len() >= needed, "filter2 coefficient slice too short");
    assert!(history.len() >= needed, "filter2 history slice too short");

    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: the length assertions above guarantee that both slices
        // contain at least `iters * 8` initialized `f32` values.
        if avx2_enabled() {
            unsafe {
                apply_gain_avx2(buffer.as_mut_ptr(), history.as_ptr(), gain, iters);
            }
        } else {
            unsafe {
                apply_gain_sse2(buffer.as_mut_ptr(), history.as_ptr(), gain, iters);
            }
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        for j in 0..iters {
            let base = j * 8;
            for lane in 0..4 {
                buffer[base + lane] = history[base + lane] * gain + buffer[base + lane];
                buffer[base + 4 + lane] =
                    history[base + 4 + lane] * gain + buffer[base + 4 + lane];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn apply_gain_sse2(
    buffer: *mut f32,
    history: *const f32,
    gain: f32,
    iters: usize,
) {
    let g = unsafe { _mm_set1_ps(gain) };
    let mut bp = buffer;
    let mut hp = history;
    for _ in 0..iters {
        let h0 = unsafe { _mm_loadu_ps(hp) };
        let h1 = unsafe { _mm_loadu_ps(hp.add(4)) };
        let b0 = unsafe { _mm_loadu_ps(bp) };
        let b1 = unsafe { _mm_loadu_ps(bp.add(4)) };
        let p0 = unsafe { _mm_mul_ps(h0, g) };
        let p1 = unsafe { _mm_mul_ps(h1, g) };
        let s0 = unsafe { _mm_add_ps(p0, b0) };
        let s1 = unsafe { _mm_add_ps(p1, b1) };
        unsafe { _mm_storeu_ps(bp, s0) };
        unsafe { _mm_storeu_ps(bp.add(4), s1) };
        bp = unsafe { bp.add(8) };
        hp = unsafe { hp.add(8) };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(unused_unsafe)]
#[inline]
unsafe fn apply_gain_avx2(
    buffer: *mut f32,
    history: *const f32,
    gain: f32,
    iters: usize,
) {
    let g = unsafe { _mm256_set1_ps(gain) };
    let mut bp = buffer;
    let mut hp = history;
    for _ in 0..iters {
        let h = unsafe { _mm256_loadu_ps(hp) };
        let b = unsafe { _mm256_loadu_ps(bp) };
        let p = unsafe { _mm256_mul_ps(h, g) };
        let sum = unsafe { _mm256_add_ps(p, b) };
        unsafe { _mm256_storeu_ps(bp, sum) };
        bp = unsafe { bp.add(8) };
        hp = unsafe { hp.add(8) };
    }
}

/// Filter-1 mono prediction dot product.
#[inline]
pub(crate) fn filter1_dot_single(
    iters: usize,
    history: &[f64],
    coeffs: &[f64],
) -> f64 {
    let needed = iters
        .checked_mul(4)
        .expect("filter1 dot-product iteration overflow");
    assert!(history.len() >= needed, "filter1 history slice too short");
    assert!(coeffs.len() >= needed, "filter1 coefficient slice too short");

    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: the length assertions guarantee the full prefix is readable.
        let mut acc = unsafe {
            filter1_dot_phase_sse2(_mm_setzero_pd(), history.as_ptr(), coeffs.as_ptr(), iters)
        };
        // SAFETY: local initialized vector.
        acc = unsafe { _mm_add_pd(acc, _mm_unpackhi_pd(acc, acc)) };
        let mut out = [0.0f64; 2];
        // SAFETY: `out` is large enough for one 128-bit store.
        unsafe { _mm_storeu_pd(out.as_mut_ptr(), acc) };
        out[0]
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut acc = [0.0f64; 2];
        let mut cursor = 0usize;
        accumulate_f64_phase_scalar(&mut acc, history, coeffs, &mut cursor, iters);
        acc[0] + acc[1]
    }
}

/// Filter-1 stereo dot product (both channels share the coefficient cursor).
#[inline]
pub(crate) fn filter1_dot_stereo(
    iters1: usize,
    history1: &[f64],
    iters2: usize,
    history2: &[f64],
    coeffs: &[f64],
) -> f64 {
    let needed1 = iters1
        .checked_mul(4)
        .expect("filter1 stereo dot-product iteration overflow");
    let needed2 = iters2
        .checked_mul(4)
        .expect("filter1 stereo dot-product iteration overflow");
    let total_coeffs = needed1
        .checked_add(needed2)
        .expect("filter1 stereo coefficient overflow");
    assert!(history1.len() >= needed1, "filter1 stereo history1 too short");
    assert!(history2.len() >= needed2, "filter1 stereo history2 too short");
    assert!(coeffs.len() >= total_coeffs, "filter1 stereo coefficients too short");

    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: length assertions guarantee both phases stay in bounds.
        let acc1 = unsafe {
            filter1_dot_phase_sse2(_mm_setzero_pd(), history1.as_ptr(), coeffs.as_ptr(), iters1)
        };
        // SAFETY: coefficients continue right after the first phase.
        let acc = unsafe {
            filter1_dot_phase_sse2(
                acc1,
                history2.as_ptr(),
                coeffs.as_ptr().add(needed1),
                iters2,
            )
        };
        // SAFETY: local initialized vector.
        let sum = unsafe { _mm_add_pd(acc, _mm_unpackhi_pd(acc, acc)) };
        let mut out = [0.0f64; 2];
        // SAFETY: `out` is large enough for one 128-bit store.
        unsafe { _mm_storeu_pd(out.as_mut_ptr(), sum) };
        out[0]
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut acc = [0.0f64; 2];
        let mut cursor = 0usize;
        accumulate_f64_phase_scalar(&mut acc, history1, coeffs, &mut cursor, iters1);
        accumulate_f64_phase_scalar(&mut acc, history2, coeffs, &mut cursor, iters2);
        acc[0] + acc[1]
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn accumulate_f64_phase_scalar(
    acc: &mut [f64; 2],
    history: &[f64],
    coeffs: &[f64],
    cursor: &mut usize,
    iters: usize,
) {
    for j in 0..iters {
        let base = j * 4;
        let c = *cursor;
        let p0 = history[base] * coeffs[c];
        let p1 = history[base + 1] * coeffs[c + 1];
        let p2 = history[base + 2] * coeffs[c + 2];
        let p3 = history[base + 3] * coeffs[c + 3];
        acc[0] = acc[0] + (p0 + p1);
        acc[1] = acc[1] + (p2 + p3);
        *cursor = c + 4;
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn filter1_dot_phase_sse2(
    mut acc: __m128d,
    history: *const f64,
    coeffs: *const f64,
    iters: usize,
) -> __m128d {
    let mut hp = history;
    let mut cp = coeffs;
    for _ in 0..iters {
        let h0 = unsafe { _mm_loadu_pd(hp) };
        let h1 = unsafe { _mm_loadu_pd(hp.add(2)) };
        let c0 = unsafe { _mm_loadu_pd(cp) };
        let c1 = unsafe { _mm_loadu_pd(cp.add(2)) };
        let prod0 = unsafe { _mm_mul_pd(h0, c0) };
        let prod1 = unsafe { _mm_mul_pd(h1, c1) };
        let lo = unsafe { _mm_unpacklo_pd(prod0, prod1) };
        let hi = unsafe { _mm_unpackhi_pd(prod0, prod1) };
        let sum = unsafe { _mm_add_pd(lo, hi) };
        acc = unsafe { _mm_add_pd(acc, sum) };
        hp = unsafe { hp.add(4) };
        cp = unsafe { cp.add(4) };
    }
    acc
}

/// Filter-1 coefficient update for one channel.
#[inline]
pub(crate) fn filter1_update_weights(
    iters: usize,
    weights: &mut [f64],
    coeffs: &[f64],
    alpha: f64,
) -> *mut f64 {
    let end = iters
        .checked_mul(2)
        .expect("filter1 weight update overflow");
    let needed = end + 1;
    assert!(weights.len() >= needed, "filter1 weight slice too short");
    assert!(coeffs.len() >= needed, "filter1 coefficient slice too short");

    let first = coeffs[0];
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: assertions guarantee both prefixes have `end + 1` entries.
        unsafe {
            let alpha_v = _mm_set1_pd(alpha);
            let first_v = _mm_set1_pd(first);
            let mut wp = weights.as_mut_ptr();
            let mut cp = coeffs.as_ptr();
            for _ in 0..iters {
                let w = _mm_loadu_pd(wp);
                let c = _mm_loadu_pd(cp);
                let updated = _mm_mul_pd(w, alpha_v);
                let prod = _mm_mul_pd(c, first_v);
                _mm_storeu_pd(wp, _mm_add_pd(updated, prod));
                wp = wp.add(2);
                cp = cp.add(2);
            }
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        for i in 0..iters {
            let base = i * 2;
            for lane in 0..2 {
                let idx = base + lane;
                let updated = weights[idx] * alpha;
                weights[idx] = updated + coeffs[idx] * first;
            }
        }
    }
    let tail = weights[end] * alpha;
    weights[end] = tail + coeffs[end] * first;
    &mut weights[end] as *mut f64
}

/// Update one channel's stereo filter-1 weights and return the final slot.
///
/// `ring_p` starts at the primary channel history pointer (newest sample at
/// index 0); `ring_s` starts at the secondary channel history pointer.
#[inline(always)]
pub(crate) fn update_stereo_weights(
    weights: &mut [f64],
    ring_p: &[f64],
    ring_s: &[f64],
    t1: usize,
    t2: usize,
    newest0: f64,
    newest1: f64,
    alpha: f64,
) -> usize {
    let slot_end = t1
        .checked_add(t2)
        .and_then(|v| v.checked_mul(4))
        .expect("stereo weight update overflow");
    let needed_weights = slot_end + 1;
    let needed_p = t1
        .checked_mul(2)
        .and_then(|v| v.checked_add(1))
        .expect("stereo primary history overflow");
    let needed_s = t2
        .checked_mul(2)
        .expect("stereo secondary history overflow");
    assert!(weights.len() >= needed_weights, "stereo weight slice too short");
    assert!(ring_p.len() >= needed_p, "stereo primary history too short");
    assert!(ring_s.len() >= needed_s, "stereo secondary history too short");

    #[cfg(target_arch = "x86_64")]
    {
        if avx2_enabled() {
            // SAFETY: length assertions guarantee every load/store stays in
            // the validated prefixes.
            return unsafe {
                update_stereo_weights_avx2(
                    weights.as_mut_ptr(),
                    ring_p.as_ptr(),
                    ring_s.as_ptr(),
                    t1,
                    t2,
                    newest0,
                    newest1,
                    alpha,
                )
            };
        }
    }

    let mut prev = newest0;
    let mut slot = 0usize;
    let newest = [newest0, newest1];
    for it in 0..t1 {
        let k = 1 + 2 * it;
        let v8 = ring_p[k];
        let next = ring_p[k + 1];
        update_weight_pair(&mut weights[slot..slot + 2], [prev, v8], newest, alpha);
        update_weight_pair(&mut weights[slot + 2..slot + 4], [v8, next], newest, alpha);
        prev = next;
        slot += 4;
    }
    for it in 0..t2 {
        let v12 = ring_s[2 * it];
        let next = ring_s[2 * it + 1];
        update_weight_pair(&mut weights[slot..slot + 2], [prev, v12], newest, alpha);
        update_weight_pair(&mut weights[slot + 2..slot + 4], [v12, next], newest, alpha);
        prev = next;
        slot += 4;
    }
    weights[slot] = (weights[slot] * alpha) + (prev * newest0);
    slot
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(unused_unsafe)]
#[inline]
unsafe fn update_stereo_weights_avx2(
    weights: *mut f64,
    ring_p: *const f64,
    ring_s: *const f64,
    t1: usize,
    t2: usize,
    newest0: f64,
    newest1: f64,
    alpha: f64,
) -> usize {
    let alpha_v = unsafe { _mm256_set1_pd(alpha) };
    let newest_v = unsafe { _mm256_set_pd(newest1, newest0, newest1, newest0) };
    let mut prev = newest0;
    let mut slot = 0usize;
    for it in 0..t1 {
        let k = 1 + 2 * it;
        let v8 = unsafe { *ring_p.add(k) };
        let next = unsafe { *ring_p.add(k + 1) };
        let pairs = unsafe { _mm256_set_pd(next, v8, v8, prev) };
        let wp = unsafe { weights.add(slot) };
        let w = unsafe { _mm256_loadu_pd(wp) };
        let updated = unsafe { _mm256_mul_pd(w, alpha_v) };
        let prod = unsafe { _mm256_mul_pd(pairs, newest_v) };
        unsafe { _mm256_storeu_pd(wp, _mm256_add_pd(updated, prod)) };
        prev = next;
        slot += 4;
    }
    for it in 0..t2 {
        let v12 = unsafe { *ring_s.add(2 * it) };
        let next = unsafe { *ring_s.add(2 * it + 1) };
        let pairs = unsafe { _mm256_set_pd(next, v12, v12, prev) };
        let wp = unsafe { weights.add(slot) };
        let w = unsafe { _mm256_loadu_pd(wp) };
        let updated = unsafe { _mm256_mul_pd(w, alpha_v) };
        let prod = unsafe { _mm256_mul_pd(pairs, newest_v) };
        unsafe { _mm256_storeu_pd(wp, _mm256_add_pd(updated, prod)) };
        prev = next;
        slot += 4;
    }
    let tail = unsafe { weights.add(slot) };
    unsafe {
        *tail = (*tail * alpha) + (prev * newest0);
    }
    slot
}

/// Update one pair of stereo weights with the exact scalar per-lane order.
#[inline]
pub(crate) fn update_weight_pair(
    weights: &mut [f64],
    pair: [f64; 2],
    newest: [f64; 2],
    alpha: f64,
) {
    debug_assert!(weights.len() >= 2);
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `weights` has at least two f64 elements; all loads/stores
        // stay inside the supplied pair.
        unsafe {
            let w = _mm_loadu_pd(weights.as_ptr());
            let v = _mm_set_pd(pair[1], pair[0]);
            let n = _mm_set_pd(newest[1], newest[0]);
            let updated = _mm_mul_pd(w, _mm_set1_pd(alpha));
            let prod = _mm_mul_pd(v, n);
            _mm_storeu_pd(weights.as_mut_ptr(), _mm_add_pd(updated, prod));
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        weights[0] = (weights[0] * alpha) + (pair[0] * newest[0]);
        weights[1] = (weights[1] * alpha) + (pair[1] * newest[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter2_dot_matches_scalar_lane_order() {
        let history: Vec<f32> = (1..=16).map(|v| v as f32 * 0.25).collect();
        let coeffs: Vec<f32> = (1..=16).map(|v| (17 - v) as f32 * 0.125).collect();
        let got = filter2_dot_single(2, &history, &coeffs);
        let mut acc = [0.0f32; 4];
        for j in 0..2 {
            let base = j * 8;
            for lane in 0..4 {
                acc[lane] = (acc[lane]
                    + history[base + lane] * coeffs[base + lane])
                    + history[base + 4 + lane] * coeffs[base + 4 + lane];
            }
        }
        let p0 = acc[0] as f64 + acc[1] as f64;
        let p1 = acc[2] as f64 + acc[3] as f64;
        assert_eq!(got, p0 + p1);
    }

    #[test]
    fn apply_gain_matches_scalar_formula() {
        let history: Vec<f32> = (1..=16).map(|v| v as f32 * 0.125).collect();
        let initial: Vec<f32> = (1..=16).map(|v| v as f32 * -0.5).collect();
        let mut buffer = initial.clone();
        apply_gain(&mut buffer, &history, 0.75, 2);
        for i in 0..16 {
            assert_eq!(buffer[i], history[i] * 0.75 + initial[i]);
        }
    }

    #[test]
    fn filter1_dot_matches_scalar_formula() {
        let history: Vec<f64> = (1..=16).map(|v| v as f64 * 0.25).collect();
        let coeffs: Vec<f64> = (1..=16).map(|v| (17 - v) as f64 * 0.125).collect();
        let got = filter1_dot_single(4, &history, &coeffs);
        let mut acc0 = 0.0f64;
        let mut acc1 = 0.0f64;
        for j in 0..4 {
            let base = j * 4;
            acc0 += history[base] * coeffs[base] + history[base + 1] * coeffs[base + 1];
            acc1 += history[base + 2] * coeffs[base + 2]
                + history[base + 3] * coeffs[base + 3];
        }
        assert_eq!(got, acc0 + acc1);
    }

    #[test]
    fn stereo_weights_match_scalar_formula() {
        let alpha = 0.75f64;
        let newest0 = 1.25f64;
        let newest1 = -0.5f64;
        let ring_p = [newest0, 0.5, -0.25, 0.125, 2.0];
        let ring_s = [newest1, 0.75];
        let initial: Vec<f64> = (0..13).map(|i| i as f64 * 0.25 - 1.0).collect();
        let mut weights = initial.clone();
        let slot = update_stereo_weights(
            &mut weights, &ring_p, &ring_s, 2, 1, newest0, newest1, alpha,
        );
        assert_eq!(slot, 12);

        let mut expected = initial;
        let mut prev = newest0;
        let newest = [newest0, newest1];
        let update_pair = |slot: usize, pair: [f64; 2], exp: &mut Vec<f64>| {
            for lane in 0..2 {
                exp[slot + lane] =
                    (exp[slot + lane] * alpha) + (pair[lane] * newest[lane]);
            }
        };
        for it in 0..2 {
            let k = 1 + 2 * it;
            let v8 = ring_p[k];
            let next = ring_p[k + 1];
            let dst = it * 4;
            update_pair(dst, [prev, v8], &mut expected);
            update_pair(dst + 2, [v8, next], &mut expected);
            prev = next;
        }
        let s0 = ring_s[0];
        let s1 = ring_s[1];
        update_pair(8, [prev, s0], &mut expected);
        update_pair(10, [s0, s1], &mut expected);
        prev = s1;
        expected[12] = (expected[12] * alpha) + (prev * newest0);
        assert_eq!(weights, expected);
    }

    #[test]
    fn filter1_weights_match_scalar_formula() {
        let coeffs: Vec<f64> = (1..=9).map(|v| v as f64 * 0.5).collect();
        let mut weights: Vec<f64> = (1..=9).map(|v| v as f64).collect();
        let expected: Vec<f64> = weights
            .iter()
            .zip(coeffs.iter())
            .map(|(&w, &c)| (w * 0.75) + (c * coeffs[0]))
            .collect();
        filter1_update_weights(4, &mut weights, &coeffs, 0.75);
        assert_eq!(weights, expected);
    }

}
