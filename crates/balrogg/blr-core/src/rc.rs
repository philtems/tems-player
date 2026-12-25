// SPDX-License-Identifier: GPL-3.0-only

//! The balrogg range coder and its adaptive bit models.
//!
//! This is a faithful port of `src/coder/rc.h` and `src/coder/rc.c`. Two
//! properties matter more than speed here:
//!
//! * the encoder must produce **byte-identical** output to balrogg 1.7, and
//! * the decoder must reproduce the same bits from an archive.
//!
//! All arithmetic is therefore explicitly wrapping 32-bit arithmetic, with
//! the same operation order as the C code. Adapting probabilities happens
//! after the symbol has been coded, exactly as in C.
//!
//! The encoder emits one leading zero byte that is part of the coder's carry
//! handling; [`Encoder::finish`] strips it, like `rc_enc_data()` does.

use std::cell::RefCell;

/// Lower bound of the range coder's normalisation loop (`RC_TOP`).
pub const RC_TOP: u32 = 0x0100_0000;
/// Initial probability of an adaptive bit (`RC_PINIT`).
pub const RC_PINIT: u16 = 0x8000;
/// Maximum adaptation count (`RC_CNTMAX`).
pub const RC_CNTMAX: u8 = 255;
/// Default adaptation limit used by several callers (`RC_ALIM`).
pub const RC_ALIM: u8 = 120;

const RC_DIVT: [u16; 256] = make_divt();

const fn make_divt() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (65535u32 / (i as u32 + 3)) as u16;
        i += 1;
    }
    t
}

#[inline]
fn divt(count: u8) -> u32 {
    RC_DIVT[count as usize] as u32
}

/// Fixed-rate adaptation used by `rc_adapt_fixed` (no symbol counter).
#[inline]
pub fn adapt_fixed(v: u16, bit: bool) -> u16 {
    let v = v as u32;
    (if bit {
        v - (v >> 6)
    } else {
        v + ((0xFFFF - v) >> 6)
    }) as u16
}

/// One adaptation step with an explicit rate (`rc_adapt_prob`).
#[inline]
pub fn adapt_prob(v: u32, rate: u32, bit: bool) -> u16 {
    (if bit {
        v - ((v * rate) >> 16)
    } else {
        v + (((0xFFFF - v) * rate) >> 16)
    }) as u16
}

/// Adaptation with a saturating counter (`rc_adapt`).
#[inline]
pub fn adapt(v: u16, count: &mut u8, lim: i32, bit: bool) -> u16 {
    let c = *count as u32;
    let rate = divt(*count);
    if (c as i32) < lim {
        *count = (c + 1) as u8;
    }
    adapt_prob(v as u32, rate, bit)
}

/// Extract the probability from a packed state (`rc_packed_prob`).
#[inline]
pub fn packed_prob(state: u32) -> u32 {
    (state & 0xFFFF) ^ RC_PINIT as u32
}

/// Adapt a packed state (probability in the low 16 bits, counter above).
#[inline]
pub fn adapt_packed(state: u32, lim: i32, bit: bool) -> u32 {
    let count = state >> 16;
    let rate = divt(count.min(RC_CNTMAX as u32) as u8);
    let p = adapt_prob(packed_prob(state), rate, bit) as u32;
    let bump = u32::from((count as i32) < lim);
    (p ^ RC_PINIT as u32) | ((count + bump) << 16)
}

/// Initialise a slice of plain adaptive probabilities.
pub fn probs_init(p: &mut [u16]) {
    p.fill(RC_PINIT);
}

const CHUNK_LOG_BYTES: usize = 1 << 20;

thread_local! {
    static CHUNK_LOG: RefCell<Option<Vec<u32>>> = const { RefCell::new(None) };
}

/// Start recording archive chunk-boundary events.
pub fn chunk_log_start() {
    CHUNK_LOG.with(|c| *c.borrow_mut() = Some(Vec::new()));
}

/// Stop recording and return the event stream ids in order.
pub fn chunk_log_take() -> Vec<u32> {
    CHUNK_LOG.with(|c| c.borrow_mut().take().unwrap_or_default())
}

