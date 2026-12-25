//! Safe Rust implementations of predictor leaf operations.
//!
//! These routines replace raw-pointer loops from the mechanical decoder port.
//! The low-level `extern` entry points in `generated.rs` only validate the
//! pointer contract and build byte or scalar slices before calling this module.

#![forbid(unsafe_code)]

use core::ffi::c_int;
use core::mem::MaybeUninit;

use super::fast_ops;
use super::util::ofr_cvtsd2si32;

/// Number of four-tap iterations performed by the filter-1 SIMD dot loops.
///
/// The original loops are do-while loops that decrement the remaining sample
/// count by four and stop once it becomes non-positive, so they always run at
/// least once.
pub(crate) fn dot_iters(count: c_int) -> usize {
    if count <= 0 {
        1
    } else {
        ((count as i64 + 3) / 4) as usize
    }
}

/// Dot product used by the scalar filter-1 predictor (`sub_19480`).
///
/// `history[0]` pairs with the last coefficient in `coeffs`, matching the
/// backwards coefficient walk of the reference implementation.
pub(crate) fn dot_backward(history: &[f64], coeffs: &[f64]) -> f64 {
    let n = coeffs.len();
    debug_assert!(history.len() >= n);
    let mut result = 0.0f64;
    for (i, &h) in history.iter().take(n).enumerate() {
        result = result + coeffs[n - 1 - i] * h;
    }
    result
}

/// Integer-rounded variant of [`dot_backward`] (`sub_194D0`).
pub(crate) fn dot_backward_rounded(history: &[f64], coeffs: &[f64]) -> i64 {
    ofr_cvtsd2si32(dot_backward(history, coeffs)) as u32 as i64
}

/// Filter-1 mono prediction dot product (`sub_18CC0`).
pub(crate) fn filter1_dot_single(count: c_int, history: &[f64], coeffs: &[f64]) -> f64 {
    let iters = dot_iters(count);
    fast_ops::filter1_dot_single(iters, history, coeffs)
}

/// Filter-1 stereo prediction dot product (`sub_17120` / `sub_171C0`).
pub(crate) fn filter1_dot_stereo(
    count1: c_int,
    history1: &[f64],
    count2: c_int,
    history2: &[f64],
    coeffs: &[f64],
) -> f64 {
    let iters1 = dot_iters(count1);
    let iters2 = dot_iters(count2);
    fast_ops::filter1_dot_stereo(iters1, history1, iters2, history2, coeffs)
}

#[inline]
fn put_bytes(buf: &mut [MaybeUninit<u8>], off: usize, bytes: &[u8]) {
    for (dst, &src) in buf[off..off + bytes.len()].iter_mut().zip(bytes) {
        dst.write(src);
    }
}

#[inline]
fn put_i32(buf: &mut [MaybeUninit<u8>], off: usize, value: i32) {
    put_bytes(buf, off, &value.to_ne_bytes());
}

#[inline]
fn put_u32(buf: &mut [MaybeUninit<u8>], off: usize, value: u32) {
    put_bytes(buf, off, &value.to_ne_bytes());
}

#[inline]
fn put_i64(buf: &mut [MaybeUninit<u8>], off: usize, value: i64) {
    put_bytes(buf, off, &value.to_ne_bytes());
}

#[inline]
fn put_f64(buf: &mut [MaybeUninit<u8>], off: usize, value: f64) {
    put_bytes(buf, off, &value.to_ne_bytes());
}

/// Zero and initialise the 1768-byte predictor state block (`sub_19760`).
pub(crate) fn init_predictor_block(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: f64,
) {
    debug_assert_eq!(buf.len(), 1768);
    for b in buf.iter_mut() {
        b.write(0);
    }
    put_i32(buf, 8, a2);
    put_i32(buf, 12, a3);
    put_f64(buf, 24, a5);
    put_i32(buf, 4, a4);
    put_f64(buf, 616, 1.0);
}

/// Zero and initialise the mono filter-1 predictor state (`sub_18D90`).
pub(crate) fn init_filter1_mono(
    buf: &mut [MaybeUninit<u8>],
    p3: u32,
    p2: i32,
    alpha: f64,
) -> i64 {
    debug_assert_eq!(buf.len(), 273488);
    let base_addr = buf.as_mut_ptr() as usize as i64;
    let result = base_addr
        .wrapping_add(273464)
        .wrapping_sub((p3 as i64).wrapping_mul(8));
    for b in buf.iter_mut() {
        b.write(0);
    }
    put_i32(buf, 12, p2);
    put_u32(buf, 8, p3);
    put_f64(buf, 32, alpha);
    put_i64(buf, 24, result);
    put_f64(buf, 1088, 1.0);
    result
}

/// Zero and initialise the stereo filter-1 predictor state (`sub_18780`).
pub(crate) fn init_filter1_stereo(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: u32,
    a4: i32,
    a5: f64,
) -> i64 {
    debug_assert_eq!(buf.len(), 416880);
    let base_addr = buf.as_mut_ptr() as usize as i64;
    let shifted = base_addr.wrapping_sub((a3 as i64).wrapping_mul(8));
    let result = shifted.wrapping_add(416856);
    for b in buf.iter_mut() {
        b.write(0);
    }
    put_i32(buf, 16, a2);
    put_u32(buf, 20, a3);
    put_i32(buf, 28, a4);
    put_i32(buf, 24, (a2 as u32).wrapping_sub(a3) as i32);
    put_f64(buf, 56, a5);
    put_bytes(buf, 416864, &[0]);
    put_bytes(buf, 416865, &[0]);
    put_i64(buf, 40, shifted.wrapping_add(408664));
    put_i64(buf, 48, result);
    put_f64(buf, 4192, 1.0);
    put_f64(buf, 5216, 1.0);
    result
}

/// Configure the mono filter-2 predictor state (`sub_F1F0`).
pub(crate) fn config_f1f0(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 273544);
    let result = (32i32.wrapping_sub(a4)) as u32 as i64;
    put_i32(buf, 273516, a2);
    put_i32(buf, 273520, a3);
    put_u32(buf, 273524, result as u32);
    put_i64(buf, 273536, a5);
    result
}

/// Configure the stereo filter-2 predictor state (`sub_F230`).
pub(crate) fn config_f230(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i32,
    a6: i32,
    a7: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 416952);
    put_i32(buf, 416912, a2);
    put_i32(buf, 416916, a3);
    put_i32(buf, 416920, a4);
    put_i32(buf, 416924, a5);
    put_i32(buf, 416928, 32i32.wrapping_sub(a6));
    put_i64(buf, 416944, a7);
    a7
}

/// Configure the mono filter-2 stage state (`sub_F2E0`).
pub(crate) fn config_f2e0(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i32,
    a6: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 276140);
    let result = (32i32.wrapping_sub(a4)) as u32 as i64;
    put_i32(buf, 276108, a2);
    put_i32(buf, 276112, a3);
    put_u32(buf, 276116, result as u32);
    put_i64(buf, 276128, a6);
    put_i32(buf, 276136, a5);
    result
}

/// Configure the stereo filter-2 stage state (`sub_F3C0`).
pub(crate) fn config_f3c0(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i32,
    a6: i32,
    a7: u32,
    a8: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 422276);
    put_i32(buf, 422232, a2);
    put_i32(buf, 422236, a3);
    put_i32(buf, 422240, a4);
    put_i32(buf, 422244, a5);
    put_i32(buf, 422248, 32i32.wrapping_sub(a6));
    put_i64(buf, 422264, a8);
    put_u32(buf, 422272, a7);
    a7 as i64
}

/// Configure the mono filter-2 history state (`sub_F470`).
pub(crate) fn config_f470(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i32,
    a6: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 2636);
    let result = (32i32.wrapping_sub(a4)) as u32 as i64;
    put_i32(buf, 2600, a2);
    put_i32(buf, 2604, a3);
    put_u32(buf, 2608, result as u32);
    put_i64(buf, 2624, a6);
    put_i32(buf, 2632, a5);
    result
}

