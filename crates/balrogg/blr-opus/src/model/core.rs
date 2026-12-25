#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::if_same_then_else,
    clippy::identity_op,
    clippy::needless_late_init,
    clippy::unnecessary_cast,
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::manual_memcpy
)]
#![allow(missing_docs)]
// SPDX-License-Identifier: GPL-3.0-only

//! Adaptive context model from `src/opus/ctx.c`.
//!
//! The model keeps a table of empirical distributions (`prior`), a hashed
//! table of adaptive contexts, and the hashed binary-probability table. The
//! arithmetic coding itself is done by [`super::rc`].

use std::collections::HashMap;

use super::rc::{Dec, Enc};

const PHB: u32 = 16;
const K_MIX: u64 = 0xD6E8_FEB8_6659_FD93;
const NBIN: usize = 1 << 15;
const CB_SHIFT: u32 = 4;
pub const RC_ALIM: i32 = 120;

#[inline]
pub fn om_hash(key: u64, mul: u64, bits: u32) -> u32 {
    (key.wrapping_mul(mul) >> (64 - bits)) as u32
}

#[inline]
fn cb_nblk(n: usize) -> usize {
    (n + (1 << CB_SHIFT) - 1) >> CB_SHIFT
}

/// One empirical distribution.
#[derive(Clone)]
pub struct Prior {
    pub key: u64,
    pub f: Vec<u16>,
    pub tot: u32,
}

impl Prior {
    fn build(key: u64, raw: &[u32], ft: u32, scale: i32) -> Self {
        let mut f = Vec::with_capacity(raw.len());
        let mut tot = 0u32;
        for &r in raw {
            let q = ((r as u64 * scale as u64 + (ft as u64) / 2) / ft as u64) as u32;
            let q = q.clamp(1, 60000);
            f.push(q as u16);
            tot += q;
        }
        Self { key, f, tot }
    }
}

/// One adaptive context.
struct Ctx {
    n: usize,
    pf: Vec<u16>,
    f: Vec<u32>,
    blk: Vec<u32>,
    ptot: u32,
    tot: u32,
}

struct Bit {
    set: bool,
    hist: u16,
    p: u16,
    count: u8,
}

/// Arithmetic model state.
pub struct Core {
    pub decode: bool,
    enc: Option<Enc>,
    dec: Option<Dec>,
    priors: Vec<Prior>,
    prior_ix: HashMap<u64, usize>,
    ctxs: HashMap<(u64, u64), usize>,
    ctx_arena: Vec<Ctx>,
    bins: Vec<Bit>,
    bin_live: Vec<usize>,
    /// Feature flag: rate profile (`OF_RATE`).
    pub rate: bool,
}

impl Core {
    /// New model bound to an output (encode) or input (decode) stream.
    pub fn new(decode: bool, input: Vec<u8>) -> Self {
        Self {
            decode,
            enc: if decode { None } else { Some(Enc::new()) },
            dec: if decode { Some(Dec::new(input)) } else { None },
            priors: Vec::new(),
            prior_ix: HashMap::new(),
            ctxs: HashMap::new(),
            ctx_arena: Vec::new(),
            bins: (0..NBIN)
                .map(|_| Bit {
                    set: false,
                    hist: 0,
                    p: 0,
                    count: 0,
                })
                .collect(),
            bin_live: Vec::new(),
            rate: false,
        }
    }

    /// Drop all learned state (`om_init`).
    pub fn clear(&mut self) {
        self.priors.clear();
        self.prior_ix.clear();
        self.ctxs.clear();
        self.ctx_arena.clear();
        for &i in &self.bin_live {
            self.bins[i].set = false;
        }
        self.bin_live.clear();
    }

    /// Bytes emitted so far (encoder mode), including the pending carry byte.
    pub fn stream_bytes(&self) -> &[u8] {
        self.enc.as_ref().map(|e| e.bytes()).unwrap_or(&[])
    }

    /// Input bytes consumed (decoder mode).
    pub fn dec_pos(&self) -> usize {
        self.dec.as_ref().map(|d| d.position()).unwrap_or(0)
    }

