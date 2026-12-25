// SPDX-License-Identifier: GPL-3.0-only

//! CELT band/PVQ decoding, ported from `celt_bands.c`.
//!
//! The C code does not reconstruct PCM here; it drives the entropy decoder
//! and records parameters for the model. The port keeps the same split
//! recursion, theta decisions, PVQ pulse counts and `orec_*` context updates.

use crate::celt::cwrs::pvq_v;
use crate::celt::{
    bits2pulses, get_pulses, pulses2bits, split_threshold, CeltMode, QTHETA_OFFSET,
    QTHETA_OFFSET_TWOPHASE,
};
use crate::ec::BITRES;
use crate::hooks::{Hook, Model};
use crate::trace::site;

const BITRES_I: i32 = BITRES as i32;
const EXP2_TABLE8: [i16; 8] = [16384, 17866, 19483, 21247, 23170, 25267, 27554, 30048];

#[inline]
fn frac_mul16(a: i32, b: i32) -> i32 {
    (16384 + (a as i16 as i32) * (b as i16 as i32)) >> 15
}

fn bitexact_cos(x: i16) -> i16 {
    let tmp = (4096 + (x as i32) * (x as i32)) >> 13;
    let mut x2 = tmp as i16;
    let a = frac_mul16(-626, x2 as i32);
    let b = frac_mul16(x2 as i32, 8277 + a);
    let c = frac_mul16(x2 as i32, -7651 + b);
    x2 = ((32767 - x2 as i32) + c) as i16;
    (1 + x2 as i32) as i16
}

fn bitexact_log2tan(isin: i32, icos: i32) -> i32 {
    let lc = crate::ec::ilog(icos as u32) as i32;
    let ls = crate::ec::ilog(isin as u32) as i32;
    let icos = icos << (15 - lc);
    let isin = isin << (15 - ls);
    (ls - lc) * (1 << 11) + frac_mul16(isin, frac_mul16(isin, -2597) + 7932)
        - frac_mul16(icos, frac_mul16(icos, -2597) + 7932)
}

fn compute_qn(n: i32, b: i32, offset: i32, pulse_cap: i32, stereo: bool) -> i32 {
    let mut n2 = 2 * n - 1;
    if stereo && n == 2 {
        n2 -= 1;
    }
    let mut qb = (b + n2 * offset) / n2;
    qb = (b - pulse_cap - (4 << BITRES_I)).min(qb);
    qb = (8 << BITRES_I).min(qb);
    if qb < ((1 << BITRES_I) >> 1) {
        1
    } else {
        let qn = EXP2_TABLE8[(qb & 0x7) as usize] as i32 >> (14 - (qb >> BITRES_I));
        ((qn + 1) >> 1) << 1
    }
}

struct SplitCtx {
    delta: i32,
    itheta: i32,
    qalloc: i32,
}

struct BandCtx<'a, M: Model> {
    m: &'a CeltMode,
    i: i32,
    intensity: i32,
    tf_change: i32,
    h: &'a mut Hook<M>,
    remaining_bits: i32,
}

impl<M: Model> BandCtx<'_, M> {
    fn sync(&mut self) {
        self.h.sync_ctx();
    }
}

fn compute_theta<M: Model>(
    ctx: &mut BandCtx<'_, M>,
    n: i32,
    b: &mut i32,
    b0: i32,
    lm: i32,
    stereo: bool,
) -> SplitCtx {
    let pulse_cap = ctx.m.log_n[ctx.i as usize] as i32 + lm * (1 << BITRES_I);
    let offset = (pulse_cap >> 1)
        - if stereo && n == 2 {
            QTHETA_OFFSET_TWOPHASE
        } else {
            QTHETA_OFFSET
        };
    let mut qn = compute_qn(n, *b, offset, pulse_cap, stereo);
    if stereo && ctx.i >= ctx.intensity {
        qn = 1;
    }
    let tell = ctx.h.tell_frac() as i32;
    let mut itheta = 0;
    if qn != 1 {
        ctx.sync();
        itheta = ctx.h.theta(qn, stereo, n, b0);
        itheta = (itheta * 16384) / qn;
    } else if stereo && *b > (2 << BITRES_I) && ctx.remaining_bits > (2 << BITRES_I) {
        ctx.sync();
        ctx.h.dec_bit_logp(2, site::OREC_S_CELT_INV);
    }
    let qalloc = ctx.h.tell_frac() as i32 - tell;
    *b -= qalloc;

    let delta = if itheta == 0 {
        -16384
    } else if itheta == 16384 {
        16384
    } else {
        let imid = bitexact_cos(itheta as i16) as i32;
        let iside = bitexact_cos((16384 - itheta) as i16) as i32;
        let l2t = bitexact_log2tan(iside, imid);
        frac_mul16((n - 1) << 7, l2t)
    };

    SplitCtx {
        delta,
        itheta,
        qalloc,
    }
}

