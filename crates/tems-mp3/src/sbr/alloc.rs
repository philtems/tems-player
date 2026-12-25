//! SBR bit allocation and block quantization orchestration (`sub_442230` /
//! `sub_443070` model) built on the extracted THOMSON `0x479xxx` tables.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::sbr::encoder_tables::{
    DWORD_479FFC, block_quantize, block_quantizer_scales, compress_magnitude,
    log2_approx, q_pow_4_3, q_pow_4_3_table, quantization_floor,
};

/// Per-channel allocation weights from `sub_442230`: energy-proportional
/// with a 15% floor per channel.
#[must_use]
pub fn channel_weights(channel_energies: &[f32]) -> Vec<f32> {
    let total: f32 = channel_energies.iter().copied().filter(|v| v.is_finite()).sum();
    let n = channel_energies.len() as f32;
    channel_energies
        .iter()
        .map(|&e| {
            if total <= 0.0 {
                0.15
            } else {
                (1.0 - n * 0.15) * (e / total) + 0.15
            }
        })
        .collect()
}

/// Target distortion from `sub_442230`: `log2(total_error/bits + 1) * bits`,
/// raised by 1.5 in stereo and capped at `1.062 * max`.
#[must_use]
pub fn target_distortion(
    total_error: f32,
    budget_bits: f32,
    stereo: bool,
    max_distortion: f32,
) -> f32 {
    if budget_bits <= 0.0 {
        return 0.0;
    }
    let mut v = log2_approx(total_error / budget_bits + 1.0) as f32 * budget_bits;
    if stereo {
        v *= 1.5;
    }
    let cap = max_distortion * 1.062;
    if v >= cap { cap } else { v }
}

/// Result of block quantization for one SBR band / envelope block.
#[derive(Debug, Clone)]
pub struct BlockQuantResult {
    pub step: u8,
    pub distortion: f64,
    pub bits: usize,
    pub q: Vec<i32>,
    /// Energy reconstructed from the quantized compressed magnitudes.
    pub reconstructed_energy: f32,
}

const MAX_QUANT: i64 = 0x1FFF;
const INVALID_DISTORTION: f64 = 3.402_823_5e38_f64;
const QUANT_DEADZONE: f32 = -0.094_599_999_f32 + 0.5;

/// Pareto-frontier point for one band block. Holds scalar statistics only so
/// that binary searches and cache hits never clone a quantized coefficient
/// vector.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    step: u8,
    distortion: f64,
    bits: usize,
    max_abs_q: i32,
    reconstructed_energy: f32,
}

/// Evaluate one block at one quantization step in a single fused pass,
/// returning its distortion, bit cost and reconstructed energy without
/// allocating the quantized coefficient vector.
fn eval_block(magnitudes: &[f32], compressed: &[f32], step: u8) -> Option<Candidate> {
    let n = magnitudes.len().min(compressed.len());
    let (scale1, scale2) = block_quantizer_scales(step);
    let q_table = q_pow_4_3_table();
    let mut distortion = 0.0f64;
    let mut energy = 0.0f64;
    let mut max_abs = 0i32;
    for i in 0..n {
        let q = (scale1 * compressed[i] + QUANT_DEADZONE) as i64;
        if q > MAX_QUANT {
            return None;
        }
        let qi = q as i32;
        let abs_q = qi.abs();
        let q_pow = if (abs_q as usize) < q_table.len() {
            q_table[abs_q as usize]
        } else {
            q_pow_4_3(abs_q)
        };
        let d = f64::from(scale2 * q_pow - magnitudes[i].abs());
        distortion += d * d;
        let mag = f64::from(scale2) * f64::from(q_pow);
        energy += mag * mag;
        if abs_q > max_abs {
            max_abs = abs_q;
        }
    }
    if !distortion.is_finite() || distortion >= INVALID_DISTORTION {
        return None;
    }
    let bit_class = (max_abs as usize).min(DWORD_479FFC.len() - 1);
    let bits_per = DWORD_479FFC[bit_class].max(1) as usize;
    let bits = magnitudes.len().saturating_mul(bits_per);
    Some(Candidate {
        step,
        distortion,
        bits,
        max_abs_q: max_abs,
        reconstructed_energy: energy as f32,
    })
}