    /// Encoder state for diagnostics.
    pub fn dec_is_some(&self) -> bool {
        self.dec.is_some()
    }

    pub fn enc_state(&self) -> (u32, u32, u32, usize) {
        match &self.enc {
            Some(e) => e.state(),
            None => (0, 0, 0, 0),
        }
    }

    /// Cumulative frequencies of a prior (`pri_cum`).
    pub fn prior_cumulative(&self, idx: usize) -> Vec<u32> {
        let f = &self.priors[idx].f;
        let mut c = vec![0u32; f.len() + 1];
        for (i, &v) in f.iter().enumerate() {
            c[i + 1] = c[i] + v as u32;
        }
        c
    }

    /// Context snapshot for the side model: `(n, ptot, tot, f, blk)`.
    pub fn ctx_snapshot(&self, c: usize) -> (usize, u32, u32, Vec<u32>, Vec<u32>) {
        let x = &self.ctx_arena[c];
        (x.n, x.ptot, x.tot, x.f.clone(), x.blk.clone())
    }

    /// Update a context (`ctx_update`).
    pub fn ctx_update_pub(&mut self, c: usize, v: usize, inc: i32, cap: i32) {
        self.ctx_update(c, v, inc, cap);
    }

    /// Prior frequencies.
    pub fn prior_freq(&self, idx: usize) -> &[u16] {
        &self.priors[idx].f
    }

    /// Context frequencies.
    pub fn ctx_freq(&self, c: usize) -> &[u32] {
        &self.ctx_arena[c].f
    }

    /// `(ptot, tot)` of a context.
    pub fn ctx_totals(&self, c: usize) -> (u32, u32) {
        let x = &self.ctx_arena[c];
        (x.ptot, x.tot)
    }

    /// Normalise the decoder.
    pub fn norm(&mut self) {
        self.dec().norm();
    }

    /// Current `(code, range)`.
    pub fn code_range(&self) -> (u32, u32) {
        let d = self.dec.as_ref().unwrap();
        (d.code(), d.range())
    }

    /// Set `(code, range)`.
    pub fn set_code_range(&mut self, code: u32, range: u32) {
        let d = self.dec.as_mut().unwrap();
        d.set_code(code);
        d.set_range(range);
    }

    /// Encode a cumulative interval.
    pub fn enc_cum(&mut self, fl: u32, fh: u32, ft: u32) {
        self.enc().enc_cum(fl, fh, ft);
    }

    /// Finish the model stream (`rc_enc_finish`).
    pub fn finish(&mut self) -> Vec<u8> {
        self.enc.take().expect("not encoding").finish()
    }

    /// Whether the decoder has consumed past the input.
    pub fn spent(&self) -> bool {
        self.dec.as_ref().is_some_and(Dec::spent)
    }

    fn enc(&mut self) -> &mut Enc {
        self.enc.as_mut().expect("not encoding")
    }

    fn dec(&mut self) -> &mut Dec {
        self.dec.as_mut().expect("not decoding")
    }

    // ---------------------------------------------------------------- priors

    /// Look up a prior without creating it.
    pub fn prior_ix_get(&self, key: u64) -> Option<usize> {
        self.prior_ix.get(&key).copied()
    }

    /// Build a prior for `key` (`pri_build`).
    pub fn prior_build(&mut self, key: u64, raw: &[u32], ft: u32, scale: i32) -> usize {
        let i = self.pri_find(key);
        let p = Prior::build(key, raw, ft, scale);
        self.priors[i] = p;
        i
    }

    /// Mutable decoder, for `ctx_dec` callers.
    pub fn dec_mut(&mut self) -> &mut Dec {
        self.dec()
    }

    /// Mutable encoder, for `ctx_enc` callers.
    pub fn enc_mut(&mut self) -> &mut Enc {
        self.enc()
    }

    fn pri_find(&mut self, key: u64) -> usize {
        if let Some(&i) = self.prior_ix.get(&key) {
            return i;
        }
        let i = self.priors.len();
        self.priors.push(Prior {
            key,
            f: Vec::new(),
            tot: 0,
        });
        self.prior_ix.insert(key, i);
        i
    }

