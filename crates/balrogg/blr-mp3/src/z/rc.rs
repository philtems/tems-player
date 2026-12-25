// SPDX-License-Identifier: GPL-3.0-only

//! Binary range coder and counter models for the `z` engine.
//!
//! Port of `src/mp3/zrc.c` and `src/mp3/zrc.h`.  The C code reads and writes a
//! `bstream` over a `FILE`; here the same byte stream lives in memory.  An
//! encoder owns its output buffer, a decoder borrows its input.

const RC_TOP: u32 = 0x0100_0000;

/// One adaptive binary probability (`ctr` in C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ctr {
    /// Probability of a zero bit, scaled to 15 bits.
    pub p: u16,
    /// Adaptation count.
    pub n: u16,
}

impl Default for Ctr {
    fn default() -> Self {
        Self { p: 0x4000, n: 1 }
    }
}

/// Initialise every counter to `(0x4000, 1)`.
pub fn counters_init(c: &mut [Ctr]) {
    for x in c {
        *x = Ctr::default();
    }
}

/// Update one counter after coding `bit` (`counter_update` in C).
pub(crate) fn counter_update(c: &mut Ctr, bit: bool, rates: &[u16], bias: u32) {
    let mut n = u32::from(c.n) + 1;
    if i32::from(rates[0]) < n as i32 {
        n = u32::from(rates[0]);
    }
    c.n = n as u16;
    let r = u32::from(rates[n as usize]);
    let mut t = (bias.wrapping_mul(r) as i32) >> 15;
    if !bit {
        t = r as i32 - t;
    }
    let p = ((((0x8000 - r).wrapping_mul(u32::from(c.p)) + 0x7fff) >> 15) as i32) + t;
    c.p = p.clamp(1, 0x7fff) as u16;
}

/// Binary range coder.
pub struct Rc<'a> {
    decoding: bool,
    input: &'a [u8],
    pos: usize,
    out: Vec<u8>,
    low: u32,
    code: u32,
    range: u32,
    ffnum: u32,
    carry: u32,
    cache: i32,
    nbytes: u32,
}

impl Rc<'_> {
    /// Create an encoder.
    pub fn encoder() -> Self {
        Self {
            decoding: false,
            input: &[],
            pos: 0,
            out: Vec::new(),
            low: 0,
            code: 0,
            range: 0xffff_ffff,
            ffnum: 0,
            carry: 0,
            cache: 0,
            nbytes: 0,
        }
    }

    /// Create a decoder over `input`.
    pub fn decoder(input: &[u8]) -> Rc<'_> {
        let mut rc = Rc {
            decoding: true,
            input,
            pos: 0,
            out: Vec::new(),
            low: 0,
            code: 0,
            range: 0xffff_ffff,
            ffnum: 0,
            carry: 0,
            cache: 0,
            nbytes: 0,
        };
        for _ in 0..5 {
            let b = rc.getc();
            rc.code = (rc.code << 8).wrapping_add(b);
        }
        rc
    }

    fn getc(&mut self) -> u32 {
        if self.pos < self.input.len() {
            let b = self.input[self.pos];
            self.pos += 1;
            u32::from(b)
        } else {
            0xffff_ffff
        }
    }

    fn putc(&mut self, b: u8) {
        self.out.push(b);
    }

    fn shift_low(&mut self) {
        let low = self.low;
        if low < 0xff00_0000 || self.carry != 0 {
            self.putc((self.carry as i32).wrapping_add(self.cache) as u8);
            while self.ffnum > 0 {
                self.putc((self.carry as i32).wrapping_sub(1) as u8);
                self.ffnum -= 1;
            }
            self.carry = 0;
            self.cache = (low as i32) >> 24;
        } else {
            self.ffnum += 1;
        }
        self.low = low << 8;
    }

    /// Finish an encoder (`rc_flush`).
    pub fn finish(&mut self) {
        for _ in 0..5 {
            self.shift_low();
        }
    }

    /// Consume the encoder output buffer.
    pub fn into_bytes(self) -> Vec<u8> {
        self.out
    }

    /// Whether this coder is decoding.
    pub fn is_decoding(&self) -> bool {
        self.decoding
    }

    /// Number of renorm bytes coded so far (`rc.nbytes` in C).
    pub fn nbytes(&self) -> u32 {
        self.nbytes
    }

    /// Code one bit with probability `p0` of being zero (`rc_bit`).
    pub fn rc_bit(&mut self, p0: u32, bit: bool) -> bool {
        let range = self.range;
        let r0 = if range < 0x1000_0000 {
            (p0 * (range >> 11)) >> 4
        } else {
            p0 * (range >> 15)
        };
        let mut bit = bit;
        let mut range = range;
        if !self.decoding {
            if bit {
                let old = self.low;
                let low = old.wrapping_add(r0);
                if low < old {
                    self.carry = self.carry.wrapping_add(1);
                }
                self.low = low;
                range = range.wrapping_sub(r0);
            } else {
                range = r0;
            }
            while range < RC_TOP {
                self.nbytes += 1;
                self.range = range << 8;
                self.shift_low();
                range = self.range;
            }
        } else {
            if self.code < r0 {
                bit = false;
                range = r0;
            } else {
                bit = true;
                self.code = self.code.wrapping_sub(r0);
                range = range.wrapping_sub(r0);
            }
            while range < RC_TOP {
                self.nbytes += 1;
                range <<= 8;
                self.code = (self.code << 8).wrapping_add(self.getc());
            }
        }
        self.range = range;
        bit
    }

    /// Code `nbits` raw bits (`rc_raw_bits`).
    pub fn raw_bits(&mut self, nbits: i32, val: u32) -> u32 {
        let mut v = 0u32;
        for i in (0..nbits).rev() {
            v |= u32::from(self.rc_bit(0x4000, (val >> i) & 1 != 0)) << i;
        }
        v
    }
}

