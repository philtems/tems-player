// SPDX-License-Identifier: GPL-3.0-only

//! The `oz` side coder (`src/opus/fast.c`).
//!
//! `oz` replaces most of the adaptive model with a fixed set of small
//! binary contexts, and keeps the raw bits it cannot model in a second
//! archive stream.

use std::collections::HashMap;

use crate::trace::{site, Op};

use super::core;
use super::{bkt_k, bkt_n, Balrogg, NB};

const ZL_COARSE: i32 = 60;
const ZL_FINE: i32 = 120;
const ZL_THETA: i32 = 120;
const ZL_SIDE: i32 = 120;
const ZL_SPLIT: i32 = 255;
const ZT_C: usize = 16;
const ZP_DMAX: usize = 6;

#[derive(Clone, Copy, Default)]
pub(crate) struct Zc {
    pub p: u16,
    pub n: u8,
}

struct ZTable {
    #[allow(dead_code)]
    pdf: usize,
    #[allow(dead_code)]
    ftb: u32,
    #[allow(dead_code)]
    sig: u32,
    #[allow(dead_code)]
    n: usize,
    slots: [u32; ZT_C],
}

#[derive(Default)]
pub(crate) struct RawBits {
    enc: bool,
    data: Vec<u8>,
    pos: usize,
    acc: u64,
    n: i32,
    out: Vec<u8>,
}

impl RawBits {
    fn finish(&mut self) -> Vec<u8> {
        if self.enc {
            while self.n > 0 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.n -= 8;
            }
            self.out.push(0);
        }
        std::mem::take(&mut self.out)
    }
}

pub(crate) struct Oz {
    za: Vec<Zc>,
    zt_tab: Vec<ZTable>,
    zt_hash: HashMap<(usize, u32, u32), usize>,
    uint: Vec<u32>,
    bits: Vec<u32>,
    bit: Vec<Zc>,
    zero: Vec<Zc>,
    sign: Vec<Zc>,
    mag: Vec<Zc>,
    esc: [Zc; 16],
    fine: Vec<u32>,
    fin: Vec<Zc>,
    dyn_: Vec<Zc>,
    theta: Vec<u32>,
    rep: Vec<Zc>,
    zp_row: Vec<u32>,
    zp_k: Vec<u32>,
    zq: Vec<Zc>,
    zq_ix: Vec<u32>,
    pub(crate) zs_hist: [u8; 73],
    zs_frame: i32,
    zs_ltf: i32,
    zs_tf: [i32; NB],
    zs_ptf: [i32; NB],
    zcum: Vec<u32>,
    zr_rcp: [u16; 257],
    zr_ucum: [u32; 257],
    pub(crate) zr: RawBits,
    zw_y: Vec<i32>,
    zw_pos: i32,
    zw_n: i32,
    zw_k: i32,
    zw_i: u32,
    zl_a: i32,
    zl_k: i32,
    zl_i: u32,
}

impl Default for Oz {
    fn default() -> Self {
        Self {
            za: Vec::new(),
            zt_tab: Vec::new(),
            zt_hash: HashMap::new(),
            uint: Vec::new(),
            bits: Vec::new(),
            bit: Vec::new(),
            zero: Vec::new(),
            sign: Vec::new(),
            mag: Vec::new(),
            esc: [Zc::default(); 16],
            fine: Vec::new(),
            fin: Vec::new(),
            dyn_: Vec::new(),
            theta: Vec::new(),
            rep: Vec::new(),
            zp_row: Vec::new(),
            zp_k: Vec::new(),
            zq: Vec::new(),
            zq_ix: Vec::new(),
            zs_hist: [0; 73],
            zs_frame: -1,
            zs_ltf: 0,
            zs_tf: [0; NB],
            zs_ptf: [0; NB],
            zcum: Vec::new(),
            zr_rcp: [0; 257],
            zr_ucum: [0; 257],
            zr: RawBits::default(),
            zw_y: Vec::new(),
            zw_pos: 0,
            zw_n: 0,
            zw_k: 0,
            zw_i: 0,
            zl_a: 0,
            zl_k: 0,
            zl_i: 0,
        }
    }
}