/// Reconstruct the quantized coefficient vector for a chosen step.
fn fill_quantized(magnitudes: &[f32], q_out: &mut [i32], step: u8) {
    if magnitudes.is_empty() {
        return;
    }
    let compressed: Vec<f32> = magnitudes.iter().map(|&v| compress_magnitude(v)).collect();
    let _ = block_quantize(magnitudes, &compressed, q_out, step);
}

/// Quantize one band block with a target distortion bound: pick the coarsest
/// step whose distortion is no worse than `max_distortion` (optionally
/// honouring a minimum `quantization_floor`).
#[must_use]
pub fn quantize_block_to_distortion(
    magnitudes: &[f32],
    max_distortion: f32,
    floor: f32,
) -> BlockQuantResult {
    if magnitudes.is_empty() {
        return BlockQuantResult {
            step: 0,
            distortion: 0.0,
            bits: 0,
            q: Vec::new(),
            reconstructed_energy: 0.0,
        };
    }
    let compressed: Vec<f32> = magnitudes.iter().map(|&v| compress_magnitude(v)).collect();
    let min_step = if floor.is_finite() && floor <= 0.0 {
        ((-floor) as i32 / 8).clamp(0, 143) as u8
    } else {
        0
    };
    let mut best: Option<Candidate> = None;
    for hi in 0..=8u8 {
        for lo in 0..=15u8 {
            let step = (hi << 4) | lo;
            if step < min_step {
                continue;
            }
            let Some(cand) = eval_block(magnitudes, &compressed, step) else {
                continue;
            };
            let within = cand.distortion <= f64::from(max_distortion);
            let replace = match &best {
                None => true,
                Some(prev) => {
                    let prev_within = prev.distortion <= f64::from(max_distortion);
                    if within && !prev_within {
                        true
                    } else if within && prev_within {
                        if cand.bits < prev.bits
                            || (cand.bits == prev.bits && cand.distortion < prev.distortion)
                        {
                            true
                        } else {
                            false
                        }
                    } else if !within && !prev_within {
                        cand.distortion < prev.distortion
                    } else {
                        false
                    }
                }
            };
            if replace {
                best = Some(cand);
            }
        }
    }
    let found = best.is_some();
    let best = best.unwrap_or(Candidate {
        step: 0,
        distortion: f64::INFINITY,
        bits: 0,
        max_abs_q: 0,
        reconstructed_energy: 0.0,
    });
    let mut q = vec![0i32; magnitudes.len()];
    if found {
        let _ = block_quantize(magnitudes, &compressed, &mut q, best.step);
    }
    BlockQuantResult {
        step: best.step,
        distortion: best.distortion,
        bits: best.bits,
        q,
        reconstructed_energy: best.reconstructed_energy,
    }
}

const NUM_QUANT_STEPS: usize = 144;

/// Reusable scratch storage for Pareto-frontier construction, so repeated
/// block evaluations do not allocate temporaries or clear a large memo table.
struct ParetoWorkspace {
    compressed: Vec<f32>,
    key: Vec<u32>,
    memo: [Option<Candidate>; NUM_QUANT_STEPS],
    evaluated: [u64; 3],
    steps: Vec<u8>,
    fronts: Vec<Candidate>,
    pruned: Vec<Candidate>,
}

impl ParetoWorkspace {
    fn new() -> Self {
        Self {
            compressed: Vec::new(),
            key: Vec::new(),
            memo: [None; NUM_QUANT_STEPS],
            evaluated: [0; 3],
            steps: Vec::with_capacity(8),
            fronts: Vec::with_capacity(8),
            pruned: Vec::with_capacity(8),
        }
    }

    fn eval_step(&mut self, magnitudes: &[f32], step: u8) -> Option<Candidate> {
        let idx = step as usize;
        let word = idx >> 6;
        let bit = 1u64 << (idx & 63);
        if self.evaluated[word] & bit == 0 {
            self.evaluated[word] |= bit;
            let result = eval_block(magnitudes, &self.compressed, step);
            self.memo[idx] = result;
        }
        self.memo[idx]
    }
}