/// Configure the stereo filter-2 history state (`sub_F550`).
pub(crate) fn config_f550(
    buf: &mut [MaybeUninit<u8>],
    a2: i32,
    a3: i32,
    a4: i32,
    a5: i32,
    a6: i32,
    a7: u32,
    a8: i64,
) -> i64 {
    debug_assert_eq!(buf.len(), 5372);
    put_i32(buf, 5328, a2);
    put_i32(buf, 5332, a3);
    put_i32(buf, 5336, a4);
    put_i32(buf, 5340, a5);
    put_i32(buf, 5344, 32i32.wrapping_sub(a6));
    put_i64(buf, 5360, a8);
    put_u32(buf, 5368, a7);
    a7 as i64
}

/// Per-stage mono filter-2 state (40 bytes in the reference layout).
#[repr(C)]
pub(crate) struct Filter2StageMono {
    pub buffer: *mut f32,
    pub count: i32,
    pub energy: f64,
    pub weight: f64,
    pub reg: f64,
}

/// Per-stage stereo filter-2 state (48 bytes in the reference layout).
#[repr(C)]
pub(crate) struct Filter2StageStereo {
    pub buffer1: *mut f32,
    pub buffer2: *mut f32,
    pub count1: i32,
    pub count2: i32,
    pub energy: f64,
    pub weight: f64,
    pub reg: f64,
}

/// Number of four-lane iterations used by the filter-2 dot products and
/// adaptations (counter decremented by eight floats per iteration).
pub(crate) fn dot_iters_f32(count: i32) -> usize {
    if count <= 0 {
        1
    } else {
        ((count as i64 + 7) / 8) as usize
    }
}

/// Mono filter-2 prediction dot product (`sub_13C70`).
pub(crate) fn filter2_dot_single(
    count: i32,
    history: &[f32],
    coeffs: &[f32],
) -> f64 {
    let iters = dot_iters_f32(count);
    fast_ops::filter2_dot_single(iters, history, coeffs)
}

/// Stereo filter-2 prediction dot product (`sub_13D80`).
pub(crate) fn filter2_dot_stereo(
    count1: i32,
    history1: &[f32],
    count2: i32,
    history2: &[f32],
    coeffs1: &[f32],
    coeffs2: &[f32],
) -> f64 {
    let iters1 = dot_iters_f32(count1);
    let iters2 = dot_iters_f32(count2);
    fast_ops::filter2_dot_stereo(
        iters1, history1, iters2, history2, coeffs1, coeffs2,
    )
}

fn apply_gain(buffer: &mut [f32], history: &[f32], gain: f32, iters: usize) {
    fast_ops::apply_gain(buffer, history, gain, iters);
}

/// Mono filter-2 coefficient adaptation (`sub_13CD0`).
///
/// `history_prefix` contains one sentinel float followed by the `iters * 8`
/// history samples consumed by the reference loop.
#[inline]
pub(crate) fn filter2_update_mono(
    stage: &mut Filter2StageMono,
    buffer: &mut [f32],
    history_prefix: &[f32],
    feedback: f32,
) -> i64 {
    let count = stage.count;
    let iters = dot_iters_f32(count);
    debug_assert_eq!(buffer.len(), iters * 8);
    debug_assert_eq!(history_prefix.len(), 1 + iters * 8);
    let oldest = history_prefix[0] as f64;
    let newest = history_prefix[count.max(0) as usize] as f64;
    let scaled = feedback as f64 * stage.weight;
    let new_energy = (stage.energy - oldest * oldest) + newest * newest;
    stage.energy = new_energy;
    let gain = (scaled / (new_energy + stage.reg)) as f32;
    apply_gain(buffer, &history_prefix[1..], gain, iters);
    if count - (8 * iters as i32) == -4 {
        for value in &mut buffer[4..8] {
            *value = 0.0f32;
        }
    }
    let base = buffer.as_mut_ptr() as usize as i64;
    base.wrapping_add((buffer.len() as i64).wrapping_mul(4))
}

/// Stereo filter-2 coefficient adaptation (`sub_13E20`).
#[inline]
pub(crate) fn filter2_update_stereo(
    stage: &mut Filter2StageStereo,
    buffer1: &mut [f32],
    buffer2: &mut [f32],
    history1_prefix: &[f32],
    history2_prefix: &[f32],
    feedback: f32,
) -> i64 {
    let count1 = stage.count1;
    let count2 = stage.count2;
    let iters1 = dot_iters_f32(count1);
    let iters2 = dot_iters_f32(count2);
    debug_assert_eq!(buffer1.len(), iters1 * 8);
    debug_assert_eq!(buffer2.len(), iters2 * 8);
    debug_assert_eq!(history1_prefix.len(), 1 + iters1 * 8);
    debug_assert_eq!(history2_prefix.len(), 1 + iters2 * 8);
    let oldest1 = history1_prefix[0] as f64;
    let newest1 = history1_prefix[count1.max(0) as usize] as f64;
    let oldest2 = history2_prefix[0] as f64;
    let newest2 = history2_prefix[count2.max(0) as usize] as f64;
    let new_energy = (((stage.energy - oldest1 * oldest1) + newest1 * newest1)
        - oldest2 * oldest2)
        + newest2 * newest2;
    stage.energy = new_energy;
    let scaled = feedback as f64 * stage.weight;
    let gain = (scaled / (new_energy + stage.reg)) as f32;
    apply_gain(buffer1, &history1_prefix[1..], gain, iters1);
    apply_gain(buffer2, &history2_prefix[1..], gain, iters2);
    if count2 - (8 * iters2 as i32) == -4 {
        for i in 4..8 {
            buffer1[i] = 0.0f32;
            buffer2[i] = 0.0f32;
        }
    }
    let base2 = buffer2.as_mut_ptr() as usize as i64;
    base2.wrapping_add((buffer2.len() as i64).wrapping_mul(4))
}

/// Number of paired-double iterations used by the filter-1 weight update
/// (remaining count is decremented by two doubles per iteration).
pub(crate) fn dot_iters2(count: i32) -> usize {
    if count <= 0 {
        1
    } else {
        ((count as i64 + 1) / 2) as usize
    }
}

/// Filter-1 coefficient/weight adaptation (`sub_18D20`).
///
/// Updates `weights[0..2*iters]` in place from the paired coefficient array
/// and updates the trailing slot, returning a pointer to that trailing slot.
pub(crate) fn filter1_update_weights(
    count: i32,
    weights: &mut [f64],
    coeffs: &[f64],
    alpha: f64,
) -> *mut f64 {
    let iters = dot_iters2(count);
    fast_ops::filter1_update_weights(iters, weights, coeffs, alpha)
}

/// Strided small-system solve shared by `sub_19280` (stride 8) and
/// `sub_16F20` (stride 128).
fn solve_strided(
    matrix: &mut [f64],
    vector: &mut [f64],
    scale: &mut [f64],
    n: i32,
    stride: usize,
) -> i32 {
    if n < 1 {
        return 0;
    }
    let n = n as usize;
    let matrix_needed = (stride + 1)
        .checked_mul(n - 1)
        .and_then(|v| v.checked_add(1))
        .expect("predictor matrix size overflow");
    assert!(matrix.len() >= matrix_needed);
    assert!(vector.len() >= n);
    assert!(scale.len() >= n);
    let eps = 0.00000762939453125f64;

    let v4 = matrix[0];
    scale[0] = v4;
    if v4.abs() < eps {
        return 0;
    }
    matrix[0] = 1.0;
    if n > 1 {
        for k in 1..n {
            let row_off = stride * k;
            let (prev_rows, tail) = matrix.split_at_mut(row_off);
            let row_k = &mut tail[..=k];
            let (scale_prev, scale_rest) = scale.split_at_mut(k);

            let mut v9 = row_k[0];
            for i in 0..k {
                row_k[i] = v9 / scale_prev[i];
                if i + 1 == k {
                    break;
                }
                let mut next = row_k[i + 1];
                let row_i_off = stride * (i + 1);
                let row_i = &prev_rows[row_i_off..row_i_off + (i + 1)];
                for ((&a, &s), &b) in row_k[..=i]
                    .iter()
                    .zip(&scale_prev[..=i])
                    .zip(row_i.iter())
                {
                    next = next - ((a * s) * b);
                }
                v9 = next;
            }

            let mut diag_value = row_k[k];
            row_k[k] = 1.0;
            for (&val, &s) in row_k[..k].iter().zip(scale_prev[..k].iter()) {
                diag_value = diag_value - ((val * val) * s);
            }
            scale_rest[0] = diag_value;
            if diag_value.abs() < eps {
                return 0;
            }
        }

        for k in 1..n {
            let row_off = stride * k;
            let row = &matrix[row_off..row_off + k];
            let (prefix, rest) = vector.split_at_mut(k);
            let mut value = rest[0];
            for (&a, &b) in row.iter().zip(prefix.iter()) {
                value = value - a * b;
            }
            rest[0] = value;
        }
    }

    {
        let last = n - 1;
        vector[last] = vector[last] / scale[last];
    }
    if n >= 2 {
        for col in (0..n - 1).rev() {
            let (prefix, rest) = vector.split_at_mut(col + 1);
            let mut value = prefix[col] / scale[col];
            for (offset, &v) in rest.iter().enumerate() {
                let row = col + 1 + offset;
                let term = matrix[stride * row + col] * v;
                value = value - term;
            }
            prefix[col] = value;
        }
    }
    1
}