impl Oz {
    fn new() -> Self {
        let mut o = Self::default();
        for i in 0..=256usize {
            o.zr_ucum[i] = i as u32;
            let q = (65536u64 * 256 + (256 + i as u64) / 2) / (256 + i as u64);
            o.zr_rcp[i] = q.min(65535) as u16;
        }
        o.za = vec![Zc::default()];
        o.uint = vec![0; 73 * 65 * 16];
        o.bits = vec![0; 73 * 9 * 16];
        o.bit = vec![Zc::default(); 73 * 16 * 16];
        o.zero = vec![Zc::default(); 2 * 4 * NB * 2 * 5 * 5 * 5 * 6];
        o.sign = vec![Zc::default(); 2 * 4 * NB * 2 * 5 * 5 * 5 * 6];
        o.mag = vec![Zc::default(); 2 * 4 * 12 * 5 * 4 * 5 * 6];
        o.fine = vec![0; 9 * 2 * 5 * 5 * 4];
        o.fin = vec![Zc::default(); 2 * 9 * 8];
        o.dyn_ = vec![Zc::default(); 19 * 2];
        o.theta = vec![0; 3 * 257 * 9 * 8];
        o.rep = vec![Zc::default(); NB * 8 * 8];
        o.zp_row = vec![0; ZP_DMAX * 2 * 21 * (super::cwrs::CW_N + 1)];
        o.zp_k = vec![0];
        o.zq = Vec::new();
        o.zq_ix = vec![0; (super::cwrs::CW_N + 1) * (super::cwrs::CW_N + 1)];
        o.zcum = vec![0; 1030];
        o.zw_y = vec![0; super::cwrs::CW_N + 2];
        o
    }

    pub(crate) fn reset(&mut self) {
        let zr = std::mem::take(&mut self.zr);
        let zr = if zr.enc {
            RawBits {
                enc: true,
                ..RawBits::default()
            }
        } else {
            zr
        };
        *self = Self::new();
        self.zr = zr;
    }
}

fn zi(it: i32, lm: i32, bz: i32, c: i32, dq: i32, bq: i32, pq: i32, xq: i32) -> usize {
    ((((((it * 4 + lm) as usize * NB + bz as usize) * 2 + c as usize) * 5 + dq as usize) * 5
        + bq as usize)
        * 5
        + pq as usize)
        * 6
        + xq as usize
}

fn zm(it: i32, lm: i32, j: i32, dq: i32, bg: i32, bq: i32, xq: i32) -> usize {
    (((((it * 4 + lm) as usize * 12 + j as usize) * 5 + dq as usize) * 4 + bg as usize) * 5
        + bq as usize)
        * 6
        + xq as usize
}

fn zf(nb: i32, c: i32, fq: i32, xf: i32, bg: i32) -> usize {
    (((nb as usize * 2 + c as usize) * 5 + fq as usize) * 5 + xf as usize) * 4 + bg as usize
}

fn zfin(c: i32, f: i32, v: i32) -> usize {
    ((c as usize * 9 + f as usize) * 8) + v as usize
}

fn zth(mode: i32, qn: i32, q: i32, b: i32) -> usize {
    (((mode as usize * 257 + qn as usize) * 9 + q as usize) * 8) + b as usize
}

fn zrep(b: i32, nb: i32, kb: i32) -> usize {
    (b as usize * 8 + nb as usize) * 8 + kb as usize
}

fn zbgrp(b: i32) -> i32 {
    if b < 4 {
        0
    } else if b < 10 {
        1
    } else if b < 16 {
        2
    } else {
        3
    }
}

fn clampb(b: i32) -> i32 {
    b.clamp(0, NB as i32 - 1)
}

fn ilog(x: u32) -> i32 {
    32 - x.leading_zeros() as i32
}

fn zt_seed_rec(za: &mut [Zc], cum: &[u32], mut lo: i32, hi: i32, n0: i32) {
    while hi - lo > 1 {
        let mid = (lo + hi) >> 1;
        let l = cum[mid as usize] - cum[lo as usize];
        let a = cum[hi as usize] - cum[lo as usize];
        let p = if a != 0 {
            ((l as u64) << 16) / a as u64
        } else {
            32768
        };
        za[mid as usize] = Zc {
            p: p.clamp(64, 65472) as u16,
            n: n0 as u8,
        };
        zt_seed_rec(za, cum, lo, mid, n0);
        lo = mid;
    }
}

fn zs_side(tier: i32) -> i32 {
    if tier >= 2 {
        4
    } else {
        0
    }
}

fn zs_theta(tier: i32) -> i32 {
    if tier >= 2 {
        4
    } else {
        0
    }
}

fn zs_fine(tier: i32) -> i32 {
    if tier >= 2 {
        16
    } else {
        0
    }
}

impl Balrogg {
    pub(crate) fn oz_enable_encode(&mut self) {
        self.oz.zr = RawBits {
            enc: true,
            ..RawBits::default()
        };
    }

    pub(crate) fn oz_enable_decode(&mut self, data: Vec<u8>) {
        self.oz.zr = RawBits {
            enc: false,
            data,
            ..RawBits::default()
        };
    }