fn block_pareto_cached(magnitudes: &[f32], ws: &mut ParetoWorkspace) -> Arc<Vec<Candidate>> {
    static CACHE: OnceLock<Mutex<HashMap<Vec<u32>, Arc<Vec<Candidate>>>>> = OnceLock::new();
    if magnitudes.is_empty() {
        return Arc::new(vec![Candidate {
            step: 0,
            distortion: 0.0,
            bits: 0,
            max_abs_q: 0,
            reconstructed_energy: 0.0,
        }]);
    }
    // Compress each magnitude once into reusable scratch; the cache key reuses
    // the same values quantized to 13 mantissa bits (relative error < 1e-4) so
    // steady/periodic blocks whose f32 magnitudes differ only in low numerical
    // noise share the same quantizer frontier.
    ws.compressed.clear();
    ws.key.clear();
    let mut fast_ok = true;
    let mut max_compressed = 0.0f32;
    for &v in magnitudes {
        let c = compress_magnitude(v);
        if !c.is_finite() || !v.is_finite() || v.abs() > 1.0e15 {
            fast_ok = false;
        }
        if c > max_compressed {
            max_compressed = c;
        }
        ws.compressed.push(c);
    }
    if magnitudes.len() > 1_000_000 {
        fast_ok = false;
    }
    for v in &ws.compressed {
        ws.key.push(v.to_bits() >> 10);
    }
    let mutex = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = mutex.lock() {
        if let Some(found) = guard.get(ws.key.as_slice()) {
            return Arc::clone(found);
        }
    }
    ws.evaluated = [0; 3];
    ws.steps.clear();
    // Highest-magnitude quantized code is monotone non-increasing with the
    // step index, and DWORD_479FFC maps it to 0..5 bits/sample. Locate the
    // finest valid step for each bit-cost class with binary search instead
    // of evaluating all 144 steps.
    if fast_ok {
        // The largest quantized code depends only on the largest compressed
        // magnitude because scale1 > 0 and the deadzone is constant. For
        // ordinary finite QMF blocks, validity is therefore an O(1)
        // predicate: no coefficient loop is needed to locate candidate steps.
        let max_q_for_step = |step: u8| -> i64 {
            let (scale1, _) = block_quantizer_scales(step);
            (scale1 * max_compressed + QUANT_DEADZONE) as i64
        };
        let mut first_valid = None;
        let mut lo = 0usize;
        let mut hi = NUM_QUANT_STEPS - 1;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            if max_q_for_step(mid as u8) <= MAX_QUANT {
                first_valid = Some(mid as u8);
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
        let first_valid = first_valid.unwrap_or(0);
        ws.steps.push(first_valid);
        for threshold in [15i64, 7, 3, 1, 0] {
            let mut left = first_valid as usize;
            let mut right = NUM_QUANT_STEPS - 1;
            let mut found = None;
            while left <= right {
                let mid = (left + right) / 2;
                if max_q_for_step(mid as u8) <= threshold {
                    found = Some(mid as u8);
                    if mid == 0 {
                        break;
                    }
                    right = mid - 1;
                } else {
                    left = mid + 1;
                }
            }
            if let Some(step) = found {
                if !ws.steps.contains(&step) {
                    ws.steps.push(step);
                }
            }
        }
    } else {
        let mut first_valid = None;
        let mut lo = 0usize;
        let mut hi = NUM_QUANT_STEPS - 1;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            if ws.eval_step(magnitudes, mid as u8).is_some() {
                first_valid = Some(mid as u8);
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
        let first_valid = first_valid.unwrap_or(0);
        ws.steps.push(first_valid);
        for threshold in [15i32, 7, 3, 1, 0] {
            let mut left = first_valid as usize;
            let mut right = NUM_QUANT_STEPS - 1;
            let mut found = None;
            while left <= right {
                let mid = (left + right) / 2;
                match ws.eval_step(magnitudes, mid as u8) {
                    Some(c) if c.max_abs_q <= threshold => {
                        found = Some(mid as u8);
                        if mid == 0 {
                            break;
                        }
                        right = mid - 1;
                    }
                    _ => left = mid + 1,
                }
            }
            if let Some(step) = found {
                if !ws.steps.contains(&step) {
                    ws.steps.push(step);
                }
            }
        }
    }
    ws.fronts.clear();
    let step_count = ws.steps.len();
    for step_idx in 0..step_count {
        let step = ws.steps[step_idx];
        if let Some(c) = ws.eval_step(magnitudes, step) {
            ws.fronts.push(c);
        }
    }
    ws.fronts.sort_by(|a, b| {
        a.bits
            .cmp(&b.bits)
            .then(a.distortion.partial_cmp(&b.distortion).unwrap_or(std::cmp::Ordering::Equal))
    });
    ws.pruned.clear();
    let mut best_dist = f64::INFINITY;
    for c in &ws.fronts {
        if c.distortion < best_dist {
            best_dist = c.distortion;
            ws.pruned.push(*c);
        }
    }
    if ws.pruned.is_empty() {
        ws.pruned.push(Candidate {
            step: 0,
            distortion: f64::INFINITY,
            bits: 0,
            max_abs_q: 0,
            reconstructed_energy: 0.0,
        });
    }
    let arc = Arc::new(ws.pruned.clone());
    if let Ok(mut guard) = mutex.lock() {
        if guard.len() >= 8192 {
            guard.clear();
        }
        guard.insert(ws.key.clone(), Arc::clone(&arc));
    }
    arc
}

/// Marginal-gain entry for the greedy allocator. Higher gain wins; equal
/// gains are resolved in favour of the lower block index, matching the
/// original linear scan.
struct GainItem {
    gain: f64,
    block: usize,
}

impl PartialEq for GainItem {
    fn eq(&self, other: &Self) -> bool {
        self.gain == other.gain && self.block == other.block
    }
}

impl Eq for GainItem {}

impl PartialOrd for GainItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GainItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        if self.gain > other.gain {
            std::cmp::Ordering::Greater
        } else if self.gain < other.gain {
            std::cmp::Ordering::Less
        } else {
            other.block.cmp(&self.block)
        }
    }
}