/// Small numerical solve used by the adaptive predictor (`sub_19280`).
pub(crate) fn solve_predictor_system(
    matrix: &mut [f64],
    vector: &mut [f64],
    scale: &mut [f64],
    n: i32,
) -> i32 {
    solve_strided(matrix, vector, scale, n, 8)
}

/// Wide (128-column) system solve used by the filter-1 resets (`sub_16F20`).
pub(crate) fn solve_wide_system(
    matrix: &mut [f64],
    vector: &mut [f64],
    scale: &mut [f64],
    n: i32,
) -> i32 {
    solve_strided(matrix, vector, scale, n, 128)
}

/// Integer-exponent power helper (`sub_16ED0`).
pub(crate) fn pow_u32(mut exp: u32, mut base: f64) -> f64 {
    let mut result = 1.0f64;
    while exp != 0 {
        if exp & 1 != 0 {
            result = result * base;
        }
        exp >>= 1;
        base = base * base;
    }
    result
}

/// 1768-byte adaptive predictor state used by `sub_197A0`/`sub_19520`.
#[repr(C)]
pub(crate) struct AdaptiveState {
    pub counter: u32,
    pub field4: i32,
    pub count: i32,
    pub field12: i32,
    pub field16: i32,
    pub pad20: i32,
    pub alpha: f64,
    pub weights: [f64; 64],
    pub autocorr: [f64; 9],
    pub vector: [f64; 8],
    pub scale: [f64; 8],
    pub reserved: [u8; 512],
    pub matrix: [f64; 64],
}

/// Reset/solve step for the adaptive predictor block (`sub_19520`).
pub(crate) fn adaptive_reset_or_solve(state: &mut AdaptiveState) {
    let v2 = state.autocorr[0];
    if v2 >= 0.5 {
        let count = state.count;
        if count > 0 {
            let n = count as usize;
            for row in 0..n {
                for col in 0..=row {
                    state.matrix[row * 8 + col] = state.weights[row * 8 + col];
                }
            }
            for j in 0..n {
                state.vector[j] = state.autocorr[j + 1];
            }
        }
        let ok = if count >= 1 {
            let n = count as usize;
            let len = 9 * (n - 1) + 1;
            let matrix = &mut state.matrix[..len];
            let vector = &mut state.vector[..n];
            let scale = &mut state.scale[..n];
            solve_predictor_system(matrix, vector, scale, count)
        } else {
            0
        };
        if ok != 0 {
            return;
        }
        let v11 = state.count;
        state.field16 = state.field16.wrapping_add(1);
        if v11 > 0 {
            let n = v11 as usize;
            for value in &mut state.vector[..n] {
                *value = 0.0;
            }
            let v13 = state.autocorr[0];
            let mut found = None;
            if v13 == state.autocorr[1] {
                found = Some(0usize);
            } else {
                let mut v15 = 1i32;
                loop {
                    v15 += 1;
                    if !(v15 <= v11) {
                        break;
                    }
                    if v13 == state.autocorr[v15 as usize] {
                        found = Some((v15 - 1) as usize);
                        break;
                    }
                }
            }
            if let Some(idx) = found {
                state.vector[idx] = 1.0;
                return;
            }
            state.vector[0] = 1.0;
            return;
        }
        state.vector[0] = 1.0;
        return;
    }

    if v2 == 0.0 || v2 >= 9.313225746154785e-10 {
        let v22 = state.count;
        state.vector[0] = 1.0;
        if v22 > 1 {
            for value in &mut state.vector[1..v22 as usize] {
                *value = 0.0;
            }
        }
        return;
    }

    let v16 = state.count;
    if v16 <= 0 {
        if v16 < 0 {
            state.vector[0] = 1.0;
            return;
        }
    } else {
        let n = v16 as usize;
        for row in 0..n {
            for col in 0..=row {
                state.weights[row * 8 + col] = 0.0;
            }
        }
    }
    let n = if v16 > 0 { v16 as usize } else { 0 };
    for value in &mut state.autocorr[..=n] {
        *value = 0.0;
    }
    state.vector[0] = 1.0;
    if v16 > 1 {
        for value in &mut state.vector[1..v16 as usize] {
            *value = 0.0;
        }
    }
}

/// Per-sample adaptive predictor update (`sub_197A0`).
///
/// `history` is a slice ending at the current sample (`history[count]`) and
/// extending backwards by `count` samples. It is unused when `count < 0`.
#[inline]
pub(crate) fn adaptive_update(state: &mut AdaptiveState, history: &[f64]) -> i64 {
    let count = state.count;
    let v4 = state.counter.wrapping_add(1);
    state.counter = v4;

    if count >= 0 {
        let n = count as usize;
        assert!(n <= 8, "invalid adaptive predictor order");
        assert!(history.len() >= n + 1, "adaptive history slice too short");
        let mut reversed = [0.0f64; 9];
        for (k, value) in reversed[..=n].iter_mut().enumerate() {
            *value = history[n - k];
        }
        let alpha = state.alpha;
        if count > 0 {
            for j in 0..n {
                let constant = reversed[j + 1];
                let row = &mut state.weights[j * 8..=j * 8 + j];
                for (weight, &v11) in row.iter_mut().zip(&reversed[1..=j + 1]) {
                    *weight = (*weight * alpha) + (v11 * constant);
                }
            }
        }
        let current = reversed[0];
        for (value, &past) in state.autocorr[..=n]
            .iter_mut()
            .zip(&reversed[..=n])
        {
            *value = (*value * alpha) + (current * past);
        }
    }

    let mut result = (state.field4.wrapping_add(state.field12)) as u32 as i64;
    if v4 >= result as u32 {
        adaptive_reset_or_solve(state);
        result = state.counter as i64;
        state.field4 = state.counter as i32;
    }
    result
}

/// Mono filter-1 predictor state (273488-byte reference layout).
#[repr(C)]
pub(crate) struct Filter1MonoState {
    pub counter: u32,
    pub field4: u32,
    pub count: i32,
    pub field12: i32,
    pub field16: u32,
    pub pad20: u32,
    pub history_ptr: usize,
    pub alpha: f64,
    pub field40: u64,
    pub weights: [f64; 129],
    pub gap_1080: [u8; 8],
    pub vector: [f64; 128],
    pub scale: [f64; 128],
    pub matrix1: [f64; 16_384],
    pub matrix2: [f64; 16_384],
    pub ring_tail: [f64; 1026],
}

#[inline]
fn history_index(state: &Filter1MonoState) -> usize {
    let ring_base = state.ring_tail.as_ptr() as usize;
    let p_addr = state.history_ptr;
    if p_addr < ring_base || (p_addr - ring_base) % 8 != 0 {
        panic!("invalid filter1 history pointer");
    }
    (p_addr - ring_base) / 8
}

