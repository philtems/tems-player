// SPDX-License-Identifier: GPL-3.0-only

//! Adaptive integer field model (`src/coder/model.c`).

use blr_core::rc::{Decoder, Encoder, RC_ALIM};

/// Configuration for one adaptive field model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCfg {
    /// Length-tree depth.
    pub depth: u8,
    /// Code an explicit sign.
    pub sgn: u8,
    /// Sign-history recurrence.
    pub shist: u8,
    /// Mantissa tree freeze depth.
    pub freeze: u8,
    /// Use a separate mantissa bank per length.
    pub bank: u8,
    /// Delta order.
    pub order: u8,
}

/// One adaptive field model.
#[derive(Debug, Clone)]
pub struct Model {
    cfg: ModelCfg,
    p: Vec<u16>,
    cn: Vec<u8>,
    bsg: u32,
    blen: u32,
    bmant: u32,
    wlen: u32,
    wmant: u32,
    h0: u8,
    h1: u8,
    hl: u8,
    m0: u32,
    m1: u32,
}

impl Model {
    /// Create a model from `cfg`.
    pub fn new(cfg: ModelCfg) -> Self {
        let d = 1u32 << cfg.depth;
        let wlen = d;
        let wmant = 2 * u32::from(cfg.freeze);
        let bsg = 4;
        let blen = bsg + 4;
        let bmant = blen + (d + 1) * wlen;
        let n = bmant + if cfg.bank != 0 { d } else { 1 } * wmant;
        let mut m = Self {
            cfg,
            p: vec![0x8000; n as usize],
            cn: vec![0; n as usize],
            bsg,
            blen,
            bmant,
            wlen,
            wmant,
            h0: 0,
            h1: 0,
            hl: 0,
            m0: 0,
            m1: 0,
        };
        m.reset();
        m
    }

    /// Reset the inter-field history.
    pub fn reset(&mut self) {
        self.h0 = 0;
        self.h1 = 0;
        self.hl = 0;
        self.m0 = 0;
        self.m1 = 0;
    }

    #[inline]
    fn enc_bit(&mut self, e: &mut Encoder, s: u32, b: bool) {
        let i = s as usize;
        let p = &mut self.p[i];
        let c = &mut self.cn[i];
        e.encode_bit_ad(p, c, RC_ALIM as i32, b);
    }

    #[inline]
    fn dec_bit(&mut self, d: &mut Decoder<'_>, s: u32) -> bool {
        let i = s as usize;
        let p = &mut self.p[i];
        let c = &mut self.cn[i];
        d.decode_bit_ad(p, c, RC_ALIM as i32)
    }

    #[inline]
    fn fwd(&mut self, v: u32) -> u32 {
        if self.cfg.order == 0 {
            return v;
        }
        let r = v.wrapping_sub(self.m0);
        self.m0 = v;
        if self.cfg.order > 1 {
            let t = r.wrapping_sub(self.m1);
            self.m1 = r;
            t
        } else {
            r
        }
    }

    #[inline]
    fn inv(&mut self, mut r: u32) -> u32 {
        if self.cfg.order == 0 {
            return r;
        }
        if self.cfg.order > 1 {
            r = r.wrapping_add(self.m1);
            self.m1 = r;
        }
        self.m0 = self.m0.wrapping_add(r);
        self.m0
    }

    /// Encode one value (`mdl_enc`).
    pub fn encode(&mut self, e: &mut Encoder, v: u32) {
        let mut r = self.fwd(v);
        let mut neg = false;
        if self.cfg.sgn != 0 && (r & 0x8000_0000) != 0 {
            neg = true;
            r = 0u32.wrapping_sub(r);
        }
        let nz = r != 0;
        let s = self.h0 as u32;
        self.enc_bit(e, s, nz);
        self.h0 = (u8::from(nz) + self.h0 * 2) & 3;
        if !nz {
            self.hl = 0;
            return;
        }
        if self.cfg.sgn != 0 {
            let s = self.bsg + self.h1 as u32;
            self.enc_bit(e, s, neg);
            self.h1 = if self.cfg.shist == 1 {
                u8::from(neg)
            } else {
                (u8::from(neg) + self.h1 * 2) & 3
            };
        }
        let n = 31 - r.leading_zeros();
        assert!(
            n < (1u32 << self.cfg.depth),
            "value {r} exceeds a depth-{} length tree",
            self.cfg.depth
        );
        let base = self.blen + self.hl as u32 * self.wlen;
        let mut idx = 1u32;
        for i in (0..self.cfg.depth).rev() {
            let b = ((1u32 << self.cfg.depth | n) >> i) & 1 != 0;
            self.enc_bit(e, base + idx, b);
            idx = idx * 2 + u32::from(b);
        }
        self.hl = (n + 1) as u8;
        let base = self.bmant
            + if self.cfg.bank != 0 {
                n * self.wmant
            } else {
                0
            };
        let mut idx = 1u32;
        if n > 0 {
            for i in (0..n).rev() {
                let b = (r >> i) & 1 != 0;
                self.enc_bit(e, base + idx, b);
                if idx < u32::from(self.cfg.freeze) {
                    idx = ((idx * 2) | u32::from(b)) & (2 * u32::from(self.cfg.freeze) - 1);
                }
            }
        }
    }

    /// Decode one value (`mdl_dec`).
    pub fn decode(&mut self, d: &mut Decoder<'_>) -> u32 {
        let s = self.h0 as u32;
        let nz = self.dec_bit(d, s);
        self.h0 = (u8::from(nz) + self.h0 * 2) & 3;
        if !nz {
            self.hl = 0;
            return self.inv(0);
        }
        let mut neg = false;
        if self.cfg.sgn != 0 {
            let s = self.bsg + self.h1 as u32;
            neg = self.dec_bit(d, s);
            self.h1 = if self.cfg.shist == 1 {
                u8::from(neg)
            } else {
                (u8::from(neg) + self.h1 * 2) & 3
            };
        }
        let base = self.blen + self.hl as u32 * self.wlen;
        let mut idx = 1u32;
        for _ in 0..self.cfg.depth {
            idx = idx * 2 + u32::from(self.dec_bit(d, base + idx));
        }
        let n = idx - (1u32 << self.cfg.depth);
        self.hl = (n + 1) as u8;
        let base = self.bmant
            + if self.cfg.bank != 0 {
                n * self.wmant
            } else {
                0
            };
        let mut idx = 1u32;
        let mut r = 1u32;
        if n > 0 {
            for _ in (0..n).rev() {
                let b = self.dec_bit(d, base + idx);
                r = r * 2 + u32::from(b);
                if idx < u32::from(self.cfg.freeze) {
                    idx = ((idx * 2) | u32::from(b)) & (2 * u32::from(self.cfg.freeze) - 1);
                }
            }
        }
        self.inv(if neg { 0u32.wrapping_sub(r) } else { r })
    }
}