    fn pri_get_or_build<F: FnOnce() -> Prior>(&mut self, key: u64, build: F) -> usize {
        let i = self.pri_find(key);
        if self.priors[i].f.is_empty() {
            let mut p = build();
            p.key = key;
            self.priors[i] = p;
        }
        i
    }

    pub fn prior_icdf(&mut self, id: u64, table: &[u8], ftb: u32, scale: i32) -> usize {
        self.pri_get_or_build(id, || {
            let mut raw = [0u32; 512];
            let mut n = 0usize;
            let mut prev = 1u32 << ftb;
            loop {
                let e = table[n] as u32;
                raw[n] = prev - e;
                prev = e;
                n += 1;
                if prev == 0 || n >= 512 {
                    break;
                }
            }
            Prior::build(id, &raw[..n], 1 << ftb, scale)
        })
    }

    pub fn prior_icdf16(&mut self, id: u64, table: &[u16], ftb: u32, scale: i32) -> usize {
        self.pri_get_or_build(id, || {
            let mut raw = [0u32; 512];
            let mut n = 0usize;
            let mut prev = 1u32 << ftb;
            loop {
                let e = table[n] as u32;
                raw[n] = prev - e;
                prev = e;
                n += 1;
                if prev == 0 || n >= 512 {
                    break;
                }
            }
            Prior::build(id, &raw[..n], 1 << ftb, scale)
        })
    }

    /// `prior_uniform`.
    pub fn prior_uniform(&mut self, n: usize, scale: i32) -> usize {
        let key_n = n;
        let n2 = n.min(4096);
        let mut key = ((key_n as u64) << 8) | (scale as u32 & 0xFF) as u64;
        key |= 0xE000_0000u64 << 32;
        if self.feat_rate() {
            key |= (((scale as u32 >> 8) & 0xFF) as u64) << 24;
        }
        self.pri_get_or_build(key, || {
            let raw = vec![1u32; n2];
            Prior::build(key, &raw, n2 as u32, scale)
        })
    }

    fn feat_rate(&self) -> bool {
        self.rate
    }

    /// `prior_laplace`.
    pub fn prior_laplace(&mut self, fs0: u32, decay: i32, scale: i32) -> usize {
        let key = ((fs0 as u64) << 20) | (decay as u32 as u64) | (0x8000_0000u64 << 32);
        self.pri_get_or_build(key, || {
            let mut raw = [0u32; LAPN];
            let mut used = 0u32;
            for (i, slot) in raw.iter_mut().enumerate().take(LAPN - 1) {
                *slot = lap_freq(fs0, decay, i as i32 - LAPW);
                used += *slot;
            }
            raw[LAPN - 1] = if used < 32768 { 32768 - used } else { 1 };
            Prior::build(key, &raw, 32768, scale)
        })
    }

    /// `prior_theta`.
    pub fn prior_theta(&mut self, mode: i32, qn: i32, scale: i32) -> usize {
        let key = ((mode as u64) << 24) | (qn as u32 as u64) | (0xC000_0000u64 << 32);
        self.pri_get_or_build(key, || {
            let n = (qn + 1) as usize;
            let mut raw = [0u32; 258];
            for (i, slot) in raw.iter_mut().enumerate().take(n) {
                *slot = if mode == 1 {
                    1
                } else if mode == 0 {
                    if i <= (qn / 2) as usize {
                        3
                    } else {
                        1
                    }
                } else if i <= (qn >> 1) as usize {
                    i as u32 + 1
                } else {
                    (qn + 1 - i as i32) as u32
                };
            }
            let ft = if mode == 1 {
                n as u32
            } else if mode == 0 {
                (3 * (qn / 2 + 1) + qn / 2) as u32
            } else {
                (((qn >> 1) + 1) * ((qn >> 1) + 1)) as u32
            };
            Prior::build(key, &raw[..n], ft, scale)
        })
    }

    // -------------------------------------------------------------- contexts