/// Reset/renormalise the mono filter-1 predictor (`sub_18DE0`).
pub(crate) fn filter1_reset_mono(state: &mut Filter1MonoState) {
    let v2 = state.weights[0];
    if v2 < 0.5 {
        let count = state.count;
        state.vector[0] = 1.0;
        if count > 1 {
            let n = count as usize;
            if n > 128 {
                panic!("invalid filter1 predictor order");
            }
            for value in &mut state.vector[1..n] {
                *value = 0.0;
            }
        }
        return;
    }
    let mut v6 = 1.0f64;
    let v7 = state.alpha;
    let mut v8 = 1.0f64 / v7;
    let v16;
    if state.counter > 0xbb7f {
        let v22 = state.count;
        if v22 > 0 {
            let n = v22 as usize;
            if n > 128 {
                panic!("invalid filter1 predictor order");
            }
            let p_idx = history_index(state);
            if p_idx + n + 1 > state.ring_tail.len() {
                panic!("filter1 history window out of range");
            }
            let h0 = state.ring_tail[p_idx];
            state.matrix2[0] = (v2 - h0 * h0) * v8;
            for r in 1..=n {
                let v27 = state.weights[r];
                state.vector[r - 1] = v27;
                if r == n {
                    break;
                }
                let hr = state.ring_tail[p_idx + r];
                state.matrix2[r * 128] = (v27 - h0 * hr) * v8;
                for j in 0..r {
                    let hj1 = state.ring_tail[p_idx + j + 1];
                    let prev = state.matrix2[(r - 1) * 128 + j];
                    state.matrix2[r * 128 + (j + 1)] =
                        (prev - hj1 * hr) * v8;
                }
            }
        }
        v16 = v22;
    } else {
        let v9 = state.count;
        let v10 = (state.counter as i32)
            .wrapping_sub(1)
            .wrapping_sub(v9) as u32;
        if v10 != 0 {
            v6 = pow_u32(v10, v7);
            v8 = 1.0 / v7;
        }
        if v9 > 0 {
            let n = v9 as usize;
            if n > 128 {
                panic!("invalid filter1 predictor order");
            }
            let p_idx = history_index(state);
            if p_idx + n + 1 > state.ring_tail.len() {
                panic!("filter1 history window out of range");
            }
            let h0 = state.ring_tail[p_idx];
            let mut v13 = v2;
            for i in 0..n {
                let hi = state.ring_tail[p_idx + i];
                state.matrix2[i * 128] =
                    (v13 - hi * h0) * v8 + state.matrix1[i * 128] * v6;
                if i != 0 {
                    for j in 0..i {
                        let hj1 = state.ring_tail[p_idx + j + 1];
                        let prev = state.matrix2[(i - 1) * 128 + j];
                        state.matrix2[i * 128 + (j + 1)] =
                            (prev - hi * hj1) * v8
                                + state.matrix1[i * 128 + (j + 1)] * v6;
                    }
                }
                let next = state.weights[i + 1];
                state.vector[i] = next;
                v13 = next;
            }
        }
        v16 = v9;
    }
    let ok = if v16 >= 1 {
        let n = v16 as usize;
        if n > 128 {
            panic!("invalid filter1 predictor order");
        }
        let len = 129 * (n - 1) + 1;
        solve_wide_system(
            &mut state.matrix2[..len],
            &mut state.vector[..n],
            &mut state.scale[..n],
            v16,
        )
    } else {
        0
    };
    if ok != 0 {
        return;
    }
    let v17 = state.count;
    state.field16 = state.field16.wrapping_add(1);
    if v17 > 0 {
        let n = v17 as usize;
        if n > 128 {
            panic!("invalid filter1 predictor order");
        }
        for value in &mut state.vector[..n] {
            *value = 0.0;
        }
        let v19 = state.weights[0];
        let mut found = None;
        if v19 == state.weights[1] {
            found = Some(0usize);
        } else {
            let mut v21 = 1i32;
            loop {
                v21 += 1;
                if !(v21 <= v17) {
                    break;
                }
                if v19 == state.weights[v21 as usize] {
                    found = Some((v21 - 1) as usize);
                    break;
                }
            }
        }
        if let Some(idx) = found {
            state.vector[idx] = 1.0;
            return;
        }
        state.vector[0] = 1.0;
        return;
    }
    state.vector[0] = 1.0;
}

/// Handle one filter-1 mono prediction update (`sub_19130`).
pub(crate) fn filter1_update_mono(state: &mut Filter1MonoState, sample: f64) -> u64 {
    let count = state.count;
    if !(0..=128).contains(&count) {
        panic!("invalid filter1 predictor order");
    }
    let ring_base = state.ring_tail.as_ptr() as usize;
    let p_addr = state.history_ptr;
    if p_addr < ring_base || (p_addr - ring_base) % 8 != 0 {
        panic!("invalid filter1 history pointer");
    }
    let mut v_idx = (p_addr - ring_base) / 8;
    if v_idx > 1024 {
        panic!("filter1 history pointer out of range");
    }
    if v_idx == 0 {
        if count > 0 {
            let n = count as usize;
            state.ring_tail.copy_within(0..n, 1024 - n);
        }
        v_idx = 1024 - count as usize;
    }
    let new_idx = v_idx.checked_sub(1).expect("filter1 history index");
    let stored_ptr = ring_base + new_idx * 8;
    state.history_ptr = stored_ptr;
    state.ring_tail[new_idx] = sample;

    let v5 = state.counter;
    let v6 = v5.wrapping_add(1);
    let required = count.wrapping_add(1) as u32;
    let mut result = required as u64;
    state.counter = v6;
    if v6 >= required {
        if v6 == required {
            if count > 0 {
                let n = count as usize;
                for i in 0..n {
                    let s2 = state.ring_tail[v_idx + i];
                    let row = i * 128;
                    for j in 0..=i {
                        let s1 = state.ring_tail[v_idx + j];
                        state.matrix1[row + j] = s1 * s2;
                    }
                }
            }
            state.field4 = v6;
        }
        {
            let iters = dot_iters2(count);
            let len = iters * 2 + 1;
            let start = new_idx;
            let end = start + len;
            if end > state.ring_tail.len() || len > state.weights.len() {
                panic!("invalid filter1 coefficient window");
            }
            let alpha = state.alpha;
            let Filter1MonoState {
                weights,
                ring_tail,
                ..
            } = state;
            let _ = filter1_update_weights(
                count,
                &mut weights[..len],
                &ring_tail[start..end],
                alpha,
            );
        }
        result = state.counter.wrapping_sub(state.field4) as u64;
        if (result as u32) >= (state.field12 as u32) {
            let v8 = state.weights[0];
            if v8 < 9.313225746154785e-10 && v8 != 0.0 {
                let v9 = state.count;
                if v9 >= 0 {
                    let len = (v9 as usize) + 1;
                    for value in &mut state.weights[..len] {
                        *value = 0.0;
                    }
                    result = (state.weights.as_ptr() as usize)
                        .wrapping_add(len * 8) as u64;
                }
            }
            let tail_flag = state.ring_tail[1024].to_ne_bytes()[0];
            if tail_flag == 0 {
                filter1_reset_mono(state);
                state.field4 = state.counter;
                return state.counter as u64;
            }
        }
    }
    result
}

/// Stereo filter-1 predictor state (416880-byte reference layout).
#[repr(C)]
pub(crate) struct Filter1StereoState {
    pub counter_left: u32,
    pub counter_right: u32,
    pub field8_left: u32,
    pub field12_right: u32,
    pub total_count: i32,
    pub count1: i32,
    pub count2: i32,
    pub period: i32,
    pub field32: i32,
    pub field36: i32,
    pub left_hist_ptr: usize,
    pub right_hist_ptr: usize,
    pub alpha: f64,
    pub left_weights: [f64; 257],
    pub pad_2120: [u8; 8],
    pub right_weights: [f64; 257],
    pub pad_4184: [u8; 8],
    pub left_vector: [f64; 128],
    pub right_vector: [f64; 128],
    pub scale: [f64; 128],
    pub left_matrix: [f64; 16_384],
    pub right_matrix: [f64; 16_384],
    pub shared_matrix: [f64; 16_384],
    pub rings_tail: [f64; 2050],
}

fn stereo_pair_iters(count: i32) -> usize {
    if count <= 0 {
        1
    } else {
        ((count as i64 + 1) / 2) as usize
    }
}

fn stereo_hist_index(state: &Filter1StereoState, ptr: usize) -> usize {
    let ring_base = state.rings_tail.as_ptr() as usize;
    let ring_end = ring_base + 2050 * 8;
    if ptr < ring_base || ptr >= ring_end || (ptr - ring_base) % 8 != 0 {
        panic!("invalid stereo filter1 history pointer");
    }
    (ptr - ring_base) / 8
}

