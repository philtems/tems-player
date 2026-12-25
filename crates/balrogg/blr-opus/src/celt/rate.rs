// SPDX-License-Identifier: GPL-3.0-only

//! CELT bit allocation, ported from `celt_rate.c`.
//!
//! `compute_allocation` is the decoder-side counterpart of the encoder's
//! rate allocation. The only entropy operations it performs are the skip
//! flag, the intensity boundary and the dual-stereo flag, so it reads through
//! a small [`BitReader`] trait: [`EcCtx`] for plain decoding and
//! [`Hook`](crate::hooks::Hook) for the instrumented balrogg path.

use crate::celt::{CeltMode, FINE_OFFSET, MAX_FINE_BITS};
use crate::ec::{EcCtx, BITRES};
use crate::hooks::{Hook, Model};
use crate::trace::site;

/// Maximum number of CELT bands in one frame.
pub const CELT_MAX_BANDS: usize = 21;
const ALLOC_STEPS: i32 = 6;

const LOG2_FRAC_TABLE: [u8; 24] = [
    0, 8, 13, 16, 19, 21, 23, 24, 26, 27, 28, 29, 30, 31, 32, 32, 33, 34, 34, 35, 36, 36, 37, 37,
];

/// Entropy operations needed by the allocator.
pub trait BitReader {
    /// Read one bit with a `1/2^logp` model.
    fn bit_logp(&mut self, logp: u32, site: i32) -> bool;
    /// Read a uniform value in `[0, ft)`.
    fn uint(&mut self, ft: u32, site: i32) -> u32;
    /// Update the model band context before a skip bit.
    fn set_band(&mut self, _band: i32) {}
}

impl BitReader for EcCtx {
    fn bit_logp(&mut self, logp: u32, _site: i32) -> bool {
        self.dec_bit_logp(logp)
    }

    fn uint(&mut self, ft: u32, _site: i32) -> u32 {
        self.dec_uint(ft)
    }
}

impl<M: Model> BitReader for Hook<M> {
    fn bit_logp(&mut self, logp: u32, site: i32) -> bool {
        self.dec_bit_logp(logp, site)
    }

    fn uint(&mut self, ft: u32, site: i32) -> u32 {
        self.dec_uint(ft, site)
    }
    fn set_band(&mut self, band: i32) {
        self.ctx_mut().band = band;
        self.sync_ctx();
    }
}

/// Result of [`compute_allocation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allocation {
    /// Number of coded bands.
    pub coded_bands: i32,
    /// Leftover bits carried to the next frame.
    pub balance: i32,
    /// Intensity boundary.
    pub intensity: i32,
    /// Whether dual stereo is used.
    pub dual_stereo: i32,
    /// Pulse budget per band.
    pub pulses: [i32; CELT_MAX_BANDS],
    /// Fine-energy bits per band.
    pub ebits: [i32; CELT_MAX_BANDS],
    /// Fine-energy priority per band.
    pub fine_priority: [i32; CELT_MAX_BANDS],
}

#[inline]
fn udiv(n: i32, d: i32) -> i32 {
    (n as u32 / d as u32) as i32
}