    pub fn ctx_find(&mut self, key: u64, pri: usize) -> usize {
        let pk = self.priors[pri].key;
        if let Some(&i) = self.ctxs.get(&(key, pk)) {
            return i;
        }
        let p = &self.priors[pri];
        let n = p.f.len();
        let nb = cb_nblk(n);
        let mut f = vec![0u32; n];
        let mut blk = vec![0u32; nb];
        for i in 0..n {
            f[i] = p.f[i] as u32;
            blk[i >> CB_SHIFT] += f[i];
        }
        let ctx = Ctx {
            n,
            pf: p.f.clone(),
            f,
            blk,
            ptot: p.tot,
            tot: 0,
        };
        let i = self.ctx_arena.len();
        self.ctx_arena.push(ctx);
        self.ctxs.insert((key, pk), i);
        i
    }

    fn ctx_update(&mut self, c: usize, v: usize, inc: i32, cap: i32) {
        let cap = cap as u32;
        let inc = inc as u32;
        let ctx = &mut self.ctx_arena[c];
        let n = ctx.n;
        ctx.f[v] += inc;
        ctx.blk[v >> CB_SHIFT] += inc;
        ctx.tot += inc;
        if ctx.tot > cap {
            let mut s = 0u32;
            for b in ctx.blk.iter_mut() {
                *b = 0;
            }
            for i in 0..n {
                let pf = ctx.pf[i] as u32;
                let cn = ctx.f[i].wrapping_sub(pf) >> 1;
                ctx.f[i] = pf + cn;
                ctx.blk[i >> CB_SHIFT] += ctx.f[i];
                s += cn;
            }
            ctx.tot = s;
        }
    }

    fn ctx_dec(&mut self, c: usize, inc: i32, cap: i32) -> i32 {
        let (n, ft, f) = {
            let ctx = &self.ctx_arena[c];
            let ft = ctx.ptot + ctx.tot;
            (ctx.n, ft, ctx.f.clone())
        };
        let blk = self.ctx_arena[c].blk.clone();
        let d = self.dec();
        d.norm();
        let e = d.range() / ft;
        let code = d.code();
        let mut i = 0usize;
        let mut acc = 0u32;
        while i + (1 << CB_SHIFT) <= n && code >= (acc + blk[i >> CB_SHIFT]) * e {
            acc += blk[i >> CB_SHIFT];
            i += 1 << CB_SHIFT;
        }
        while i < n - 1 {
            if code < (acc + f[i]) * e {
                break;
            }
            acc += f[i];
            i += 1;
        }
        if i == n {
            i = n - 1;
            acc -= f[i];
        }
        d.set_code(code - e * acc);
        d.set_range(if i < n - 1 {
            e * f[i]
        } else {
            d.range() - e * acc
        });
        self.ctx_update(c, i, inc, cap);
        i as i32
    }

    fn ctx_enc(&mut self, c: usize, inc: i32, cap: i32, v: i32) -> i32 {
        let n = self.ctx_arena[c].n;
        let v = (v.max(0) as usize).min(n - 1);
        let (ft, fl) = {
            let ctx = &self.ctx_arena[c];
            let ft = ctx.ptot + ctx.tot;
            let mut fl = 0u32;
            for i in 0..v {
                fl += ctx.f[i];
            }
            (ft, fl)
        };
        let fv = self.ctx_arena[c].f[v];
        self.enc().enc_cum(fl, fl + fv, ft);
        self.ctx_update(c, v, inc, cap);
        v as i32
    }

    /// `ctx_code`.
    pub fn ctx_code(&mut self, c: usize, inc: i32, cap: i32, v: &mut i32) {
        if self.decode {
            *v = self.ctx_dec(c, inc, cap);
        } else {
            *v = self.ctx_enc(c, inc, cap, *v);
        }
    }

    // ------------------------------------------------------------ bit models