/// Update stereo filter-1 weights (`sub_17260` left, `sub_17360` right).
fn stereo_update_weights<const LEFT: bool>(state: &mut Filter1StereoState) -> *mut f64 {
    let ring_base = state.rings_tail.as_ptr() as usize;
    let left_idx = (state.left_hist_ptr - ring_base) / 8;
    let right_idx = (state.right_hist_ptr - ring_base) / 8;
    let (p_idx, p_end, s_idx, s_end) = if LEFT {
        (left_idx, 1024usize, right_idx, 2048usize)
    } else {
        (right_idx, 2048usize, left_idx, 1024usize)
    };
    if left_idx >= 1024 || right_idx < 1024 || right_idx >= 2048 {
        panic!("stereo history pointer outside ring");
    }
    let count1 = state.count1;
    let count2 = state.count2;
    if count1 < 0 || count2 < 0 || count1 + count2 > 128 {
        panic!("invalid stereo filter1 order");
    }
    let t1 = stereo_pair_iters(count1);
    let t2 = stereo_pair_iters(count2);
    if p_idx + 2 * t1 >= p_end || s_idx + 2 * t2 > s_end {
        panic!("stereo history window out of range");
    }
    let newest0 = state.rings_tail[p_idx];
    let newest1 = state.rings_tail[s_idx];
    let alpha = state.alpha;
    let Filter1StereoState {
        left_weights,
        right_weights,
        rings_tail,
        ..
    } = state;
    let weights = if LEFT { left_weights } else { right_weights };
    let ring_p = &rings_tail[p_idx..p_idx + 2 * t1 + 1];
    let ring_s = &rings_tail[s_idx..s_idx + 2 * t2];
    let slot = fast_ops::update_stereo_weights(
        weights, ring_p, ring_s, t1, t2, newest0, newest1, alpha,
    );
    &mut weights[slot] as *mut f64
}

pub(crate) fn filter1_update_weights_left(state: &mut Filter1StereoState) -> *mut f64 {
    stereo_update_weights::<true>(state)
}

pub(crate) fn filter1_update_weights_right(state: &mut Filter1StereoState) -> *mut f64 {
    stereo_update_weights::<false>(state)
}

/// Reset/renormalise one stereo filter-1 channel (`sub_17460` left,
/// `sub_17DD0` right).
fn filter1_reset_stereo<const LEFT: bool>(state: &mut Filter1StereoState) {
    let total = state.total_count;
    let count1 = state.count1;
    if !(0..=128).contains(&count1) || !(0..=128).contains(&total) || total < count1 {
        panic!("invalid stereo filter1 order");
    }
    let primary_first = if LEFT {
        state.left_weights[0]
    } else {
        state.right_weights[0]
    };
    if primary_first < 0.5 {
        let vector = if LEFT {
            &mut state.left_vector
        } else {
            &mut state.right_vector
        };
        vector[0] = 1.0;
        if total > 1 {
            for value in &mut vector[1..total as usize] {
                *value = 0.0;
            }
        }
        return;
    }
    let alpha = state.alpha;
    let inv_alpha = 1.0f64 / alpha;
    let mut v6 = 1.0f64;
    let counter = if LEFT {
        state.counter_left
    } else {
        state.counter_right
    };
    let count2 = total - count1;
    let ring_base = state.rings_tail.as_ptr() as usize;
    let left_idx = stereo_hist_index(state, state.left_hist_ptr);
    let right_idx = stereo_hist_index(state, state.right_hist_ptr);
    if left_idx >= 1024 || right_idx < 1024 || right_idx >= 2048 {
        panic!("stereo history pointer outside ring");
    }
    let (p_idx, p_end, s_idx, s_end) = if LEFT {
        (left_idx, 1024usize, right_idx, 2048usize)
    } else {
        (right_idx, 2048usize, left_idx, 1024usize)
    };
    let need_p = if count1 > 0 { count1 as usize } else { 1 };
    let need_s = if count2 > 0 { count2 as usize } else { 1 };
    if p_idx + need_p > p_end || s_idx + need_s > s_end {
        panic!("stereo history window out of range");
    }
    let Filter1StereoState {
        left_weights,
        right_weights,
        left_vector,
        right_vector,
        left_matrix,
        right_matrix,
        shared_matrix,
        scale,
        rings_tail,
        field32,
        field36,
        ..
    } = state;
    let (weights, vector, ch_matrix) = if LEFT {
        (left_weights, left_vector, left_matrix)
    } else {
        (right_weights, right_vector, right_matrix)
    };
    let _ = ring_base;
    let hp = |k: usize| rings_tail[p_idx + k];
    let hs = |k: usize| rings_tail[s_idx + k];

    if counter > 0xbb7f {
        if count1 > 0 {
            let n = count1 as usize;
            shared_matrix[0] = (weights[0] - hp(0) * hp(0)) * inv_alpha;
            for r in 1..=n {
                let w_even = weights[2 * r];
                vector[r - 1] = w_even;
                shared_matrix[n * 128 + (r - 1)] = weights[2 * r - 1];
                if r == n {
                    break;
                }
                shared_matrix[r * 128] = (w_even - hp(0) * hp(r)) * inv_alpha;
                for j in 0..r {
                    shared_matrix[r * 128 + (j + 1)] =
                        (shared_matrix[(r - 1) * 128 + j] - hp(j + 1) * hp(r))
                            * inv_alpha;
                }
            }
        }
        if count1 + 1 < total {
            let n1 = count1 as usize;
            let total_u = total as usize;
            for r in (n1 + 1)..total_u {
                let k = r - (n1 + 1);
                let hs_k = hs(k);
                shared_matrix[r * 128] =
                    (weights[2 * r] - hp(0) * hs_k) * inv_alpha;
                if n1 > 1 {
                    for j in 0..(n1 - 1) {
                        shared_matrix[r * 128 + (j + 1)] =
                            (shared_matrix[(r - 1) * 128 + j] - hp(j + 1) * hs_k)
                                * inv_alpha;
                    }
                }
            }
        }
        if total > count1 {
            let n1 = count1 as usize;
            let total_u = total as usize;
            for r in n1..total_u {
                shared_matrix[r * 128 + n1] = weights[2 * r + 1];
                vector[r] = weights[2 * r + 2];
                if r > n1 {
                    let k = r - n1;
                    let hs_km1 = hs(k - 1);
                    for j in 0..k {
                        shared_matrix[r * 128 + (n1 + 1 + j)] =
                            (shared_matrix[(r - 1) * 128 + (n1 + j)]
                                - hs_km1 * hs(j))
                                * inv_alpha;
                    }
                }
            }
        }
    } else {
        let exp = if LEFT {
            (counter as i32)
                .wrapping_sub(1)
                .wrapping_sub(count1) as u32
        } else {
            counter.wrapping_sub(1).wrapping_sub(count1 as u32)
        };
        if exp != 0 {
            v6 = pow_u32(exp, alpha);
        }
        if count1 > 0 {
            let n1 = count1 as usize;
            let mut v13 = weights[0];
            for t in 0..n1 {
                shared_matrix[t * 128] =
                    (v13 - hp(0) * hp(t)) * inv_alpha
                        + ch_matrix[t * 128] * v6;
                if t != 0 {
                    for j in 0..t {
                        shared_matrix[t * 128 + (j + 1)] =
                            (shared_matrix[(t - 1) * 128 + j] - hp(j + 1) * hp(t))
                                * inv_alpha
                                + ch_matrix[t * 128 + (j + 1)] * v6;
                    }
                }
                let next = weights[2 * t + 2];
                vector[t] = next;
                shared_matrix[n1 * 128 + t] = weights[2 * t + 1];
                v13 = next;
            }
        }
        if count1 + 1 < total {
            let n1 = count1 as usize;
            let total_u = total as usize;
            for r in (n1 + 1)..total_u {
                let k = r - (n1 + 1);
                let hs_k = hs(k);
                shared_matrix[r * 128] =
                    (weights[2 * r] - hp(0) * hs_k) * inv_alpha
                        + ch_matrix[r * 128] * v6;
                if n1 > 1 {
                    for j in 0..(n1 - 1) {
                        shared_matrix[r * 128 + (j + 1)] =
                            (shared_matrix[(r - 1) * 128 + j] - hp(j + 1) * hs_k)
                                * inv_alpha
                                + ch_matrix[r * 128 + (j + 1)] * v6;
                    }
                }
            }
        }
        if total > count1 {
            let n1 = count1 as usize;
            let total_u = total as usize;
            for r in n1..total_u {
                shared_matrix[r * 128 + n1] = weights[2 * r + 1];
                vector[r] = weights[2 * r + 2];
                if r > n1 {
                    let k = r - n1;
                    let hs_km1 = hs(k - 1);
                    for j in 0..k {
                        shared_matrix[r * 128 + (n1 + 1 + j)] =
                            (shared_matrix[(r - 1) * 128 + (n1 + j)]
                                - hs_km1 * hs(j))
                                * inv_alpha
                                + ch_matrix[r * 128 + (n1 + 1 + j)] * v6;
                    }
                }
            }
        }
    }

    let ok = if total >= 1 {
        let n = total as usize;
        let len = 129 * (n - 1) + 1;
        solve_wide_system(
            &mut shared_matrix[..len],
            &mut vector[..n],
            &mut scale[..n],
            total,
        )
    } else {
        0
    };
    if ok != 0 {
        return;
    }
    if LEFT {
        *field32 = field32.wrapping_add(1);
    } else {
        *field36 = field36.wrapping_add(1);
    }
    if total > 0 {
        let n = total as usize;
        for value in &mut vector[..n] {
            *value = 0.0;
        }
        let v44 = weights[0];
        let mut found = None;
        if v44 == weights[2] {
            found = Some(0usize);
        } else {
            let mut v46 = 1i32;
            loop {
                v46 += 1;
                if !(v46 <= total) {
                    break;
                }
                if v44 == weights[2 * v46 as usize] {
                    found = Some((v46 - 1) as usize);
                    break;
                }
            }
        }
        if let Some(idx) = found {
            vector[idx] = 1.0;
            return;
        }
    }

    // The reference decoder retries the primary block (count1) alone before
    // falling back to the trivial predictor.  Rebuild that block from the
    // current weights/history, solve it, and only use vector[0] = 1.0 if the
    // reduced solve fails as well.
    let primary = count1;
    if primary > 0 {
        if counter > 0xbb7f {
            let n = primary as usize;
            shared_matrix[0] = (weights[0] - hp(0) * hp(0)) * inv_alpha;
            for r in 1..=n {
                vector[r - 1] = weights[2 * r];
                if r == n {
                    break;
                }
                shared_matrix[r * 128] = (weights[2 * r] - hp(0) * hp(r)) * inv_alpha;
                for j in 0..r {
                    shared_matrix[r * 128 + (j + 1)] =
                        (shared_matrix[(r - 1) * 128 + j] - hp(j + 1) * hp(r))
                            * inv_alpha;
                }
            }
        } else {
            let n = primary as usize;
            let mut v13 = weights[0];
            for t in 0..n {
                shared_matrix[t * 128] = (v13 - hp(0) * hp(t)) * inv_alpha
                    + ch_matrix[t * 128] * v6;
                if t != 0 {
                    for j in 0..t {
                        shared_matrix[t * 128 + (j + 1)] =
                            (shared_matrix[(t - 1) * 128 + j] - hp(j + 1) * hp(t))
                                * inv_alpha
                                + ch_matrix[t * 128 + (j + 1)] * v6;
                    }
                }
                let next = weights[2 * t + 2];
                vector[t] = next;
                v13 = next;
            }
        }
    }
    let solved = if primary >= 1 {
        let n = primary as usize;
        let len = 129 * (n - 1) + 1;
        solve_wide_system(
            &mut shared_matrix[..len],
            &mut vector[..n],
            &mut scale[..n],
            primary,
        )
    } else {
        0
    };
    if solved == 0 {
        vector[0] = 1.0;
        if primary > 1 {
            let n = primary as usize;
            for value in &mut vector[1..n] {
                *value = 0.0;
            }
        }
    }
}

