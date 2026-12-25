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

//! The balrogg model range coder (`src/coder/rc.c`).
//!
//! This is the same coder as [`blr_core::rc`], but the model layer drives it
//! with explicit cumulative intervals (`orc_enc_cum`, `orc_dec_uni`) instead
//! of the fixed CELT bit models, so the range/code state is exposed here.

/// Lower bound of the normalisation loop (`RC_TOP`).
pub const RC_TOP: u32 = 0x0100_0000;
/// Initial probability (`RC_PINIT`).
pub const RC_PINIT: u32 = 0x8000;

/// Range encoder.
pub struct Enc {
    low: u32,
    range: u32,
    carry: u32,
    cache: u8,
    pending: usize,
    out: Vec<u8>,
}

impl Enc {
    /// `rc_enc_init`.
    pub fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            carry: 0,
            cache: 0,
            pending: 1,
            out: Vec::new(),
        }
    }

    #[inline]
    fn put(&mut self, b: u8) {
        self.out.push(b);
    }

    #[cold]
    fn shift(&mut self) {
        if self.low < 0xFF00_0000 || self.carry != 0 {
            self.put(self.cache.wrapping_add(self.carry as u8));
            while {
                self.pending -= 1;
                self.pending != 0
            } {
                self.put(0xFFu8.wrapping_add(self.carry as u8));
            }
            self.cache = (self.low >> 24) as u8;
            self.pending = 0;
            self.carry = 0;
        }
        self.pending += 1;
        self.low <<= 8;
    }

    /// `rc_norm`.
    #[inline]
    pub fn norm(&mut self) {
        while self.range < RC_TOP {
            self.shift();
            self.range <<= 8;
        }
    }

    /// `rc_addlow`.
    #[inline]
    pub fn add_low(&mut self, split: u32) {
        let lo = self.low.wrapping_add(split);
        if lo < self.low {
            assert_eq!(self.carry, 0, "range coder: two carries pending");
            self.carry = 1;
        }
        self.low = lo;
    }

    /// Current range (`e->range`).
    #[inline]
    pub fn range(&self) -> u32 {
        self.range
    }

    /// Set the range.
    #[inline]
    pub fn set_range(&mut self, range: u32) {
        self.range = range;
    }

    /// Raw bit coding (`rc_enc_bit_raw`).
    #[inline]
    pub fn enc_bit_raw(&mut self, prob: u32, bit: bool) {
        let split = (self.range >> 16).wrapping_mul(prob);
        if bit {
            self.add_low(split);
            self.range = self.range.wrapping_sub(split);
        } else {
            self.range = split;
        }
        self.norm();
    }

    /// Encode a cumulative interval (`orc_enc_cum`).
    #[inline]
    pub fn enc_cum(&mut self, fl: u32, fh: u32, ft: u32) {
        debug_assert!(fl < fh && fh <= ft && ft <= 1 << 17);
        let r = orc_div(self.range, ft);
        self.add_low(r.wrapping_mul(fl));
        self.range = if fh < ft {
            r.wrapping_mul(fh - fl)
        } else {
            self.range.wrapping_sub(r.wrapping_mul(fl))
        };
        self.norm();
    }

    /// Encode raw bits (`rc_enc_bits`).
    pub fn enc_bits(&mut self, mut v: u64, mut n: u32) {
        while n > 0 {
            n -= 1;
            self.enc_bit_raw(RC_PINIT, (v >> n) & 1 != 0);
        }
        v = 0;
        let _ = v;
    }

    /// Finish the stream (`rc_enc_finish`), dropping the leading carry byte.
    pub fn finish(mut self) -> Vec<u8> {
        if self.range > 0x0200_0000 {
            self.range = 0x0080_0000;
            self.add_low(0x0100_0000);
        } else {
            self.range = 0x0000_8000;
            self.add_low(0x0080_0000);
        }
        loop {
            self.shift();
            self.range <<= 8;
            if self.range >= RC_TOP {
                break;
            }
        }
        self.put(self.cache);
        while {
            self.pending -= 1;
            self.pending != 0
        } {
            self.put(0xFF);
        }
        self.pending = 0;
        assert!(!self.out.is_empty(), "range coder produced no bytes");
        assert_eq!(self.out[0], 0, "internal: range coder leading byte");
        self.out.remove(0);
        self.out
    }

    /// Raw encoder state for diagnostics.
    pub fn state(&self) -> (u32, u32, u32, usize) {
        (self.low, self.range, self.carry, self.pending)
    }

    /// Bytes emitted so far (without finishing).
    pub fn bytes(&self) -> &[u8] {
        &self.out
    }
}