    /// Look up the binary model slot (`bin_slot`).
    pub fn bin_slot(&mut self, key: u64, init: u16) -> usize {
        let mut i = om_hash(key, K_MIX, 15) as usize;
        let mut n = 0usize;
        while self.bins[i].set && self.bins[i].hist != (key as u16) {
            i = (i + 1) & (NBIN - 1);
            n += 1;
            assert!(n != NBIN, "internal: Opus bit table is full");
        }
        if !self.bins[i].set {
            self.bin_live.push(i);
            self.bins[i].set = true;
            self.bins[i].hist = key as u16;
            self.bins[i].p = init;
            self.bins[i].count = 0;
        }
        i
    }

    /// Code one bit through a binary model slot (`p_bit`).
    pub fn p_bit(&mut self, slot: usize, v: &mut i32) {
        let p = self.bins[slot].p;
        if self.decode {
            let bit = self.dec().dec_bit_raw(p as u32);
            *v = i32::from(bit);
        } else {
            self.enc().enc_bit_raw(p as u32, *v != 0);
        }
        let b = &mut self.bins[slot];
        b.p = rc_adapt(b.p, &mut b.count, RC_ALIM, *v != 0);
    }

    /// Current probability of a binary model slot.
    pub fn bin_prob(&self, slot: usize) -> u16 {
        self.bins[slot].p
    }

    /// Adapt a binary model slot without coding a bit (`bin_learn`).
    pub fn bin_update(&mut self, slot: usize, bit: bool) {
        let b = &mut self.bins[slot];
        b.p = rc_adapt(b.p, &mut b.count, RC_ALIM, bit);
    }

    /// `om_bit`.
    pub fn om_bit(&mut self, key: u64, init: u16, v: &mut i32) {
        let slot = self.bin_slot(key, init);
        self.p_bit(slot, v);
    }

    /// `om_int`.
    pub fn om_int(&mut self, key: u64, nsym: i32, scale: i32, inc: i32, cap: i32, v: &mut i32) {
        let pr = self.prior_uniform(nsym.max(1) as usize, scale);
        let c = self.ctx_find(key, pr);
        self.ctx_code(c, inc, cap, v);
    }

    /// `p_uniform`.
    pub fn p_uniform(&mut self, v: &mut u32, n: u32) {
        if self.decode {
            *v = uni_dec(self.dec(), n);
        } else {
            uni_enc(self.enc(), *v, n);
            if n <= 1 {
                *v = 0;
            }
        }
    }

    /// `p_raw`.
    pub fn p_raw(&mut self, v: &mut u32, mut nbits: i32) {
        while nbits > 0 {
            let k = nbits.min(16);
            nbits -= k;
            if self.decode {
                *v |= self.dec().dec_uni(1 << k) << nbits;
            } else {
                let x = *v >> nbits & ((1 << k) - 1);
                self.enc().enc_cum(x, x + 1, 1 << k);
            }
        }
    }

    /// Raw bit coding (`om_fbit`).
    pub fn bit_raw(&mut self, prob: u32, bit: bool) -> bool {
        if self.decode {
            self.dec().dec_bit_raw(prob)
        } else {
            self.enc().enc_bit_raw(prob, bit);
            bit
        }
    }

    /// `p_sign`.
    pub fn p_sign(&mut self, neg: bool) -> bool {
        if self.decode {
            self.dec().dec_uni(2) != 0
        } else {
            let x = u32::from(neg);
            self.enc().enc_cum(x, x + 1, 2);
            neg
        }
    }
}

pub const KP1: [(i32, i32, i32); 7] = [
    (384, 28, 16384),
    (384, 28, 16384),
    (256, 24, 8192),
    (1024, 16, 16384),
    (1024, 24, 8192),
    (512, 48, 16384),
    (1024, 24, 16384),
];

const LAPW: i32 = 24;
const LAPN: usize = 50;

