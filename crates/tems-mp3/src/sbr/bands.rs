//! SBR frequency band table construction (header-derived).
//!
//! Port of the validated model in `tools/sbr_band_tables.py`: `k0` / `k2`,
//! `f_master`, `f_high`, the reduced-resolution table, noise groups and
//! limiter groups for mp3PRO's 64-band QMF output.

use crate::error::{Error, Result};
use crate::mp3pro::SbrHeader;
use crate::sbr::tables::START_FREQ_TABLE;

/// Derived SBR band boundaries for one stream header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SbrBandTables {
    pub k0: usize,
    pub k2: usize,
    pub f_master: Vec<usize>,
    pub n_master: usize,
    pub f_high: Vec<usize>,
    pub n_high: usize,
    pub f_reduced: Vec<usize>,
    pub n_reduced: usize,
    pub f_noise: Vec<usize>,
    pub n_noise_bands: usize,
    pub f_limiter_relative: Vec<usize>,
    pub n_limiter_bands: usize,
    /// `2 * N_red - N_high` (low-resolution -> high-resolution mapping offset).
    pub offset_low_to_high: i32,
}

impl SbrBandTables {
    /// Build all SBR band tables from an SBR header and the output sample rate.
    pub fn from_header(header: &SbrHeader, output_sr: u32) -> Result<Self> {
        let (k0, k2) = compute_k0_k2(
            64,
            output_sr,
            usize::from(header.start_freq),
            usize::from(header.stop_freq),
        )?;
        let f_master = build_f_master(
            k0,
            k2,
            usize::from(header.freq_scale),
            usize::from(header.alter_scale),
        )?;
        let n_master = f_master.len() - 1;
        let xover = usize::from(header.xover_band);
        if xover >= n_master.max(1) {
            return Err(Error::Mp3Pro(format!(
                "bs_xover_band {xover} >= N_master {n_master}"
            )));
        }
        let f_high = f_master[xover..].to_vec();
        let n_high = f_high.len() - 1;
        let f_reduced = reduce_freq_resolution(&f_high);
        let n_reduced = f_reduced.len() - 1;
        if n_reduced == 0 || n_reduced > 24 {
            return Err(Error::Mp3Pro(format!(
                "N_reduced {n_reduced} outside 1..=24"
            )));
        }
        if f_reduced[0] > 32 {
            return Err(Error::Mp3Pro(format!(
                "f_reduced[0]={} exceeds 32 QMF bands",
                f_reduced[0]
            )));
        }
        if f_reduced[0] >= f_reduced[n_reduced] {
            return Err(Error::Mp3Pro(
                "f_reduced[0] must be below f_reduced[N_reduced]".into(),
            ));
        }
        let n_noise_bands = num_noise_bands(&f_reduced, usize::from(header.noise_bands))?;
        let f_noise = group_edges(&f_reduced, n_reduced, n_noise_bands)?;
        let (n_limiter_bands, f_limiter_relative) =
            limiter_edges(&f_reduced, usize::from(header.limiter_bands))?;
        let offset_low_to_high = 2 * n_reduced as i32 - n_high as i32;
        Ok(Self {
            k0,
            k2,
            f_master,
            n_master,
            f_high,
            n_high,
            f_reduced,
            n_reduced,
            f_noise,
            n_noise_bands,
            f_limiter_relative,
            n_limiter_bands,
            offset_low_to_high,
        })
    }

    /// Absolute QMF band range used by the synthesis filterbank:
    /// `(start_band, end_band)` inclusive-exclusive.
    pub fn synthesis_band_range(&self) -> (usize, usize) {
        (self.f_reduced[0], self.f_reduced[self.n_reduced])
    }

    /// Return the high-resolution band index containing absolute QMF band `k`.
    pub fn high_band_for_qmf_band(&self, k: usize) -> Option<usize> {
        if self.n_high == 0 {
            return None;
        }
        for j in 0..self.n_high {
            if k >= self.f_high[j] && k < self.f_high[j + 1] {
                return Some(j);
            }
        }
        None
    }

    /// Return the noise-band index containing absolute QMF band `k`.
    pub fn noise_band_for_qmf_band(&self, k: usize) -> Option<usize> {
        if self.n_noise_bands == 0 {
            return None;
        }
        for j in 0..self.n_noise_bands {
            if k >= self.f_noise[j] && k < self.f_noise[j + 1] {
                return Some(j);
            }
        }
        None
    }
}