impl Default for Enc {
    fn default() -> Self {
        Self::new()
    }
}

/// Range decoder over a byte buffer.
pub struct Dec {
    data: Vec<u8>,
    pos: usize,
    code: u32,
    range: u32,
}

impl Dec {
    /// `rc_dec_init`.
    pub fn new(data: Vec<u8>) -> Self {
        let n = data.len().min(4);
        let mut code = 0u32;
        for (i, &b) in data[..n].iter().enumerate() {
            code |= (b as u32) << (24 - 8 * i);
        }
        Self {
            data,
            pos: n,
            code,
            range: u32::MAX,
        }
    }

    #[inline]
    fn get(&mut self) -> u8 {
        if self.pos >= self.data.len() {
            self.pos += 1;
            0
        } else {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        }
    }

    /// `rc_dec_norm`.
    #[inline]
    pub fn norm(&mut self) {
        while self.range < RC_TOP {
            self.code = self.code << 8 | self.get() as u32;
            self.range <<= 8;
        }
    }

    /// Raw bit decoding without an implicit normalisation (`rc_dec_bit_ready`).
    #[inline]
    pub fn dec_bit_ready(&mut self, prob: u32) -> bool {
        let split = (self.range >> 16).wrapping_mul(prob);
        if self.code < split {
            self.range = split;
            false
        } else {
            self.code -= split;
            self.range -= split;
            true
        }
    }

    /// Raw bit decoding (`rc_dec_bit_raw`).
    #[inline]
    pub fn dec_bit_raw(&mut self, prob: u32) -> bool {
        self.norm();
        self.dec_bit_ready(prob)
    }

    /// Uniform symbol in `[0, ft)` (`orc_dec_uni`).
    #[inline]
    pub fn dec_uni(&mut self, ft: u32) -> u32 {
        self.norm();
        let e = orc_div(self.range, ft);
        let s = if ft == 2 {
            u32::from(self.code >= e)
        } else {
            (self.code / e).min(ft - 1)
        };
        self.code -= e.wrapping_mul(s);
        self.range = if s + 1 < ft {
            e
        } else {
            self.range.wrapping_sub(e.wrapping_mul(s))
        };
        s
    }

    /// Raw bits (`rc_dec_bits`).
    pub fn dec_bits(&mut self, n: u32) -> u64 {
        let mut v = 0u64;
        for _ in 0..n {
            v = (v << 1) | u64::from(self.dec_bit_raw(RC_PINIT));
        }
        v
    }

    /// Current code.
    #[inline]
    pub fn code(&self) -> u32 {
        self.code
    }
    /// Current range.
    #[inline]
    pub fn range(&self) -> u32 {
        self.range
    }
    /// Set the code.
    #[inline]
    pub fn set_code(&mut self, code: u32) {
        self.code = code;
    }
    /// Set the range.
    #[inline]
    pub fn set_range(&mut self, range: u32) {
        self.range = range;
    }

    /// `rc_dec_spent`.
    pub fn spent(&self) -> bool {
        self.pos > self.data.len().saturating_add(64)
    }

    /// Input bytes consumed.
    pub fn position(&self) -> usize {
        self.pos
    }
}

#[inline]
fn orc_div(range: u32, ft: u32) -> u32 {
    if ft & (ft - 1) != 0 {
        range / ft
    } else {
        range >> (ilog(ft) - 1)
    }
}

#[inline]
fn ilog(v: u32) -> u32 {
    32 - v.leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cum_roundtrip() {
        // A small static distribution.
        let cum = [0u32, 3, 7, 8, 16];
        let vals = [0usize, 1, 2, 3, 2, 1, 0, 3, 1, 1];
        let mut e = Enc::new();
        for &v in &vals {
            e.enc_cum(cum[v], cum[v + 1], cum[4]);
        }
        let out = e.finish();
        let mut d = Dec::new(out);
        for &v in &vals {
            d.norm();
            let ft = cum[4];
            let step = d.range() / ft;
            let s = (d.code() / step).min(ft - 1);
            let mut k = 0;
            while cum[k + 1] <= s {
                k += 1;
            }
            d.set_code(d.code() - step * cum[k]);
            d.set_range(if k + 1 < 4 {
                step * (cum[k + 1] - cum[k])
            } else {
                d.range() - step * cum[k]
            });
            assert_eq!(k, v);
        }
    }
}