/// Code one bit and update its counter (`code_bit`).
pub fn code_bit(rc: &mut Rc<'_>, c: &mut Ctr, bit: bool, rates: &[u16], bias: u32) -> bool {
    let bit = rc.rc_bit(u32::from(c.p), bit);
    counter_update(c, bit, rates, bias);
    bit
}

/// Forced-bit test for a bounded tree (`tree_forced_bit`).
fn tree_forced_bit(prefix: u32, i: i32, lo: i32, hi: i32) -> i32 {
    let half = 1u32 << i;
    if (prefix as i32 + half as i32 - 1) <= lo {
        1
    } else if (prefix as i32 + half as i32) >= hi {
        0
    } else {
        -1
    }
}

/// Code a bit tree (`code_tree`).
#[allow(clippy::too_many_arguments)]
pub fn code_tree(
    rc: &mut Rc<'_>,
    nodes: &mut [Ctr],
    nbits: i32,
    val: u32,
    lo: i32,
    hi: i32,
    rates: &[u16],
    bias: u32,
) -> u32 {
    let mut v = 0u32;
    for i in (0..nbits).rev() {
        let mut bit = tree_forced_bit(v, i, lo, hi);
        if bit < 0 {
            let idx = ((v + (1u32 << nbits)) >> (i + 1)) as usize;
            bit = i32::from(code_bit(
                rc,
                &mut nodes[idx],
                (val >> i) & 1 != 0,
                rates,
                bias,
            ));
        }
        v |= (bit as u32) << i;
    }
    v
}

/// `code_tree` with `lo = -1`.
#[allow(clippy::too_many_arguments)]
pub fn code_tree_lt(
    rc: &mut Rc<'_>,
    nodes: &mut [Ctr],
    nbits: i32,
    val: u32,
    hi: i32,
    rates: &[u16],
    bias: u32,
) -> u32 {
    code_tree(rc, nodes, nbits, val, -1, hi, rates, bias)
}

/// Run-length bit model (`runbit` in C).
pub struct RunBit {
    /// One counter per run length.
    pub c: [Ctr; 32],
    /// Current run length.
    pub run: i32,
    /// Previous bit.
    pub last: i32,
}

impl RunBit {
    /// Create an initialised run model.
    pub fn new() -> Self {
        let mut c = [Ctr::default(); 32];
        counters_init(&mut c);
        Self { c, run: 0, last: 0 }
    }
}

impl Default for RunBit {
    fn default() -> Self {
        Self::new()
    }
}

/// Code the next bit of a run (`code_runbit`).
pub fn code_runbit(rc: &mut Rc<'_>, r: &mut RunBit, bit: bool, rates: &[u16], bias: u32) -> bool {
    let bit = code_bit(rc, &mut r.c[r.run as usize], bit, rates, bias);
    if r.run < 31 {
        r.run += 1;
    }
    if r.run != 1 && i32::from(bit) != r.last {
        r.run = 0;
    }
    r.last = i32::from(bit);
    bit
}