fn quant_band_n1<M: Model>(ctx: &mut BandCtx<'_, M>, stereo: bool) {
    for _ in 0..(1 + i32::from(stereo)) {
        if ctx.remaining_bits >= 1 << BITRES_I {
            ctx.sync();
            ctx.h.dec_bits(1, site::OREC_S_CELT_SIGN1);
            ctx.remaining_bits -= 1 << BITRES_I;
        }
    }
}

fn quant_partition<M: Model>(ctx: &mut BandCtx<'_, M>, n: i32, b_in: i32, b0: i32, lm: i32) {
    let m = ctx.m;
    let i = ctx.i;
    let mut b = b_in;

    if lm != -1 && b > split_threshold(m, lm, i) && n > 2 {
        let d0 = ctx.h.ctx.pdep;
        let n = n >> 1;
        let lm = lm - 1;
        let big = (b0 + 1) >> 1;

        ctx.h.ctx.p_b = b0;
        ctx.h.ctx.pb = b;
        let sctx = compute_theta(ctx, n, &mut b, b0, lm, false);
        ctx.h.ctx.pdep = d0 + 1;
        let mut delta = sctx.delta;
        let itheta = sctx.itheta;
        let qalloc = sctx.qalloc;

        if b0 > 1 && (itheta & 0x3fff) != 0 {
            if itheta > 8192 {
                delta -= delta >> (4 - lm);
            } else {
                delta = 0.min(delta + ((n << BITRES_I) >> (5 - lm)));
            }
        }
        let mut mbits = 0.max(b.min((b - delta) / 2));
        let mut sbits = b - mbits;
        ctx.remaining_bits -= qalloc;

        let mut rebalance = ctx.remaining_bits;
        let off0 = ctx.h.ctx.pvqoff;
        if mbits >= sbits {
            ctx.h.ctx.pvqoff = off0;
            quant_partition(ctx, n, mbits, big, lm);
            rebalance = mbits - (rebalance - ctx.remaining_bits);
            if rebalance > (3 << BITRES_I) && itheta != 0 {
                sbits += rebalance - (3 << BITRES_I);
            }
            ctx.h.ctx.pvqoff = off0 + n;
            quant_partition(ctx, n, sbits, big, lm);
        } else {
            ctx.h.ctx.pvqoff = off0 + n;
            quant_partition(ctx, n, sbits, big, lm);
            rebalance = sbits - (rebalance - ctx.remaining_bits);
            if rebalance > (3 << BITRES_I) && itheta != 16384 {
                mbits += rebalance - (3 << BITRES_I);
            }
            ctx.h.ctx.pvqoff = off0;
            quant_partition(ctx, n, mbits, big, lm);
        }
        ctx.h.ctx.pvqoff = off0;
        ctx.h.ctx.pdep = d0;
    } else {
        let mut q = bits2pulses(m, i, lm, b);
        let mut curr_bits = pulses2bits(m, i, lm, q);
        ctx.remaining_bits -= curr_bits;

        while ctx.remaining_bits < 0 && q > 0 {
            ctx.remaining_bits += curr_bits;
            q -= 1;
            curr_bits = pulses2bits(m, i, lm, q);
            ctx.remaining_bits -= curr_bits;
        }

        if q != 0 {
            let k = get_pulses(q);
            ctx.h.ctx.p_b = b0;
            ctx.h.ctx.pb = b;
            ctx.h.ctx.pvq_n = n;
            ctx.h.ctx.pvq_k = k;
            ctx.sync();
            ctx.h.dec_uint(pvq_v(n, k), site::OREC_S_CELT_PVQ);
        }
    }
}

fn quant_band<M: Model>(ctx: &mut BandCtx<'_, M>, n: i32, b: i32, b_in: i32, lm: i32) {
    let mut n_b = n;
    let mut big = b_in;
    let mut tf_change = ctx.tf_change;

    n_b /= big;

    if n == 1 {
        quant_band_n1(ctx, false);
        return;
    }

    let mut recombine = 0;
    if tf_change > 0 {
        recombine = tf_change;
    }
    big >>= recombine;
    n_b <<= recombine;

    while (n_b & 1) == 0 && tf_change < 0 {
        big <<= 1;
        n_b >>= 1;
        tf_change += 1;
    }

    ctx.h.ctx.pdep = 0;
    quant_partition(ctx, n, b, big, lm);
}