    pub(crate) fn oz_finish(&mut self) -> Vec<u8> {
        self.oz.zr.finish()
    }

    pub(crate) fn oz_tree(&self) -> bool {
        self.cfg.oz != 0 && self.cfg.lev >= 7 && !(self.cfg.oz == 3 && self.tier > 0)
    }

    fn oz_pdep(&self) -> i32 {
        if self.cfg.oz == 0 || self.oz_tree() {
            0
        } else if self.cfg.lev >= 7 {
            6
        } else {
            self.cfg.lev as i32
        }
    }

    fn zraw(&mut self, v: u32, n: i32) -> u32 {
        if n <= 0 {
            return 0;
        }
        let zr = &mut self.oz.zr;
        if !zr.enc {
            while zr.n < n {
                let b = if zr.pos < zr.data.len() {
                    zr.data[zr.pos]
                } else {
                    0
                };
                zr.pos += 1;
                zr.acc |= (b as u64) << zr.n;
                zr.n += 8;
            }
            let mask = (1u64 << n) - 1;
            let out = (zr.acc & mask) as u32;
            zr.acc >>= n;
            zr.n -= n;
            out
        } else {
            let mask = (1u64 << n) - 1;
            zr.acc |= ((v as u64) & mask) << zr.n;
            zr.n += n;
            while zr.n >= 8 {
                zr.out.push(zr.acc as u8);
                zr.acc >>= 8;
                zr.n -= 8;
            }
            v
        }
    }

    fn zfix(&mut self, p0: u32, bit: bool) -> bool {
        self.core.bit_raw(p0, bit)
    }

    fn zuni(&mut self, mut v: u32, mut big_v: u32) -> u32 {
        let mut base = 0u32;
        while big_v > 1 {
            let nb = ilog(big_v - 1);
            let h = 1u32 << (nb - 1);
            if big_v == h.wrapping_mul(2) {
                return base + self.zraw(v, nb);
            }
            let vn = if nb >= 9 {
                big_v >> (nb - 9)
            } else {
                big_v << (9 - nb)
            };
            let top = self.zfix(self.oz.zr_rcp[(vn - 256) as usize] as u32, v >= h);
            if !top {
                return base + self.zraw(v, nb - 1);
            }
            base += h;
            v = v.wrapping_sub(h);
            big_v -= h;
        }
        base
    }

    fn zc_at(&mut self, at: usize, init: u16, bit: bool, lim: i32) -> bool {
        let mut c = self.oz.za[at];
        if c.n == 0 && c.p == 0 {
            c.p = init;
        }
        let bit = self.core.bit_raw(c.p as u32, bit);
        c.p = core::rc_adapt(c.p, &mut c.n, lim, bit);
        self.oz.za[at] = c;
        bit
    }

    fn oz_cell(&self, which: u8, idx: usize) -> Zc {
        match which {
            1 => self.oz.bit[idx],
            2 => self.oz.zero[idx],
            3 => self.oz.sign[idx],
            4 => self.oz.mag[idx],
            5 => self.oz.esc[idx],
            6 => self.oz.fin[idx],
            7 => self.oz.dyn_[idx],
            8 => self.oz.rep[idx],
            _ => self.oz.za[idx],
        }
    }

    fn oz_cell_set(&mut self, which: u8, idx: usize, c: Zc) {
        match which {
            1 => self.oz.bit[idx] = c,
            2 => self.oz.zero[idx] = c,
            3 => self.oz.sign[idx] = c,
            4 => self.oz.mag[idx] = c,
            5 => self.oz.esc[idx] = c,
            6 => self.oz.fin[idx] = c,
            7 => self.oz.dyn_[idx] = c,
            8 => self.oz.rep[idx] = c,
            _ => self.oz.za[idx] = c,
        }
    }

    fn zc_which(&mut self, which: u8, idx: usize, init: u16, bit: bool, lim: i32) -> bool {
        let mut c = self.oz_cell(which, idx);
        if c.n == 0 && c.p == 0 {
            c.p = init;
        }
        let bit = self.core.bit_raw(c.p as u32, bit);
        c.p = core::rc_adapt(c.p, &mut c.n, lim, bit);
        self.oz_cell_set(which, idx, c);
        bit
    }

    fn zt_get(&mut self, slot: u32, n: usize, cum: Option<&[u32]>, n0: i32) -> (u32, u32) {
        if slot != 0 {
            return (slot - 1, slot);
        }
        let o = self.oz.za.len();
        let len = n.max(1);
        self.oz.za.resize(o + len, Zc::default());
        if let Some(cum) = cum {
            zt_seed_rec(&mut self.oz.za[o..], cum, 0, n as i32, n0);
        } else {
            for i in 0..n {
                self.oz.za[o + i] = Zc { p: 32768, n: 0 };
            }
        }
        (o as u32, o as u32 + 1)
    }