pub(crate) fn filter1_reset_stereo_left(state: &mut Filter1StereoState) {
    filter1_reset_stereo::<true>(state);
}

pub(crate) fn filter1_reset_stereo_right(state: &mut Filter1StereoState) {
    filter1_reset_stereo::<false>(state);
}

fn stereo_update<const LEFT: bool>(state: &mut Filter1StereoState, sample: f64) -> i64 {
    let count1 = state.count1;
    let total = state.total_count;
    if !(0..=128).contains(&count1)
        || !(0..=128).contains(&total)
        || total < count1
    {
        panic!("invalid stereo filter1 order");
    }
    let ring_base = state.rings_tail.as_ptr() as usize;
    let ptr_addr = if LEFT {
        state.left_hist_ptr
    } else {
        state.right_hist_ptr
    };
    let (ring_start_byte, ring_end_byte) = if LEFT {
        (ring_base, ring_base + 1024 * 8)
    } else {
        (ring_base + 1024 * 8, ring_base + 2048 * 8)
    };
    if ptr_addr < ring_start_byte
        || ptr_addr >= ring_end_byte
        || (ptr_addr - ring_base) % 8 != 0
    {
        panic!("invalid stereo filter1 history pointer");
    }
    let mut v_idx = (ptr_addr - ring_base) / 8;
    let base_idx = if LEFT { 0usize } else { 1024usize };
    if v_idx == base_idx {
        if count1 > 0 {
            let n = count1 as usize;
            let start = base_idx;
            let dest = base_idx + 1024 - n;
            state.rings_tail.copy_within(start..start + n, dest);
        }
        v_idx = base_idx + 1024 - count1 as usize;
    }
    let new_idx = v_idx.checked_sub(1).expect("stereo history index");
    let stored = ring_base + new_idx * 8;
    if LEFT {
        state.left_hist_ptr = stored;
    } else {
        state.right_hist_ptr = stored;
    }
    state.rings_tail[new_idx] = sample;

    let v5 = count1 + 1;
    let old_counter = if LEFT {
        state.counter_left as i64
    } else {
        state.counter_right as i64
    };
    let mut result = old_counter;
    let v7 = (old_counter + 1) as i32;
    let new_counter = (old_counter + 1) as u32;
    if LEFT {
        state.counter_left = new_counter;
    } else {
        state.counter_right = new_counter;
    }
    if ((old_counter as i32).wrapping_add(1)) as u32 >= v5 as u32 {
        if v7 == v5 {
            if count1 > 0 {
                let n = count1 as usize;
                let matrix = if LEFT {
                    &mut state.left_matrix
                } else {
                    &mut state.right_matrix
                };
                for i in 0..n {
                    let s2 = state.rings_tail[v_idx + i];
                    let row = i * 128;
                    for j in 0..=i {
                        let s1 = state.rings_tail[v_idx + j];
                        matrix[row + j] = s1 * s2;
                    }
                }
            }
            if v5 < total {
                let n = total as usize;
                let count1u = count1 as usize;
                if LEFT {
                    let right_idx = stereo_hist_index(state, state.right_hist_ptr);
                    if right_idx < 1024 || right_idx + (n - count1u) >= 2048 {
                        panic!("stereo history window out of range");
                    }
                    if v_idx + count1u > 1024 {
                        panic!("stereo left history window out of range");
                    }
                    for i in (v5 as usize)..n {
                        let hrow = state.rings_tail[right_idx + (i - count1u)];
                        let row = i * 128;
                        for j in 0..count1u {
                            let lh = state.rings_tail[v_idx + j];
                            state.left_matrix[row + j] = hrow * lh;
                        }
                        let mut read_idx = right_idx + 1;
                        for col in (count1u + 1)..=i {
                            let v28 = state.rings_tail[read_idx];
                            read_idx += 1;
                            state.left_matrix[row + col] = v28 * hrow;
                        }
                    }
                } else {
                    let left_idx = stereo_hist_index(state, state.left_hist_ptr);
                    if left_idx >= 1024 || left_idx + (n - count1u) >= 1024 {
                        panic!("stereo history window out of range");
                    }
                    if v_idx + count1u > 2048 {
                        panic!("stereo right history window out of range");
                    }
                    for i in (v5 as usize)..n {
                        let hrow = state.rings_tail[left_idx + (i - count1u)];
                        let row = i * 128;
                        for j in 0..count1u {
                            let rh = state.rings_tail[v_idx + j];
                            state.right_matrix[row + j] = hrow * rh;
                        }
                        let mut read_idx = left_idx + 1;
                        for col in (count1u + 1)..=i {
                            let v28 = state.rings_tail[read_idx];
                            read_idx += 1;
                            state.right_matrix[row + col] = v28 * hrow;
                        }
                    }
                }
            }
            if LEFT {
                state.field8_left = v7 as u32;
            } else {
                state.field12_right = v7 as u32;
            }
        }
        let _ = stereo_update_weights::<LEFT>(state);
        result = if LEFT {
            state.counter_left.wrapping_sub(state.field8_left) as i64
        } else {
            (state.counter_right as i32)
                .wrapping_sub(state.field12_right as i32) as u32 as i64
        };
        if (result as u32) >= (state.period as u32) {
            let v9 = state.total_count;
            let weights = if LEFT {
                &mut state.left_weights
            } else {
                &mut state.right_weights
            };
            let v8 = weights[0];
            if v8 < 9.313225746154785e-10 && v8 != 0.0 {
                if v9 >= 0 {
                    let len = (2 * v9) as usize + 1;
                    if len > weights.len() {
                        panic!("stereo weight zero window out of range");
                    }
                    for value in &mut weights[..len] {
                        *value = 0.0;
                    }
                }
            }
            let bytes = state.rings_tail[2048].to_ne_bytes();
            let flag = if LEFT { bytes[0] } else { bytes[1] };
            if flag == 0 {
                filter1_reset_stereo::<LEFT>(state);
                if LEFT {
                    result = state.counter_left as i64;
                    state.field8_left = state.counter_left;
                } else {
                    result = state.counter_right as i64;
                    state.field12_right = state.counter_right;
                }
                return result;
            }
        }
    }
    result
}