/// Range encoder.
#[derive(Debug)]
pub struct Encoder {
    low: u32,
    range: u32,
    carry: u32,
    cache: u8,
    pending: usize,
    out: Vec<u8>,
    log_id: Option<u32>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    /// Create an encoder writing to an in-memory buffer.
    pub fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            carry: 0,
            cache: 0,
            pending: 1,
            out: Vec::with_capacity(4096),
            log_id: None,
        }
    }

    /// Tag this encoder's output with an archive stream id for chunk logging.
    pub fn set_log_id(&mut self, id: Option<u32>) {
        self.log_id = id;
    }

    #[inline]
    fn put(&mut self, b: u8) {
        self.out.push(b);
        if let Some(id) = self.log_id {
            if self.out.len() > CHUNK_LOG_BYTES && self.out.len() % CHUNK_LOG_BYTES == 1 {
                CHUNK_LOG.with(|c| {
                    if let Some(v) = c.borrow_mut().as_mut() {
                        v.push(id);
                    }
                });
            }
        }
    }

    /// Number of bytes flushed so far.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    /// Whether no bytes have been flushed.
    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    #[cold]
    fn shift(&mut self) {
        if self.low < 0xFF00_0000 || self.carry != 0 {
            self.put((self.cache as u32 + self.carry) as u8);
            assert!(self.pending > 0, "range coder: pending underflow");
            while {
                self.pending -= 1;
                self.pending != 0
            } {
                self.put((0xFFu32 + self.carry) as u8);
            }
            self.cache = (self.low >> 24) as u8;
            self.pending = 0;
            self.carry = 0;
        }
        self.pending += 1;
        self.low <<= 8;
    }

    #[inline]
    fn norm(&mut self) {
        while self.range < RC_TOP {
            self.shift();
            self.range <<= 8;
        }
    }

    #[inline]
    fn add_low(&mut self, split: u32) {
        let lo = self.low.wrapping_add(split);
        if lo < self.low {
            assert_eq!(self.carry, 0, "range coder: two carries pending");
            self.carry = 1;
        }
        self.low = lo;
    }

    /// Encode one bit with a raw (non-adapting) probability.
    #[inline]
    pub fn encode_bit_raw(&mut self, prob: u32, bit: bool) {
        let split = (self.range >> 16) * prob;
        if bit {
            self.add_low(split);
            self.range -= split;
        } else {
            self.range = split;
        }
        self.norm();
    }

    /// Encode one bit and adapt its probability (`rc_enc_bit`).
    #[inline]
    pub fn encode_bit(&mut self, p: &mut u16, bit: bool) {
        let v = *p as u32;
        let split = (self.range >> 16) * v;
        if bit {
            self.add_low(split);
            self.range -= split;
        } else {
            self.range = split;
        }
        *p = adapt_fixed(*p, bit);
        self.norm();
    }

    /// Encode one bit with a packed probability/counter state.
    #[inline]
    pub fn encode_bit_packed(&mut self, p: &mut u32, lim: i32, bit: bool) {
        let state = *p;
        let v = packed_prob(state);
        let split = (self.range >> 16) * v;
        if bit {
            self.add_low(split);
            self.range -= split;
        } else {
            self.range = split;
        }
        *p = adapt_packed(state, lim, bit);
        self.norm();
    }

    /// Encode one bit with an explicit adaptation counter (`rc_enc_bit_ad`).
    #[inline]
    pub fn encode_bit_ad(&mut self, p: &mut u16, count: &mut u8, lim: i32, bit: bool) {
        let v = *p as u32;
        let split = (self.range >> 16) * v;
        if bit {
            self.add_low(split);
            self.range -= split;
        } else {
            self.range = split;
        }
        *p = adapt(*p, count, lim, bit);
        self.norm();
    }

    /// Encode `n` raw bits, most significant first (`rc_enc_bits`).
    pub fn encode_bits(&mut self, v: u64, n: u32) {
        for i in (0..n).rev() {
            self.encode_bit_raw(RC_PINIT as u32, (v >> i) & 1 != 0);
        }
    }

    /// Finish the stream and return the bytes to store.
    ///
    /// The C encoder writes a leading zero byte for its carry handling and
    /// returns `buf + 1`; this method returns the same slice as an owned
    /// buffer.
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
        assert!(self.pending > 0, "range coder: pending underflow");
        while {
            self.pending -= 1;
            self.pending != 0
        } {
            self.put(0xFF);
        }
        self.pending = 0;
        assert!(!self.out.is_empty(), "range coder produced no bytes");
        assert_eq!(
            self.out[0], 0,
            "internal: range coder leading byte is not zero"
        );
        self.out.remove(0);
        self.out
    }
}