fn round_pos(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

fn k0_start(num_qmf_bands: usize, output_sr: u32, start_freq: usize) -> Result<usize> {
    if start_freq >= START_FREQ_TABLE.len() {
        return Err(Error::Mp3Pro(format!(
            "invalid bs_start_freq {start_freq}"
        )));
    }
    let factor = if output_sr >= 32_000 {
        if output_sr >= 64_000 { 10_000.0 } else { 8_000.0 }
    } else {
        6_000.0
    };
    let base = round_pos(factor * num_qmf_bands as f64 / f64::from(output_sr));
    Ok((base + START_FREQ_TABLE[start_freq] as i64).max(0) as usize)
}

fn base_max_band(num_qmf_bands: usize, output_sr: u32) -> i64 {
    let factor = if output_sr >= 32_000 {
        if output_sr >= 64_000 { 20_000.0 } else { 16_000.0 }
    } else {
        12_000.0
    };
    round_pos(factor * num_qmf_bands as f64 / f64::from(output_sr))
}

fn k2_stop(num_qmf_bands: usize, output_sr: u32, stop_freq: usize) -> i64 {
    let v21 = base_max_band(num_qmf_bands, output_sr);
    if v21 <= 0 {
        return 0;
    }
    let mut vals = [0i64; 14];
    for (k, slot) in vals.iter_mut().enumerate() {
        let p = (k as f64) / 13.0;
        *slot = round_pos((64.0 / v21 as f64).powf(p) * v21 as f64);
    }
    let mut diffs: Vec<i64> = vals.windows(2).map(|w| w[1] - w[0]).collect();
    diffs.sort_unstable();
    let take = stop_freq.min(diffs.len());
    v21 + diffs[..take].iter().sum::<i64>()
}

pub fn compute_k0_k2(
    num_qmf_bands: usize,
    output_sr: u32,
    bs_start_freq: usize,
    bs_stop_freq: usize,
) -> Result<(usize, usize)> {
    let k0 = k0_start(num_qmf_bands, output_sr, bs_start_freq)?;
    let k2_raw = if bs_stop_freq >= 14 {
        if bs_stop_freq == 14 {
            2 * k0 as i64
        } else {
            3 * k0 as i64
        }
    } else {
        k2_stop(num_qmf_bands, output_sr, bs_stop_freq)
    };
    let k2 = (k2_raw.max(0) as usize).min(num_qmf_bands);
    if k2 <= k0 || k2 - k0 > 48 {
        return Err(Error::Mp3Pro(format!(
            "invalid SBR band range k0={k0}, k2={k2} (N_master must be 1..=48)"
        )));
    }
    Ok((k0, k2))
}

fn edges_from_deltas(start: i64, deltas: &[i64]) -> Vec<usize> {
    let mut out = Vec::with_capacity(deltas.len() + 1);
    let mut cur = start;
    out.push(cur.max(0) as usize);
    for &d in deltas {
        cur += d;
        out.push(cur.max(0) as usize);
    }
    out
}

pub fn build_f_master(
    k0: usize,
    k2: usize,
    bs_freq_scale: usize,
    bs_alter_scale: usize,
) -> Result<Vec<usize>> {
    if bs_freq_scale == 0 {
        let step = if bs_alter_scale != 0 { 2i64 } else { 1i64 };
        let n = if bs_alter_scale != 0 {
            2 * round_pos((k2 as f64 - k0 as f64) * 0.25)
        } else {
            2 * ((k2 as f64 - k0 as f64) * 0.5).trunc() as i64
        };
        if n < 1 {
            return Err(Error::Mp3Pro("empty f_master table".into()));
        }
        let n = n as usize;
        let mut deltas = vec![step; n];
        let mut v64 = k2 as i64 - step * n as i64 - k0 as i64;
        let mut idx: isize = if v64 < 0 {
            -1
        } else if v64 > 0 {
            n as isize - 1
        } else {
            0
        };
        let v7 = match v64.cmp(&0) {
            std::cmp::Ordering::Less => 1i64,
            std::cmp::Ordering::Greater => -1i64,
            std::cmp::Ordering::Equal => 0,
        };
        while v7 != 0 && v64 != 0 && idx >= 0 && (idx as usize) < n {
            deltas[idx as usize] -= v7;
            idx += v7 as isize;
            v64 += v7;
        }
        return Ok(edges_from_deltas(k0 as i64, &deltas));
    }

    let v86 = match bs_freq_scale {
        1 => 12.0,
        2 => 10.0,
        _ => 8.0,
    };
    let v9 = if bs_alter_scale != 0 { 1.3 } else { 1.0 };
    let ratio = k2 as f64 / k0 as f64;
    let ratio_f32 = (ratio as f32) as f64;

    if ratio <= 2.2449 {
        let n = 2 * round_pos(ratio_f32.log2() * v86 / 2.0);
        if n <= 0 {
            return Err(Error::Mp3Pro("empty f_master table".into()));
        }
        let n = n as usize;
        let mut deltas = Vec::with_capacity(n);
        let mut prev = k0 as i64;
        for i in 1..=n {
            let cur = round_pos(ratio_f32.powf(i as f64 / n as f64) * k0 as f64);
            deltas.push(cur - prev);
            prev = cur;
        }
        deltas.sort_unstable();
        return Ok(edges_from_deltas(k0 as i64, &deltas));
    }

    let n1 = v86 as usize;
    let n2 = (2 * round_pos((k2 as f64 / (2.0 * k0 as f64)).log2() * v86 / (2.0 * v9))) as usize;
    let ratio2 = ((2.0 * k0 as f64) / (k0 as f32 as f64)) as f32 as f64;
    let second_ratio_f32 = ((k2 as f64) / (2.0 * k0 as f64)) as f32 as f64;
    let mut d1 = Vec::with_capacity(n1);
    let mut prev = k0 as i64;
    for i in 1..=n1 {
        let cur = round_pos(ratio2.powf(i as f64 / n1 as f64) * k0 as f64);
        d1.push(cur - prev);
        prev = cur;
    }
    d1.sort_unstable();
    let mut d2 = Vec::with_capacity(n2);
    if n2 > 0 {
        let mut prev2 = 2 * k0 as i64;
        for j in 1..=n2 {
            let cur = round_pos(
                second_ratio_f32.powf(j as f64 / n2 as f64) * (2 * k0) as f64,
            );
            d2.push(cur - prev2);
            prev2 = cur;
        }
        d2.sort_unstable();
    }
    if !d1.is_empty() && !d2.is_empty() && d1[d1.len() - 1] > d2[0] {
        let mut diff = d1[d1.len() - 1] - d2[0];
        let max_shift = d2[d2.len() - 1] - d2[0];
        if diff > max_shift / 2 {
            diff = max_shift / 2;
        }
        d2[0] += diff;
        let last = d2.len() - 1;
        d2[last] -= diff;
        d2.sort_unstable();
    }
    let mut edges = edges_from_deltas(k0 as i64, &d1);
    if edges.is_empty() {
        edges.push(k0);
    }
    let last_idx = edges.len() - 1;
    edges[last_idx] = 2 * k0;
    for d in d2 {
        let next = edges[edges.len() - 1] as i64 + d;
        edges.push(next.max(0) as usize);
    }
    Ok(edges)
}

fn reduce_freq_resolution(f_high: &[usize]) -> Vec<usize> {
    let n = f_high.len().saturating_sub(1);
    if n == 0 {
        return vec![f_high.first().copied().unwrap_or(0)];
    }
    if n % 2 == 1 {
        let count = (n + 1) / 2;
        let mut out = Vec::with_capacity(count + 1);
        out.push(f_high[0]);
        let mut result = 1usize;
        let mut idx = 1usize;
        loop {
            result += 1;
            if idx < f_high.len() {
                out.push(f_high[idx]);
            }
            idx += 2;
            if result > count {
                break;
            }
        }
        out.truncate(count + 1);
        out
    } else {
        let count = n / 2;
        let mut out = Vec::with_capacity(count + 1);
        let mut result = 0usize;
        let mut idx = 0usize;
        loop {
            result += 1;
            if idx < f_high.len() {
                out.push(f_high[idx]);
            }
            idx += 2;
            if result > count {
                break;
            }
        }
        out.truncate(count + 1);
        out
    }
}

fn group_edges(src_edges: &[usize], n_src_bands: usize, target_bands: usize) -> Result<Vec<usize>> {
    if target_bands == 0 {
        return Err(Error::Mp3Pro("target_bands must be positive".into()));
    }
    let mut v4 = n_src_bands;
    let mut a2 = target_bands;
    let mut cum = Vec::with_capacity(target_bands + 1);
    cum.push(0usize);
    while v4 > 0 && a2 > 0 {
        let q = v4 / a2;
        v4 -= q;
        a2 -= 1;
        cum.push(cum[cum.len() - 1] + q);
    }
    if cum[cum.len() - 1] != n_src_bands {
        return Err(Error::Mp3Pro("incomplete SBR band grouping".into()));
    }
    Ok(cum
        .into_iter()
        .filter_map(|c| src_edges.get(c).copied())
        .collect())
}

fn num_noise_bands(f_reduced: &[usize], bs_noise_bands: usize) -> Result<usize> {
    let n = f_reduced.len().saturating_sub(1);
    if bs_noise_bands == 0 || n == 0 {
        return Ok(1);
    }
    let first = f_reduced[0] as f64;
    let last = f_reduced[n] as f64;
    let v = round_pos((last / first).log2() * bs_noise_bands as f64);
    if v == 0 {
        return Ok(1);
    }
    if v > 5 {
        return Err(Error::Mp3Pro(format!(
            "SBR noise band count {v} exceeds 5"
        )));
    }
    Ok(v as usize)
}

fn limiter_edges(f_reduced: &[usize], bs_limiter_bands: usize) -> Result<(usize, Vec<usize>)> {
    let n = f_reduced.len().saturating_sub(1);
    if n == 0 {
        return Ok((0, Vec::new()));
    }
    let first = f_reduced[0] as f64;
    let last = f_reduced[n] as f64;
    let factor = crate::sbr::tables::LIMITER_BANDS_FACTOR
        [bs_limiter_bands.min(3)];
    let num = round_pos((last / first).log2() * factor).clamp(1, 12) as usize;
    let mut edges = group_edges(f_reduced, n, num)?;
    let first_abs = f_reduced[0];
    for e in &mut edges {
        *e = e.saturating_sub(first_abs);
    }
    Ok((num, edges))
}