pub(crate) fn filter1_update_stereo_left(
    state: &mut Filter1StereoState,
    sample: f64,
) -> i64 {
    stereo_update::<true>(state, sample)
}

pub(crate) fn filter1_update_stereo_right(
    state: &mut Filter1StereoState,
    sample: f64,
) -> i64 {
    stereo_update::<false>(state, sample)
}

/// Read a native-endian `u64` from initialized bytes at `off`.
#[inline]
pub(crate) fn read_u64_at(buf: &[u8], off: usize) -> u64 {
    let bytes: [u8; 8] = buf[off..off + 8].try_into().expect("u64 field size");
    u64::from_ne_bytes(bytes)
}

/// Read one initialized byte at `off`.
#[inline]
pub(crate) fn read_u8_at(buf: &[u8], off: usize) -> u8 {
    buf[off]
}

/// Write a native-endian `u64` into possibly uninitialized bytes at `off`.
#[inline]
pub(crate) fn write_u64_at(buf: &mut [MaybeUninit<u8>], off: usize, value: u64) {
    let bytes = value.to_ne_bytes();
    for (dst, &src) in buf[off..off + 8].iter_mut().zip(bytes.iter()) {
        dst.write(src);
    }
}

/// Write one byte into possibly uninitialized storage at `off`.
#[inline]
pub(crate) fn write_u8_at(buf: &mut [MaybeUninit<u8>], off: usize, value: u8) {
    buf[off].write(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_backward_walks_coefficients_backwards() {
        let hist = [1.0, 2.0, 3.0, 4.0];
        let coeffs = [10.0, 20.0, 30.0, 40.0];
        // 1*40 + 2*30 + 3*20 + 4*10
        assert_eq!(dot_backward(&hist, &coeffs), 200.0);
    }

    #[test]
    fn filter1_steps_follow_reference_lane_order() {
        let hist = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let coeffs = [0.5, 0.25, 0.125, 0.0625, 1.0, 2.0, 3.0, 4.0];
        let mono = filter1_dot_single(8, &hist, &coeffs);
        let split = filter1_dot_stereo(4, &hist[..4], 4, &hist[4..], &coeffs);
        assert_eq!(mono, split);
        assert!((mono - (5.0 * 1.0 + 6.0 * 2.0 + 7.0 * 3.0 + 8.0 * 4.0
            + 1.0 * 0.5 + 2.0 * 0.25 + 3.0 * 0.125 + 4.0 * 0.0625)).abs() < 1e-12);
    }


    #[test]
    fn filter2_stage_layout_matches_reference_offsets() {
        assert_eq!(core::mem::size_of::<Filter2StageMono>(), 40);
        assert_eq!(core::mem::size_of::<Filter2StageStereo>(), 48);
        assert_eq!(core::mem::offset_of!(Filter2StageMono, energy), 16);
        assert_eq!(core::mem::offset_of!(Filter2StageMono, weight), 24);
        assert_eq!(core::mem::offset_of!(Filter2StageMono, reg), 32);
        assert_eq!(core::mem::offset_of!(Filter2StageStereo, count1), 16);
        assert_eq!(core::mem::offset_of!(Filter2StageStereo, count2), 20);
        assert_eq!(core::mem::offset_of!(Filter2StageStereo, energy), 24);
        assert_eq!(core::mem::offset_of!(Filter2StageStereo, weight), 32);
        assert_eq!(core::mem::offset_of!(Filter2StageStereo, reg), 40);
    }

    #[test]
    fn filter2_dot_matches_scalar_formula() {
        let hist1 = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let coeff1 = [0.5f32, 0.25, 0.125, 0.0625, 2.0, 3.0, 4.0, 5.0];
        let out = filter2_dot_single(8, &hist1, &coeff1);
        let expected = (1.0f64 * 0.5)
            + (2.0f64 * 0.25)
            + (3.0f64 * 0.125)
            + (4.0f64 * 0.0625)
            + (5.0f64 * 2.0)
            + (6.0f64 * 3.0)
            + (7.0f64 * 4.0)
            + (8.0f64 * 5.0);
        assert_eq!(out, expected);
    }

    #[test]
    fn filter2_update_mono_updates_energy_and_buffer() {
        let mut stage = Filter2StageMono {
            buffer: core::ptr::null_mut(),
            count: 4,
            energy: 5.0,
            weight: 1.0,
            reg: 0.5,
        };
        // sentinel + 8 history samples, count=4 means newest is index 4
        let hist = [2.0f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let mut coeffs = [1.0f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let _ = filter2_update_mono(&mut stage, &mut coeffs, &hist, 2.0);
        // energy' = 5 - 4 + 16 = 17; gain = 2 / 17.5
        assert_eq!(stage.energy, 17.0);
        let gain = (2.0f64 / 17.5) as f32;
        assert_eq!(coeffs[0], 1.0 + 1.0 * gain);
        // count == 4 tail zeroes positions 4..8
        assert_eq!(&coeffs[4..8], &[0.0f32; 4]);
    }

    #[test]
    fn filter1_update_weights_matches_pairwise_loop() {
        let mut weights = [1.0f64, 2.0, 3.0, 4.0, 5.0];
        let coeffs = [2.0f64, 3.0, 5.0, 7.0, 11.0];
        let ret = filter1_update_weights(4, &mut weights, &coeffs, 0.5);
        let expected = [
            1.0 * 0.5 + 2.0 * 2.0,
            2.0 * 0.5 + 3.0 * 2.0,
            3.0 * 0.5 + 5.0 * 2.0,
            4.0 * 0.5 + 7.0 * 2.0,
            5.0 * 0.5 + 11.0 * 2.0,
        ];
        assert_eq!(weights, expected);
        assert_eq!(ret, weights[4..].as_ptr() as *mut f64);
    }

    #[test]
    fn solve_predictor_system_handles_1x1() {
        let mut m = [2.0f64];
        let mut b = [3.0f64];
        let mut d = [0.0f64];
        assert_eq!(solve_predictor_system(&mut m, &mut b, &mut d, 1), 1);
        assert_eq!(m[0], 1.0);
        assert_eq!(d[0], 2.0);
        assert_eq!(b[0], 1.5);
    }

    #[test]
    fn solve_predictor_system_rejects_degenerate_pivot() {
        let mut m = [1.0e-9f64];
        let mut b = [1.0f64];
        let mut d = [0.0f64];
        assert_eq!(solve_predictor_system(&mut m, &mut b, &mut d, 1), 0);
        assert_eq!(d[0], 1.0e-9);
    }

    #[test]
    fn filter2_dot_stereo_continues_accumulator() {
        let hist: [f32; 16] = [
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0,
            0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5,
        ];
        let coeffs: [f32; 16] = [
            0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0,
            2.25, 2.5, 2.75, 3.0, 3.25, 3.5, 3.75, 4.0,
        ];
        let combined = filter2_dot_single(16, &hist, &coeffs);
        let split = filter2_dot_stereo(
            8, &hist[..8], 8, &hist[8..], &coeffs[..8], &coeffs[8..],
        );
        assert_eq!(combined, split);
    }

    #[test]
    fn filter2_update_stereo_updates_energy_and_buffers() {
        let mut stage = Filter2StageStereo {
            buffer1: core::ptr::null_mut(),
            buffer2: core::ptr::null_mut(),
            count1: 4,
            count2: 4,
            energy: 10.0,
            weight: 1.0,
            reg: 0.5,
        };
        let h1 = [2.0f32, 2.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0];
        let h2 = [1.0f32, 1.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0];
        let mut b1 = [1.0f32; 8];
        let mut b2 = [2.0f32; 8];
        let _ = filter2_update_stereo(
            &mut stage, &mut b1, &mut b2, &h1, &h2, 2.0,
        );
        // (((10 - 1) + 5^2) - 2^2) + 4^2 = 46
        assert_eq!(stage.energy, 46.0);
        let gain = (2.0f64 / 46.5) as f32;
        assert_eq!(b1[0], 1.0 + 2.0 * gain);
        assert_eq!(b2[0], 2.0 + 1.0 * gain);
        // count2 == 4 tail zeroes positions 4..8 in both buffers
        assert_eq!(&b1[4..8], &[0.0f32; 4]);
        assert_eq!(&b2[4..8], &[0.0f32; 4]);
    }

    #[test]
    fn adaptive_state_layout_matches_block_offsets() {
        assert_eq!(core::mem::size_of::<AdaptiveState>(), 1768);
        assert_eq!(core::mem::offset_of!(AdaptiveState, alpha), 24);
        assert_eq!(core::mem::offset_of!(AdaptiveState, weights), 32);
        assert_eq!(core::mem::offset_of!(AdaptiveState, autocorr), 544);
        assert_eq!(core::mem::offset_of!(AdaptiveState, vector), 616);
        assert_eq!(core::mem::offset_of!(AdaptiveState, scale), 680);
        assert_eq!(core::mem::offset_of!(AdaptiveState, matrix), 1256);
    }

    #[test]
    fn adaptive_update_matches_small_order_math() {
        let mut state = AdaptiveState {
            counter: 0,
            field4: 0,
            count: 2,
            field12: 100,
            field16: 0,
            pad20: 0,
            alpha: 0.5,
            weights: [0.0; 64],
            autocorr: [0.0; 9],
            vector: [0.0; 8],
            scale: [0.0; 8],
            reserved: [0; 512],
            matrix: [0.0; 64],
        };
        state.weights[0] = 1.0;
        state.weights[8] = 2.0;
        state.weights[9] = 3.0;
        state.autocorr[0] = 4.0;
        state.autocorr[1] = 5.0;
        state.autocorr[2] = 6.0;
        // history: [-2, -1, current=3]
        let history = [-2.0f64, -1.0, 3.0];
        let result = adaptive_update(&mut state, &history);
        assert_eq!(result, 100);
        assert_eq!(state.counter, 1);
        // row 0: old*0.5 + hist[-1]*hist[-1] = 0.5 + 1.0
        assert_eq!(state.weights[0], 1.5);
        // row 1 col0: 2*0.5 + (-1)*(-2) = 3.0; col1: 3*0.5 + (-2)*(-2) = 5.5
        assert_eq!(state.weights[8], 3.0);
        assert_eq!(state.weights[9], 5.5);
        // autocorr k=0: 4*0.5 + 3*3 = 11; k=1: 5*0.5 + 3*(-1) = -0.5; k=2: 6*0.5 + 3*(-2) = -3
        assert_eq!(state.autocorr[0], 11.0);
        assert_eq!(state.autocorr[1], -0.5);
        assert_eq!(state.autocorr[2], -3.0);
    }

    #[test]
    fn filter1_state_layout_matches_reference_offsets() {
        assert_eq!(core::mem::size_of::<Filter1MonoState>(), 273_488);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, history_ptr), 24);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, alpha), 32);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, weights), 48);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, vector), 1088);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, scale), 2112);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, matrix1), 3136);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, matrix2), 134_208);
        assert_eq!(core::mem::offset_of!(Filter1MonoState, ring_tail), 265_280);
    }

    #[test]
    fn filter1_reset_stereo_retries_primary_block_before_trivial_fallback() {
        let mut state = Box::new(Filter1StereoState {
            counter_left: 0xbb80,
            counter_right: 0,
            field8_left: 0,
            field12_right: 0,
            total_count: 2,
            count1: 1,
            count2: 1,
            period: 1,
            field32: 0,
            field36: 0,
            left_hist_ptr: 0,
            right_hist_ptr: 0,
            alpha: 0.5,
            left_weights: [0.0; 257],
            pad_2120: [0; 8],
            right_weights: [0.0; 257],
            pad_4184: [0; 8],
            left_vector: [0.0; 128],
            right_vector: [0.0; 128],
            scale: [0.0; 128],
            left_matrix: [0.0; 16_384],
            right_matrix: [0.0; 16_384],
            shared_matrix: [0.0; 16_384],
            rings_tail: [0.0; 2050],
        });
        let ring_base = state.rings_tail.as_ptr() as usize;
        state.left_hist_ptr = ring_base;
        state.right_hist_ptr = ring_base + 1024 * 8;
        // Full 2x2 solve fails (zero second pivot), while the search for a
        // unit coefficient does not find a match either.
        state.left_weights[0] = 2.0;
        state.left_weights[1] = 0.0;
        state.left_weights[2] = 1.0;
        state.left_weights[3] = 0.0;
        state.left_weights[4] = 0.0;
        filter1_reset_stereo::<true>(&mut state);
        // The reduced 1x1 primary solve succeeds: vector[0] = 1.0 / 4.0.
        assert_eq!(state.left_vector[0], 0.25);
        assert_eq!(state.left_vector[1], 0.0);
        assert_eq!(state.field32, 1);
    }

    #[test]
    fn filter1_stereo_layout_matches_reference_offsets() {
        assert_eq!(core::mem::size_of::<Filter1StereoState>(), 416_880);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, left_hist_ptr), 40);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, right_hist_ptr), 48);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, alpha), 56);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, left_weights), 64);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, right_weights), 2128);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, left_vector), 4192);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, right_vector), 5216);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, scale), 6240);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, left_matrix), 7264);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, right_matrix), 138_336);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, shared_matrix), 269_408);
        assert_eq!(core::mem::offset_of!(Filter1StereoState, rings_tail), 400_480);
    }

    #[test]
    fn pow_u32_matches_integer_exponentiation() {
        assert_eq!(pow_u32(0, 2.5), 1.0);
        assert_eq!(pow_u32(5, 3.0), 243.0);
        assert_eq!(pow_u32(10, 0.5), 0.5f64.powi(10));
    }

    #[test]
    fn wide_solver_matches_narrow_solver_for_same_system() {
        let stride8 = 8usize;
        let stride128 = 128usize;
        let mut m8 = [0.0f64; 28];
        let mut m128 = [0.0f64; 388];
        let values = [
            (0usize, 0usize, 2.0f64),
            (1, 0, 0.5),
            (1, 1, 3.0),
            (2, 0, -0.25),
            (2, 1, 0.75),
            (2, 2, 1.5),
            (3, 0, 0.125),
            (3, 1, -0.5),
            (3, 2, 0.25),
            (3, 3, 4.0),
        ];
        for &(r, c, v) in &values {
            m8[r * stride8 + c] = v;
            m128[r * stride128 + c] = v;
        }
        let b8_init = [1.0f64, -2.0, 3.0, 0.5];
        let b128_init = b8_init;
        let mut b8 = b8_init;
        let mut b128 = b128_init;
        let mut s8 = [0.0f64; 4];
        let mut s128 = [0.0f64; 4];
        assert_eq!(solve_predictor_system(&mut m8, &mut b8, &mut s8, 4), 1);
        assert_eq!(solve_wide_system(&mut m128, &mut b128, &mut s128, 4), 1);
        assert_eq!(b8, b128);
        assert_eq!(s8, s128);
    }
}