/// Range decoder over an in-memory buffer.
#[derive(Debug)]
pub struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
    code: u32,
    range: u32,
}

impl<'a> Decoder<'a> {
    /// Create a decoder for `data`, mirroring `rc_dec_init`.
    pub fn new(data: &'a [u8]) -> Self {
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

    #[inline]
    fn norm(&mut self) {
        while self.range < RC_TOP {
            self.code = (self.code << 8) | self.get() as u32;
            self.range <<= 8;
        }
    }

    /// Normalise the decoder before a manual raw bit decode.
    #[inline]
    pub fn normalize(&mut self) {
        self.norm();
    }

    /// Decode one bit with a raw probability.
    #[inline]
    pub fn decode_bit_raw(&mut self, prob: u32) -> bool {
        self.norm();
        self.decode_bit_ready(prob)
    }

    /// Decode a bit without normalising first (`rc_dec_bit_ready`).
    #[inline]
    pub fn decode_bit_ready(&mut self, prob: u32) -> bool {
        let split = (self.range >> 16) * prob;
        if self.code < split {
            self.range = split;
            false
        } else {
            self.code -= split;
            self.range -= split;
            true
        }
    }

    /// Decode one bit and adapt its probability (`rc_dec_bit`).
    #[inline]
    pub fn decode_bit(&mut self, p: &mut u16) -> bool {
        self.norm();
        let v = *p as u32;
        let split = (self.range >> 16) * v;
        let bit = if self.code < split {
            self.range = split;
            false
        } else {
            self.code -= split;
            self.range -= split;
            true
        };
        *p = adapt_fixed(*p, bit);
        bit
    }

    /// Decode one bit with a packed probability/counter state.
    #[inline]
    pub fn decode_bit_packed(&mut self, p: &mut u32, lim: i32) -> bool {
        self.norm();
        let state = *p;
        let v = packed_prob(state);
        let split = (self.range >> 16) * v;
        let bit = if self.code < split {
            self.range = split;
            false
        } else {
            self.code -= split;
            self.range -= split;
            true
        };
        *p = adapt_packed(state, lim, bit);
        bit
    }

    /// Decode one bit with an explicit adaptation counter.
    #[inline]
    pub fn decode_bit_ad(&mut self, p: &mut u16, count: &mut u8, lim: i32) -> bool {
        self.norm();
        let v = *p as u32;
        let split = (self.range >> 16) * v;
        let bit = if self.code < split {
            self.range = split;
            false
        } else {
            self.code -= split;
            self.range -= split;
            true
        };
        *p = adapt(*p, count, lim, bit);
        bit
    }

    /// Decode `n` raw bits, most significant first (`rc_dec_bits`).
    pub fn decode_bits(&mut self, n: u32) -> u64 {
        let mut v = 0u64;
        for _ in 0..n {
            v = (v << 1) | u64::from(self.decode_bit_raw(RC_PINIT as u32));
        }
        v
    }

    /// Whether the decoder has read past its input (plus the C slack).
    pub fn spent(&self) -> bool {
        self.pos > self.data.len().saturating_add(64)
    }

    /// Number of input bytes consumed (including virtual zero padding).
    pub fn position(&self) -> usize {
        self.pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divt_matches_c() {
        assert_eq!(RC_DIVT[0], 21845);
        assert_eq!(RC_DIVT[255], 254);
    }

    #[test]
    fn adaptation_is_bounded() {
        let mut p = RC_PINIT;
        for _ in 0..10_000 {
            p = adapt_fixed(p, true);
        }
        assert!(p > 0 && p < 0xFFFF);
        for _ in 0..10_000 {
            p = adapt_fixed(p, false);
        }
        assert!(p > 0 && p < 0xFFFF);
    }

    #[test]
    fn simple_roundtrip() {
        let bits: Vec<bool> = (0..10_000).map(|i| (i * 37 + i / 3) % 5 < 2).collect();
        let mut enc = Encoder::new();
        let mut p = probs_ctor();
        for &b in &bits {
            enc.encode_bit(&mut p, b);
        }
        let out = enc.finish();
        let mut dec = Decoder::new(&out);
        let mut q = probs_ctor();
        for &b in &bits {
            assert_eq!(dec.decode_bit(&mut q), b);
        }
        assert!(!dec.spent());
    }

    fn probs_ctor() -> u16 {
        RC_PINIT
    }
}