fn push_gain(
    heap: &mut std::collections::BinaryHeap<GainItem>,
    options: &[Candidate],
    idx: usize,
    block: usize,
) {
    if let Some(next) = options.get(idx + 1) {
        let cur = &options[idx];
        let extra = next.bits.saturating_sub(cur.bits);
        let gain = (cur.distortion - next.distortion) / (extra.max(1) as f64);
        // A NaN gain never satisfies `gain > best_gain` in the linear scan.
        if gain > -1.0 {
            heap.push(GainItem { gain, block });
        }
    }
}

/// Greedy selection over already-built Pareto frontiers.
fn select_pareto(pareto: &[Arc<Vec<Candidate>>], total_budget_bits: usize) -> Vec<Candidate> {
    let blocks = pareto.len();
    let mut idx = vec![0usize; blocks];
    let mut spent: usize = pareto.iter().map(|p| p[0].bits).sum();
    let mut heap: std::collections::BinaryHeap<GainItem> =
        std::collections::BinaryHeap::with_capacity(blocks);
    for (b, options) in pareto.iter().enumerate() {
        push_gain(&mut heap, options, 0, b);
    }
    let mut iterations = 0usize;
    while iterations < 100_000 {
        let Some(item) = heap.pop() else {
            break;
        };
        let b = item.block;
        let options = &pareto[b];
        let cur_idx = idx[b];
        let next = match options.get(cur_idx + 1) {
            Some(next) => next,
            None => continue,
        };
        let extra = next.bits.saturating_sub(options[cur_idx].bits);
        if spent + extra > total_budget_bits {
            // `spent` never decreases, so this upgrade can never fit later.
            continue;
        }
        let old_bits = options[cur_idx].bits;
        idx[b] = cur_idx + 1;
        spent = spent + options[cur_idx + 1].bits - old_bits;
        iterations += 1;
        push_gain(&mut heap, options, cur_idx + 1, b);
    }
    pareto
        .iter()
        .enumerate()
        .map(|(b, options)| options[idx[b]])
        .collect()
}