fn quant_band_stereo<M: Model>(ctx: &mut BandCtx<'_, M>, n: i32, b_in: i32, big: i32, lm: i32) {
    let mut b = b_in;

    if n == 1 {
        quant_band_n1(ctx, true);
        return;
    }

    ctx.h.ctx.pdep = 0;
    ctx.h.ctx.p_b = big;
    ctx.h.ctx.pb = b;
    let sctx = compute_theta(ctx, n, &mut b, big, lm, true);
    let delta = sctx.delta;
    let itheta = sctx.itheta;
    let qalloc = sctx.qalloc;

    if n == 2 {
        let mut mbits = b;
        let mut sbits = 0;
        if itheta != 0 && itheta != 16384 {
            sbits = 1 << BITRES_I;
        }
        mbits -= sbits;
        ctx.remaining_bits -= qalloc + sbits;

        if sbits != 0 {
            ctx.sync();
            ctx.h.dec_bits(1, site::OREC_S_CELT_SIDE_SIGN);
        }
        ctx.h.ctx.pvqrole = 0;
        quant_band(ctx, n, mbits, big, lm);
    } else {
        let mut mbits = 0.max(b.min((b - delta) / 2));
        let mut sbits = b - mbits;
        ctx.remaining_bits -= qalloc;

        let mut rebalance = ctx.remaining_bits;
        if mbits >= sbits {
            ctx.h.ctx.pvqrole = 0;
            quant_band(ctx, n, mbits, big, lm);
            rebalance = mbits - (rebalance - ctx.remaining_bits);
            if rebalance > (3 << BITRES_I) && itheta != 0 {
                sbits += rebalance - (3 << BITRES_I);
            }
            ctx.h.ctx.pvqrole = 1;
            quant_band(ctx, n, sbits, big, lm);
        } else {
            ctx.h.ctx.pvqrole = 1;
            quant_band(ctx, n, sbits, big, lm);
            rebalance = sbits - (rebalance - ctx.remaining_bits);
            if rebalance > (3 << BITRES_I) && itheta != 16384 {
                mbits += rebalance - (3 << BITRES_I);
            }
            ctx.h.ctx.pvqrole = 0;
            quant_band(ctx, n, mbits, big, lm);
        }
    }
}

/// `quant_all_bands`.
#[allow(clippy::too_many_arguments)]
pub fn quant_all_bands<M: Model>(
    m: &CeltMode,
    start: i32,
    end: i32,
    c: i32,
    pulses: &[i32],
    short_blocks: bool,
    spread: i32,
    dual_stereo_in: i32,
    intensity: i32,
    tf_res: &[i32],
    total_bits: i32,
    balance_in: i32,
    h: &mut Hook<M>,
    lm: i32,
    coded_bands: i32,
    ch: i32,
) {
    let mm = 1 << lm;
    let big = if short_blocks { mm } else { 1 };
    let mut balance = balance_in;
    let mut dual_stereo = dual_stereo_in;

    {
        let base = h.ctx_mut();
        base.ch = ch;
        base.spread = spread;
        base.c = c;
        base.lm = lm;
    }
    let mut ctx = BandCtx {
        m,
        i: start,
        intensity,
        tf_change: 0,
        h,
        remaining_bits: 0,
    };
    ctx.h.ctx.frame += 1;

    for i in start..end {
        ctx.i = i;
        ctx.h.ctx.band = i;
        ctx.h.ctx.band1 = i;
        ctx.h.ctx.lm = lm;
        ctx.h.ctx.tfc = tf_res[i as usize];

        let n = mm * (m.ebands[i as usize + 1] - m.ebands[i as usize]) as i32;
        let tell = ctx.h.tell_frac() as i32;

        if i != start {
            balance -= tell;
        }
        let remaining_bits = total_bits - tell - 1;
        ctx.remaining_bits = remaining_bits;
        let b = if i < coded_bands {
            let curr_balance = balance / 3.min(coded_bands - i);
            0.max(16383.min((remaining_bits + 1).min(pulses[i as usize] + curr_balance)))
        } else {
            0
        };

        ctx.tf_change = tf_res[i as usize];

        if dual_stereo != 0 && i == intensity {
            dual_stereo = 0;
        }
        ctx.h.ctx.pvqoff = 0;
        if dual_stereo != 0 {
            ctx.h.ctx.pvqrole = 2;
            quant_band(&mut ctx, n, b / 2, big, lm);
            ctx.h.ctx.pvqrole = 3;
            quant_band(&mut ctx, n, b / 2, big, lm);
        } else {
            ctx.h.ctx.pvqrole = 0;
            if c == 2 {
                quant_band_stereo(&mut ctx, n, b, big, lm);
            } else {
                quant_band(&mut ctx, n, b, big, lm);
            }
        }
        balance += pulses[i as usize] + tell;
    }
}