    fn zt_code(&mut self, o: u32, n: usize, v: i32, lim: i32) -> i32 {
        let mut lo = 0i32;
        let mut hi = n as i32;
        while hi - lo > 1 {
            let mid = (lo + hi) >> 1;
            if self.zc_at(o as usize + mid as usize, 0, v >= mid, lim) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn z_native<F: Fn(usize) -> u32>(&mut self, n: usize, ftb: u32, at: F) {
        let ft = 1u32 << ftb;
        let mut prev = ft;
        self.oz.zcum[0] = 0;
        for i in 0..n {
            let e = at(i);
            self.oz.zcum[i + 1] = self.oz.zcum[i] + (prev - e) + 1;
            prev = e;
        }
    }

    fn oz_icdf_gen<F: Fn(usize) -> u32>(
        &mut self,
        op: &mut Op,
        pdf: usize,
        sig: u32,
        ftb: u32,
        at: F,
    ) -> i32 {
        let mut n = 0usize;
        while n < 1024 {
            let e = at(n);
            n += 1;
            if e == 0 {
                break;
            }
        }
        let key = (pdf, ftb, sig);
        let ti = match self.oz.zt_hash.get(&key) {
            Some(&i) => i,
            None => {
                let i = self.oz.zt_tab.len();
                self.oz.zt_tab.push(ZTable {
                    pdf,
                    ftb,
                    sig,
                    n,
                    slots: [0; ZT_C],
                });
                self.oz.zt_hash.insert(key, i);
                i
            }
        };
        let hist = self.oz.zs_hist[op.site as usize] as usize & (ZT_C - 1);
        let mut slot = self.oz.zt_tab[ti].slots[hist];
        if slot == 0 {
            self.z_native(n, ftb, &at);
        }
        let cum = self.oz.zcum.clone();
        let (o, ns) = self.zt_get(slot, n, Some(&cum), zs_side(self.tier));
        self.oz.zt_tab[ti].slots[hist] = ns;
        slot = 0;
        let _ = slot;
        self.zt_code(o, n, op.v, ZL_SIDE)
    }

    pub(crate) fn oz_icdf_u8(&mut self, op: &mut Op, table: &[u8]) -> i32 {
        self.oz_sync();
        let pdf = table.as_ptr() as usize;
        let sig0 = if op.site == site::OREC_S_SILK_SIGN {
            Some(table.first().copied().unwrap_or(0))
        } else {
            None
        };
        if let Some(sig0) = sig0 {
            self.oz_icdf_gen(op, 0, (1 << 8) | sig0 as u32, op.ftb, |i| {
                table.get(i).copied().unwrap_or(0) as u32
            })
        } else {
            self.oz_icdf_gen(op, pdf, 0, op.ftb, |i| {
                table.get(i).copied().unwrap_or(0) as u32
            })
        }
    }

    pub(crate) fn oz_icdf_u16(&mut self, op: &mut Op, table: &[u16]) -> i32 {
        self.oz_sync();
        let pdf = table.as_ptr() as usize;
        self.oz_icdf_gen(op, pdf, 0, op.ftb, |i| {
            table.get(i).copied().unwrap_or(0) as u32
        })
    }

    pub(crate) fn oz_logp(&mut self, op: &mut Op) -> i32 {
        self.oz_sync();
        let s = op.site;
        let b = clampb(self.ctx.band);
        let init = (65535u32 - (65536u32 >> op.ftb.min(15))) as u16;
        let v = if s == site::OREC_S_CELT_TF {
            let i =
                (self.oz.zs_ptf[b as usize] << 2) | (self.oz.zs_ltf << 1) | (self.ctx.trans & 1);
            let j = (i32::from(b < 10) << 3) | op.ftb.min(7) as i32;
            let at = (s as usize * 16 + (i as usize & 15)) * 16 + j as usize;
            self.zc_which(1, at, init, op.v != 0, ZL_SIDE)
        } else if s == site::OREC_S_CELT_DYNALLOC {
            let e = self.dn_ctx();
            let idx = e.min(18) as usize * 2 + usize::from(self.dn_k > 0);
            self.zc_which(7, idx, init, op.v != 0, ZL_SIDE)
        } else {
            let at = (s as usize * 16 + (op.ftb as usize & 15)) * 16
                + (self.oz.zs_hist[s as usize] as usize & 15);
            self.zc_which(1, at, init, op.v != 0, ZL_SIDE)
        };
        let val = i32::from(v);
        if s == site::OREC_S_CELT_TF {
            self.oz.zs_tf[b as usize] = val;
            self.oz.zs_ltf = val;
        } else if s == site::OREC_S_CELT_DYNALLOC {
            self.dn_k += val;
        }
        let h = &mut self.oz.zs_hist[s as usize];
        *h = (*h << 1 | val as u8) & 15;
        val
    }

    pub(crate) fn oz_laplace(&mut self, op: &mut Op) -> i32 {
        self.oz_sync();
        let b = clampb(self.ctx.band);
        let c = (self.ctx.ch & 1) as usize;
        let it = self.ctx.intra & 1;
        let lm = self.ctx.lm & 3;
        let v = op.v;
        let dq = self.lap_dq(b, c);
        let mut pq = self.prev_qi[b as usize][c].clamp(-2, 2) + 2;
        let bq = self.band_qi[c].clamp(-2, 2) + 2;
        let xq = if c != 0 && self.c0_qib == b {
            self.c0_qi.clamp(-2, 2) + 2
        } else {
            5
        };
        let mut bz = b;
        let fs = op.aux.wrapping_mul(2) as u16;
        let init = fs.clamp(64, 65472);
        if self.tier >= 2 {
            pq = 2;
            bz = 0;
        }
        let a = v.abs();
        let idx = zi(it, lm, bz, c as i32, dq, bq, pq, xq);
        if !self.zc_which(2, idx, init, a != 0, ZL_COARSE) {
            self.oz_coarse_note(b, c, 0);
            return 0;
        }
        let sidx = zi(it, lm, bz, c as i32, dq, bq, pq, xq);
        let neg = self.zc_which(3, sidx, 32768, v < 0, ZL_COARSE);
        let mut j = 1;
        while j < 12 {
            let at = if self.tier >= 2 {
                zm(it, lm, j, dq, 0, 0, 0)
            } else {
                zm(it, lm, j, dq, zbgrp(b), bq, xq)
            };
            if !self.zc_which(4, at, 40000, a > j, ZL_COARSE) {
                break;
            }
            j += 1;
        }
        let mag = if j == 12 {
            let mut x = if self.decode { 0 } else { (a - 12) as u32 };
            let mut nb = if self.decode { 0 } else { ilog(x + 1) - 1 };
            let mut k = 0;
            while k < 16 {
                if !self.zc_which(5, k as usize, 32768, k < nb, ZL_COARSE) {
                    break;
                }
                k += 1;
            }
            nb = k;
            x = ((1u32 << nb) | self.zraw(x + 1, nb)) - 1;
            12 + x as i32
        } else {
            j
        };
        let out = if neg { -mag } else { mag };
        self.oz_coarse_note(b, c, out);
        out
    }

    fn oz_coarse_note(&mut self, b: i32, c: usize, v: i32) {
        self.prev_qi[b as usize][c] = v;
        self.band_qi[c] = v;
        self.en_coarse(b, c, v);
        if c == 0 {
            self.c0_qi = v;
            self.c0_qib = b;
        }
    }

    pub(crate) fn oz_fine(&mut self, op: &mut Op) -> i32 {
        let b = clampb(self.ctx.band);
        let c = (self.ctx.ch & 1) as usize;
        let nb = op.ftb as i32;
        let xf = self.fine_xf(b, c, nb, 4);
        let fq = self.fine_fq(b, c, nb);
        let idx = if self.tier >= 3 {
            zf(nb, c as i32, fq, 0, 0)
        } else {
            zf(nb, c as i32, fq, xf, zbgrp(b))
        };
        let slot = self.oz.fine[idx];
        let cum = if zs_fine(self.tier) != 0 {
            Some(self.oz.zr_ucum.to_vec())
        } else {
            None
        };
        let (o, ns) = self.zt_get(slot, 1usize << nb, cum.as_deref(), zs_fine(self.tier));
        self.oz.fine[idx] = ns;
        self.zt_code(o, 1usize << nb, op.v, ZL_FINE)
    }

    pub(crate) fn oz_theta(&mut self, op: &mut Op, mode: i32) -> i32 {
        self.oz_sync();
        let qn = op.nsym as i32 - 1;
        let b = clampb(self.ctx.band);
        let n = qn + 1;
        if n <= 1 {
            return 0;
        }
        if qn > 256 {
            return self.zuni(op.v as u32, n as u32) as i32;
        }
        let (me, px, np) = self.th_near(b, op.aux as i32, qn, i32::from(op.stereo));
        let q = Self::th_q(px, np, n);
        let idx = zth(
            mode,
            qn,
            q.min(8),
            if self.tier >= 3 {
                0
            } else {
                bkt_n(op.aux as i32)
            },
        );
        let slot = self.oz.theta[idx];
        if slot == 0 {
            let mut raw = vec![0u32; n as usize];
            super::th_raw(mode, qn, &mut raw);
            let mut cum = vec![0u32; n as usize + 1];
            for i in 0..n as usize {
                cum[i + 1] = cum[i] + raw[i];
            }
            self.oz.zcum[..cum.len()].copy_from_slice(&cum);
        }
        let cum = self.oz.zcum[..n as usize + 1].to_vec();
        let (o, ns) = self.zt_get(slot, n as usize, Some(&cum), zs_theta(self.tier));
        self.oz.theta[idx] = ns;
        let v = self.zt_code(o, n as usize, op.v, ZL_THETA);
        self.tn[me].v = v as i16;
        self.tn[me].qn = qn as u16;
        self.tn[me].frame = self.ctx.frame;
        v
    }

    fn th_near(&mut self, b: i32, n: i32, qn: i32, st: i32) -> (usize, i32, i32) {
        let mut px = -1;
        let mut np = -1;
        let r = (self.ctx.pvqrole & 3) as i32;
        let me = self.th_at(b, r, st, self.ctx.pvqoff, n);
        let mut pt = None;
        if st == 0 && (r == 1 || r == 3) {
            pt = Some(self.th_at(b, r - 1, 0, self.ctx.pvqoff, n));
        }
        if let Some(p) = pt {
            if self.tn[p].frame == self.ctx.frame {
                px = Self::th_scale(self.tn[p].v as i32, self.tn[p].qn as i32, qn);
            }
        }
        let f = self.tn[me].frame;
        if f >= self.ctx.frame - 2 && f < self.ctx.frame {
            np = Self::th_scale(self.tn[me].v as i32, self.tn[me].qn as i32, qn);
        }
        (me, px, np)
    }

    fn zq_tree(&mut self, n: i32, k: i32) -> u32 {
        let idx = n as usize * (super::cwrs::CW_N + 1) + k as usize;
        if self.oz.zq_ix[idx] == 0 {
            let mut raw = vec![0u32; k as usize + 2];
            super::split_raw_pub(&mut raw, n / 2, n - n / 2, k, &self.cw);
            self.pvq_widen(&mut raw[..k as usize + 1], k as usize + 1);
            self.oz.zcum[0] = 0;
            for j in 0..k as usize + 1 {
                let r = raw[j];
                self.oz.zcum[j + 1] = self.oz.zcum[j] + (r >> 4) + 1;
            }
            let o = self.oz.zq.len();
            self.oz.zq.resize(o + k as usize + 1, Zc::default());
            self.oz.zq[o] = Zc { p: 32768, n: 0 };
            let cum = self.oz.zcum[..k as usize + 2].to_vec();
            zt_seed_rec(&mut self.oz.zq[o..], &cum, 0, k + 1, 16);
            self.oz.zq_ix[idx] = o as u32 + 1;
        }
        self.oz.zq_ix[idx] - 1
    }

    fn oz_split_tree(&mut self, dep: i32, n: i32, k: i32) -> u32 {
        let b = if self.tier >= 2 || self.ctx.band < 0 {
            0
        } else {
            self.ctx.band.min(20)
        };
        let ridx = (((dep * 2 + (self.ctx.trans & 1)) * 21 + b) as usize) * (super::cwrs::CW_N + 1)
            + n as usize;
        let mut row = self.oz.zp_row[ridx];
        if row == 0 {
            row = self.oz.zp_k.len() as u32;
            self.oz.zp_k.resize(row as usize + super::cwrs::CW_N + 1, 0);
            self.oz.zp_row[ridx] = row;
        }
        let sidx = row as usize + k as usize;
        if self.oz.zp_k[sidx] == 0 {
            let t = self.zq_tree(n, k);
            let o = self.oz.za.len() as u32;
            let start = t as usize;
            let end = start + k as usize + 1;
            let copied: Vec<Zc> = self.oz.zq[start..end].to_vec();
            self.oz.za.extend_from_slice(&copied);
            self.oz.zp_k[sidx] = o + 1;
        }
        self.oz.zp_k[sidx] - 1
    }

    fn zw_to(&mut self, at: i32) {
        let mut n = self.oz.zw_n;
        let mut k = self.oz.zw_k;
        let mut i = self.oz.zw_i;
        let mut pos = self.oz.zw_pos;
        let mut y = std::mem::take(&mut self.oz.zw_y);
        while pos < at {
            if n > 2 {
                y[pos as usize] = self.cw.step(n, &mut k, &mut i);
                pos += 1;
                n -= 1;
            } else {
                if n == 2 {
                    self.cw.two(k, i, &mut y[pos as usize..pos as usize + 2]);
                    pos += 2;
                } else {
                    y[pos as usize] = if i != 0 { -k } else { k };
                    pos += 1;
                }
                n = 0;
                k = 0;
                i = 0;
            }
        }
        self.oz.zw_y = y;
        self.oz.zw_n = n;
        self.oz.zw_k = k;
        self.oz.zw_i = i;
        self.oz.zw_pos = pos;
    }

    fn oz_pvq(&mut self, mut a: i32, mut n: i32, mut k: i32, mut dep: i32, last: bool) {
        loop {
            if k == 0 {
                if self.decode {
                    for j in 0..n as usize {
                        self.oz.zw_y[a as usize + j] = 0;
                    }
                    if last {
                        self.oz.zl_a = a;
                        self.oz.zl_k = 0;
                        self.oz.zl_i = 0;
                    }
                }
                return;
            }
            if n == 1 || k == 1 || dep >= self.oz_pdep() {
                let v = if n == 1 { 2 } else { self.pvq_vin(n, k) };
                if self.decode {
                    let x = if n == 1 {
                        self.zraw(0, 1)
                    } else {
                        self.zuni(0, v)
                    };
                    if last {
                        self.oz.zl_a = a;
                        self.oz.zl_k = k;
                        self.oz.zl_i = x;
                    } else if n == 1 {
                        self.oz.zw_y[a as usize] = if x != 0 { -k } else { k };
                    } else if k == 1 {
                        for j in 0..n as usize {
                            self.oz.zw_y[a as usize + j] = 0;
                        }
                        if (x as i32) < n {
                            self.oz.zw_y[a as usize + x as usize] = 1;
                        } else {
                            let at = a + 2 * n - 1 - x as i32;
                            self.oz.zw_y[at as usize] = -1;
                        }
                    } else {
                        let mut y = std::mem::take(&mut self.oz.zw_y);
                        self.cw.dec(n, k, x, &mut y[a as usize..]);
                        self.oz.zw_y = y;
                    }
                } else {
                    let x = if last && self.oz.zw_pos == a {
                        self.oz.zw_i
                    } else if n == 1 {
                        u32::from(self.oz.zw_y[a as usize] < 0)
                    } else if k == 1 {
                        Self::pvq_enc1(n, &self.oz.zw_y[a as usize..])
                    } else {
                        self.cw.enc(n, k, &self.oz.zw_y[a as usize..])
                    };
                    if n == 1 {
                        self.zraw(x, 1);
                    } else {
                        self.zuni(x, v);
                    }
                }
                return;
            }
            let n1 = n / 2;
            let mut kk = 0i32;
            if !self.decode {
                self.zw_to(a + n1);
                for j in 0..n1 as usize {
                    kk += self.oz.zw_y[a as usize + j].abs();
                }
            }
            let off = self.oz_split_tree(dep, n, k);
            kk = self.zt_code(off, (k + 1) as usize, kk, ZL_SPLIT);
            self.oz_pvq(a, n1, kk, dep + 1, false);
            a += n1;
            n -= n1;
            k -= kk;
            dep += 1;
        }
    }

    fn pvq_enc1(n: i32, y: &[i32]) -> u32 {
        let mut p = 0usize;
        while y[p] == 0 {
            p += 1;
        }
        if y[p] > 0 {
            p as u32
        } else {
            (2 * n - 1 - p as i32) as u32
        }
    }

    fn cw_idx(&self, n: i32, y: &[i32], a: i32, mut i: u32, mut k: i32) -> u32 {
        let mut j = a - 1;
        while j >= 0 {
            i = i.wrapping_add(self.cw.u((n - j) as usize, k as usize));
            k += y[j as usize].abs();
            if y[j as usize] < 0 {
                i = i.wrapping_add(self.cw.u((n - j) as usize, (k + 1) as usize));
            }
            j -= 1;
        }
        i
    }

    pub(crate) fn oz_uint(&mut self, op: &mut Op) -> i32 {
        self.oz_sync();
        let big_v = op.nsym;
        let v = op.v;
        if op.site == site::OREC_S_CELT_PVQ && self.ctx.pvq_k > 0 {
            let n = self.ctx.pvq_n;
            let k = self.ctx.pvq_k;
            let b = clampb(self.ctx.band);
            let nb = bkt_n(n);
            let kb = bkt_k(k);
            let bi = b as usize;
            let nbi = nb as usize & 7;
            let kbi = kb as usize & 7;
            let hv = self.have_pvq[bi][nbi][kbi] && self.last_pvq_v[bi][nbi][kbi] == big_v;
            let last = self.last_pvq[bi][nbi][kbi];
            let mut x = v as u32;
            self.ctx.pvq_k = 0;
            let rep_idx = zrep(b, nb, kb);
            if hv
                && self.zc_which(
                    8,
                    rep_idx,
                    (65535u32 - (65536u32 >> 10)) as u16,
                    !self.decode && x == last,
                    ZL_SIDE,
                )
            {
                return last as i32;
            }
            if self.oz_pdep() != 0 && self.pvq_fits(n, k, big_v) {
                self.oz.zw_y = vec![0; super::cwrs::CW_N + 2];
                self.oz.zw_pos = 0;
                self.oz.zw_n = n;
                self.oz.zw_k = k;
                self.oz.zw_i = x;
                self.oz_pvq(0, n, k, 0, true);
                if self.decode {
                    x = self.cw_idx(n, &self.oz.zw_y, self.oz.zl_a, self.oz.zl_i, self.oz.zl_k);
                }
            } else if hv {
                let z = self.zuni(if x > last { x - 1 } else { x }, big_v - 1);
                if self.decode {
                    x = if z >= last { z + 1 } else { z };
                }
            } else {
                x = self.zuni(x, big_v);
            }
            self.last_pvq[bi][nbi][kbi] = x;
            self.last_pvq_v[bi][nbi][kbi] = big_v;
            self.have_pvq[bi][nbi][kbi] = true;
            return x as i32;
        }
        if op.site == site::OREC_S_CELT_THETA {
            return self.oz_theta(op, 1);
        }
        if (2..=64).contains(&big_v) {
            let hist = self.oz.zs_hist[op.site as usize] as usize & (ZT_C - 1);
            let idx = (op.site as usize * 65 + big_v as usize) * ZT_C + hist;
            let slot = self.oz.uint[idx];
            let (o, ns) = self.zt_get(slot, big_v as usize, None, 0);
            self.oz.uint[idx] = ns;
            return self.zt_code(o, big_v as usize, op.v, ZL_SIDE);
        }
        self.zuni(op.v as u32, big_v) as i32
    }

    pub(crate) fn oz_bits(&mut self, op: &mut Op) -> i32 {
        self.oz_sync();
        let nb = op.ftb as i32;
        let b = clampb(self.ctx.band);
        let c = (self.ctx.ch & 1) as usize;
        let v = op.v;
        if op.site == site::OREC_S_CELT_FINE && (1..=8).contains(&nb) {
            let out = self.oz_fine(op);
            self.fine_upd(b, c, nb, out);
            return out;
        }
        if op.site == site::OREC_S_CELT_FINALISE && nb == 1 {
            let f = self.fr_fn[b as usize][c];
            let idx = zfin(
                c as i32,
                f.min(8),
                if f != 0 {
                    self.fr_fv[b as usize][c] & 7
                } else {
                    0
                },
            );
            let bit = self.zc_which(6, idx, 32768, v != 0, ZL_FINE);
            let out = i32::from(bit);
            self.final_note(b, c, out);
            return out;
        }
        if (1..=6).contains(&nb) {
            let hist = self.oz.zs_hist[op.site as usize] as usize & (ZT_C - 1);
            let idx = ((op.site as usize * 9 + nb as usize) * ZT_C) + hist;
            let slot = self.oz.bits[idx];
            let (o, ns) = self.zt_get(slot, 1usize << nb, None, 0);
            self.oz.bits[idx] = ns;
            return self.zt_code(o, 1usize << nb, v, ZL_SIDE);
        }
        self.zraw(v as u32, nb) as i32
    }

    pub(crate) fn oz_sync(&mut self) {
        if self.ctx.cframe != self.oz.zs_frame {
            self.oz.zs_frame = self.ctx.cframe;
            self.oz.zs_ltf = 0;
            self.oz.zs_ptf = self.oz.zs_tf;
            self.oz.zs_tf = [0; NB];
            self.fr_fn = [[0; 2]; NB];
            self.band_qi = [0; 2];
        }
    }

    pub(crate) fn oz_icdf_note(&mut self, op: &Op, v: i32) {
        if op.site == site::OREC_S_CELT_COARSE_SMALL {
            let b = clampb(self.ctx.band);
            let c = (self.ctx.ch & 1) as usize;
            self.oz_coarse_note(b, c, super::unzig(v));
        }
        self.oz.zs_hist[op.site as usize] = v.clamp(0, 15) as u8;
    }

    pub(crate) fn oz_logp_coarse(&mut self, op: &Op, v: i32) {
        if op.site == site::OREC_S_CELT_COARSE_BIT {
            let b = clampb(self.ctx.band);
            let c = (self.ctx.ch & 1) as usize;
            self.oz_coarse_note(b, c, -v);
        }
    }
}