/// `clt_compute_allocation`.
#[allow(clippy::too_many_arguments)]
pub fn compute_allocation<E: BitReader>(
    m: &CeltMode,
    start: i32,
    end: i32,
    offsets: &[i32],
    cap: &[i32],
    alloc_trim: i32,
    total_in: i32,
    c: i32,
    lm: i32,
    ec: &mut E,
) -> Allocation {
    let len = m.nb_ebands;
    let mut total = total_in.max(0);
    let mut skip_start = start;
    let skip_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
    total -= skip_rsv;
    let mut intensity_rsv = 0;
    let mut dual_stereo_rsv = 0;
    if c == 2 {
        intensity_rsv = LOG2_FRAC_TABLE[(end - start) as usize] as i32;
        if intensity_rsv > total {
            intensity_rsv = 0;
        } else {
            total -= intensity_rsv;
            dual_stereo_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
            total -= dual_stereo_rsv;
        }
    }

    let mut thresh = [0i32; CELT_MAX_BANDS];
    let mut trim_offset = [0i32; CELT_MAX_BANDS];
    for j in start..end {
        let jj = j as usize;
        let n = (m.ebands[jj + 1] - m.ebands[jj]) as i32;
        let a = c << BITRES;
        let b = ((3 * n) << lm << BITRES) >> 4;
        thresh[jj] = a.max(b);
        // The C expression is signed; keep the arithmetic shift semantics.
        trim_offset[jj] =
            (c * n * (alloc_trim - 5 - lm) * (end - j - 1) * (1 << (lm + BITRES as i32))) >> 6;
        if (n << lm) == 1 {
            trim_offset[jj] -= c << BITRES;
        }
    }

    let mut lo = 1;
    let mut hi = m.nb_alloc_vectors - 1;
    while lo <= hi {
        let mid = (lo + hi) >> 1;
        let mut done = false;
        let mut psum = 0i32;
        for j in (start..end).rev() {
            let jj = j as usize;
            let n = (m.ebands[jj + 1] - m.ebands[jj]) as i32;
            let mut bitsj = (c * n * m.alloc_vectors[(mid * len + j) as usize] as i32) << lm >> 2;
            if bitsj > 0 {
                bitsj = 0.max(bitsj + trim_offset[jj]);
            }
            bitsj += offsets[jj];
            if bitsj >= thresh[jj] || done {
                done = true;
                psum += bitsj.min(cap[jj]);
            } else if bitsj >= c << BITRES {
                psum += c << BITRES;
            }
        }
        if psum > total {
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
    }
    hi = lo;
    lo -= 1;

    let mut bits1 = [0i32; CELT_MAX_BANDS];
    let mut bits2 = [0i32; CELT_MAX_BANDS];
    for j in start..end {
        let jj = j as usize;
        let n = (m.ebands[jj + 1] - m.ebands[jj]) as i32;
        let mut b1 = (c * n * m.alloc_vectors[(lo * len + j) as usize] as i32) << lm >> 2;
        let mut b2 = if hi >= m.nb_alloc_vectors {
            cap[jj]
        } else {
            (c * n * m.alloc_vectors[(hi * len + j) as usize] as i32) << lm >> 2
        };
        if b1 > 0 {
            b1 = 0.max(b1 + trim_offset[jj]);
        }
        if b2 > 0 {
            b2 = 0.max(b2 + trim_offset[jj]);
        }
        if lo > 0 {
            b1 += offsets[jj];
        }
        b2 += offsets[jj];
        if offsets[jj] > 0 {
            skip_start = j;
        }
        b2 = 0.max(b2 - b1);
        bits1[jj] = b1;
        bits2[jj] = b2;
    }

    interp_bits2pulses(
        m,
        start,
        end,
        skip_start,
        &bits1,
        &bits2,
        &thresh,
        cap,
        total,
        skip_rsv,
        &mut intensity_rsv,
        dual_stereo_rsv,
        c,
        lm,
        ec,
    )
}

#[allow(clippy::too_many_arguments)]
fn interp_bits2pulses<E: BitReader>(
    m: &CeltMode,
    start: i32,
    end: i32,
    skip_start: i32,
    bits1: &[i32; CELT_MAX_BANDS],
    bits2: &[i32; CELT_MAX_BANDS],
    thresh: &[i32; CELT_MAX_BANDS],
    cap: &[i32],
    mut total: i32,
    skip_rsv: i32,
    intensity_rsv: &mut i32,
    dual_stereo_rsv: i32,
    c: i32,
    lm: i32,
    ec: &mut E,
) -> Allocation {
    let alloc_floor = c << BITRES;
    let stereo = c - 1;
    let log_m = lm << BITRES;

    let mut lo = 0;
    let mut hi = 1 << ALLOC_STEPS;
    for _ in 0..ALLOC_STEPS {
        let mid = (lo + hi) >> 1;
        let mut psum = 0;
        let mut done = false;
        for j in (start..end).rev() {
            let jj = j as usize;
            let tmp = bits1[jj] + ((mid * bits2[jj]) >> ALLOC_STEPS);
            if tmp >= thresh[jj] || done {
                done = true;
                psum += tmp.min(cap[jj]);
            } else if tmp >= alloc_floor {
                psum += alloc_floor;
            }
        }
        if psum > total {
            hi = mid;
        } else {
            lo = mid;
        }
    }

    let mut psum = 0;
    let mut bits = [0i32; CELT_MAX_BANDS];
    let mut done = false;
    for j in (start..end).rev() {
        let jj = j as usize;
        let mut tmp = bits1[jj] + ((lo * bits2[jj]) >> ALLOC_STEPS);
        if tmp < thresh[jj] && !done {
            tmp = if tmp >= alloc_floor { alloc_floor } else { 0 };
        } else {
            done = true;
        }
        tmp = tmp.min(cap[jj]);
        bits[jj] = tmp;
        psum += tmp;
    }

    let mut coded_bands = end;
    let mut j;
    loop {
        j = coded_bands - 1;
        if j <= skip_start {
            total += skip_rsv;
            break;
        }
        let jj = j as usize;
        let left = total - psum;
        let percoeff = udiv(
            left,
            (m.ebands[coded_bands as usize] - m.ebands[start as usize]) as i32,
        );
        let left =
            left - (m.ebands[coded_bands as usize] - m.ebands[start as usize]) as i32 * percoeff;
        let rem = 0.max(left - (m.ebands[jj] - m.ebands[start as usize]) as i32);
        let band_width = (m.ebands[coded_bands as usize] - m.ebands[jj]) as i32;
        let mut band_bits = bits[jj] + percoeff * band_width + rem;
        if band_bits >= thresh[jj].max(alloc_floor + (1 << BITRES)) {
            ec.set_band(j);
            if ec.bit_logp(1, site::OREC_S_CELT_SKIP) {
                break;
            }
            psum += 1 << BITRES;
            band_bits -= 1 << BITRES;
        }
        psum -= bits[jj] + *intensity_rsv;
        if *intensity_rsv > 0 {
            *intensity_rsv = LOG2_FRAC_TABLE[(j - start) as usize] as i32;
        }
        psum += *intensity_rsv;
        if band_bits >= alloc_floor {
            psum += alloc_floor;
            bits[jj] = alloc_floor;
        } else {
            bits[jj] = 0;
        }
        coded_bands -= 1;
    }

    debug_assert!(coded_bands > start);

    let intensity = if *intensity_rsv > 0 {
        start
            + ec.uint(
                (coded_bands + 1 - start) as u32,
                site::OREC_S_CELT_INTENSITY,
            ) as i32
    } else {
        0
    };
    let mut dual_stereo = 0;
    if intensity <= start {
        total += dual_stereo_rsv;
    }
    if dual_stereo_rsv > 0 && intensity > start {
        dual_stereo = i32::from(ec.bit_logp(1, site::OREC_S_CELT_DUAL));
    }

    let mut left = total - psum;
    let percoeff = udiv(
        left,
        (m.ebands[coded_bands as usize] - m.ebands[start as usize]) as i32,
    );
    left -= (m.ebands[coded_bands as usize] - m.ebands[start as usize]) as i32 * percoeff;

    for j in start..coded_bands {
        bits[j as usize] += percoeff * (m.ebands[j as usize + 1] - m.ebands[j as usize]) as i32;
    }
    for j in start..coded_bands {
        let tmp = left.min((m.ebands[j as usize + 1] - m.ebands[j as usize]) as i32);
        bits[j as usize] += tmp;
        left -= tmp;
    }

    let mut balance = 0;
    let mut ebits = [0i32; CELT_MAX_BANDS];
    let mut fine_priority = [0i32; CELT_MAX_BANDS];

    for j in start..coded_bands {
        let jj = j as usize;
        let n0 = (m.ebands[jj + 1] - m.ebands[jj]) as i32;
        let n = n0 << lm;
        let bit = bits[jj] + balance;

        let mut excess;
        if n > 1 {
            excess = 0.max(bit - cap[jj]);
            bits[jj] = bit - excess;
            let den = c * n
                + if c == 2 && n > 2 && dual_stereo == 0 && j < intensity {
                    1
                } else {
                    0
                };
            let nc_log_n = den * (m.log_n[jj] as i32 + log_m);
            let mut offset = (nc_log_n >> 1) - den * FINE_OFFSET;
            if n == 2 {
                offset += den << BITRES >> 2;
            }
            if bits[jj] + offset < (den * 2) << BITRES {
                offset += nc_log_n >> 2;
            } else if bits[jj] + offset < (den * 3) << BITRES {
                offset += nc_log_n >> 3;
            }
            ebits[jj] = 0.max(bits[jj] + offset + (den << (BITRES - 1)));
            ebits[jj] = udiv(ebits[jj], den) >> BITRES;
            if c * ebits[jj] > (bits[jj] >> BITRES) {
                ebits[jj] = bits[jj] >> stereo >> BITRES;
            }
            ebits[jj] = ebits[jj].min(MAX_FINE_BITS);
            fine_priority[jj] = i32::from(ebits[jj] * (den << BITRES) >= bits[jj] + offset);
            bits[jj] -= (c * ebits[jj]) << BITRES;
        } else {
            excess = 0.max(bit - (c << BITRES));
            bits[jj] = bit - excess;
            ebits[jj] = 0;
            fine_priority[jj] = 1;
        }

        if excess > 0 {
            let extra_fine = (excess >> (stereo + BITRES as i32)).min(MAX_FINE_BITS - ebits[jj]);
            ebits[jj] += extra_fine;
            let extra_bits = (extra_fine * c) << BITRES;
            fine_priority[jj] = i32::from(extra_bits >= excess - balance);
            excess -= extra_bits;
        }
        balance = excess;
    }

    let mut bits_out = bits;
    for jj in coded_bands..end {
        let j = jj as usize;
        ebits[j] = bits[j] >> stereo >> BITRES;
        debug_assert_eq!((c * ebits[j]) << BITRES, bits[j]);
        bits_out[j] = 0;
        fine_priority[j] = i32::from(ebits[j] < 1);
    }

    Allocation {
        coded_bands,
        balance,
        intensity,
        dual_stereo,
        pulses: bits_out,
        ebits,
        fine_priority,
    }
}