/// Greedy budget-constrained allocation over multiple band blocks. Each block
/// is assigned a Pareto-optimal quantization step; marginal distortion
/// reduction per bit is maximized until `total_budget_bits` is exhausted.
#[must_use]
pub fn allocate_blocks(
    blocks: &[Vec<f32>],
    total_budget_bits: usize,
) -> Vec<BlockQuantResult> {
    let mut ws = ParetoWorkspace::new();
    let pareto: Vec<Arc<Vec<Candidate>>> = blocks
        .iter()
        .map(|mags| block_pareto_cached(mags, &mut ws))
        .collect();
    let chosen = select_pareto(&pareto, total_budget_bits);
    chosen
        .into_iter()
        .enumerate()
        .map(|(b, c)| {
            let mut q = vec![0i32; blocks[b].len()];
            if !blocks[b].is_empty() && c.bits > 0 {
                fill_quantized(&blocks[b], &mut q, c.step);
            }
            BlockQuantResult {
                step: c.step,
                distortion: c.distortion,
                bits: c.bits,
                q,
                reconstructed_energy: c.reconstructed_energy,
            }
        })
        .collect()
}

/// Convenience floor computation exposed for the encoder path.
#[must_use]
pub fn block_floor(e_target: f32, e_noise: f32, den: f32, extra: f32) -> f32 {
    quantization_floor(e_target, e_noise, den, extra)
}

fn env_qmf_ranges(num_env: usize) -> &'static [(usize, usize)] {
    match num_env {
        1 => &[(0, 18)],
        2 => &[(0, 10), (10, 18)],
        _ => &[(0, 4), (4, 10), (10, 14), (14, 18)],
    }
}

/// Run the block-quantization / bit-allocation orchestration over one frame:
/// each channel/envelope/high-resolution SBR band block is quantized through
/// the `0x479xxx` tables and returns its reconstructed band energy.
#[must_use]
pub fn allocate_env_energies(
    rows: &[Vec<crate::sbr::qmf::QmfRow>],
    bands: &crate::sbr::bands::SbrBandTables,
    num_env: usize,
    budget_bits: usize,
) -> Vec<Vec<Vec<f32>>> {
    let ranges = env_qmf_ranges(num_env);
    let channels = rows.len();
    let n_high = bands.n_high;
    let block_capacity = ranges
        .iter()
        .map(|&(q0, q1)| q1.saturating_sub(q0))
        .max()
        .unwrap_or(0)
        * bands
            .f_high
            .windows(2)
            .map(|w| w[1].min(64).saturating_sub(w[0].min(64)))
            .max()
            .unwrap_or(0);
    let mut scratch: Vec<f32> = Vec::with_capacity(block_capacity);
    let mut ws = ParetoWorkspace::new();
    let mut pareto: Vec<Arc<Vec<Candidate>>> = Vec::new();
    let mut index_map: Vec<(usize, usize, usize)> = Vec::new();
    for ch in 0..channels {
        for (env, &(q0, q1)) in ranges.iter().enumerate() {
            for hb in 0..n_high {
                let a = bands.f_high[hb].min(64);
                let b = bands.f_high[hb + 1].min(64);
                scratch.clear();
                for row in rows[ch].iter().take(q1).skip(q0) {
                    for k in a..b {
                        let c = row[k];
                        scratch.push((c.re * c.re + c.im * c.im).sqrt());
                    }
                }
                pareto.push(block_pareto_cached(&scratch, &mut ws));
                index_map.push((ch, env, hb));
            }
        }
    }
    let selected = select_pareto(&pareto, budget_bits);
    let mut out = vec![vec![vec![0.0f32; n_high]; num_env]; channels];
    for ((ch, env, hb), res) in index_map.into_iter().zip(selected.into_iter()) {
        out[ch][env][hb] = res.reconstructed_energy;
    }
    out
}