fn lap_freq(fs0: u32, decay: i32, val: i32) -> u32 {
    if val == 0 {
        return fs0;
    }
    let s = -(i32::from(val < 0));
    let v = val.abs();
    let mut fl = fs0 as i32;
    let mut fs = ((32768 - 2 * 16 - fs0 as i32) * (16384 - decay)) >> 15;
    let mut i = 1;
    while fs > 0 && i < v {
        fs = fs.wrapping_mul(2);
        fl = fl.wrapping_add(fs).wrapping_add(2);
        fs = ((fs as i64 * decay as i64) >> 15) as i32;
        i += 1;
    }
    if fs == 0 {
        let mut ndi_max = 32768 - fl + 1 - 1;
        ndi_max = (ndi_max - s) >> 1;
        let mut di = v - i;
        if di > ndi_max - 1 {
            di = ndi_max - 1;
        }
        if di < 0 {
            return 0;
        }
        fl = fl.wrapping_add((2 * di + 1 + s) * 1);
        if fl >= 32768 {
            return 0;
        }
        fs = 1;
    } else {
        fs += 1;
        fl = fl.wrapping_add(fs & !s);
    }
    if fl >= 32768 {
        return 0;
    }
    if fl + fs > 32768 {
        fs = 32768 - fl;
    }
    fs.max(0) as u32
}

/// `uni_dec` from `rc.c`.
pub fn uni_dec(d: &mut Dec, v: u32) -> u32 {
    if v <= 1 {
        return 0;
    }
    let t = v - 1;
    let mut ftb = 32 - t.leading_zeros() as i32;
    if ftb > 8 {
        let mut lo = 0u32;
        ftb -= 8;
        let mut x = d.dec_uni((t >> ftb) + 1) << ftb;
        // `p_raw` on the local low bits.
        let mut n = ftb;
        while n > 0 {
            let k = n.min(16);
            n -= k;
            lo |= d.dec_uni(1 << k) << n;
        }
        x |= lo;
        x.min(t)
    } else {
        d.dec_uni(v)
    }
}

/// `uni_enc` from `rc.c`.
pub fn uni_enc(e: &mut Enc, v: u32, n: u32) {
    if n <= 1 {
        return;
    }
    let t = n - 1;
    let mut ftb = 32 - t.leading_zeros() as i32;
    if ftb > 8 {
        let lo = v & ((1u32 << (ftb - 8)) - 1);
        ftb -= 8;
        e.enc_cum(v >> ftb, (v >> ftb) + 1, (t >> ftb) + 1);
        let mut nbits = ftb;
        let mut x = lo;
        while nbits > 0 {
            let k = nbits.min(16);
            nbits -= k;
            let part = x >> nbits & ((1 << k) - 1);
            e.enc_cum(part, part + 1, 1 << k);
        }
        let _ = &mut x;
    } else {
        e.enc_cum(v, v + 1, n);
    }
}

/// Ogg/balrogg ICDF table hash (`tab_hash`).
pub fn tab_hash(table: &[u8], wide: bool, ftb: u32) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ ((wide as u64) << 32) ^ ftb as u64;
    let mut n = 0usize;
    loop {
        let e = table[n] as u32;
        h = (h ^ e as u64).wrapping_mul(0x0000_0100_0000_01B3);
        n += 1;
        if e == 0 || n >= 512 {
            break;
        }
    }
    h
}

/// 16-bit ICDF table hash (`tab_hash` with `wide=1`).
pub fn tab_hash16(table: &[u16], ftb: u32) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ (1u64 << 32) ^ ftb as u64;
    let mut n = 0usize;
    loop {
        let e = table[n] as u32;
        h = (h ^ e as u64).wrapping_mul(0x0000_0100_0000_01B3);
        n += 1;
        if e == 0 || n >= 512 {
            break;
        }
    }
    h
}

const _: () = {
    // `Prior::build` and `prior_uniform` are kept close to the C source.
    assert!(PHB == 16);
};

#[allow(dead_code)]
fn _unused(_: &Core) {}

#[inline]
pub(crate) fn rc_adapt(v: u16, count: &mut u8, lim: i32, bit: bool) -> u16 {
    let c = *count as u32;
    let rate = 65535 / (c + 3);
    if (c as i32) < lim {
        *count = (c + 1) as u8;
    }
    if bit {
        v - (((v as u32 * rate) >> 16) as u16)
    } else {
        v + ((((0xFFFF - v as u32) * rate) >> 16) as u16)
    }
}
