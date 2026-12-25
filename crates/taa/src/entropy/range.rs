//! Binary range coder (Annex C).
//!
//! Variant of the LZMA range coder: 32-bit range, 64-bit low, 11-bit
//! probabilities updated with a shift of 5, byte-wise renormalisation and a
//! five-byte flush. The byte-level behaviour is normative; see
//! `docs/taa-format-v1.md`, Annexe C.

/// Number of probability bits.
pub const PROB_BITS: u32 = 11;

/// Total probability mass (`1 << PROB_BITS`).
pub const PROB_TOTAL: u16 = 1 << PROB_BITS;

/// Adaptation shift for probabilities.
pub const MOVE_BITS: u32 = 5;

/// Renormalisation threshold.
const TOP: u32 = 1 << 24;

/// A binary probability, in `[1, 2047]`.
pub type Prob = u16;

/// Initial probability (0.5).
pub const PROB_INIT: Prob = PROB_TOTAL / 2;

/// Optional per-model-component bit accounting, for encoder analysis.
///
/// Disabled by default. Enable with [`stats::enable`], reset once per frame
/// with [`stats::reset_frame`], and read with [`stats::snapshot`]. The costs
/// are `-log2(p)` estimates, so they add up to the ideal entropy rather than
/// the exact byte count.
pub mod stats {
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Component of the model that produced a symbol.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Cat {
        Gain = 0,
        Stereo,
        Scalefactor,
        Pns,
        Intensity,
        Active,
        Zero,
        Exponent,
        Mantissa,
        Sign,
        Tns,
        Pvq,
    }

    const CATEGORIES: usize = 12;

    /// Accumulated ideal bits per component.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct BitStats {
        pub gain: f64,
        pub stereo: f64,
        pub scalefactor: f64,
        pub pns: f64,
        pub intensity: f64,
        pub active: f64,
        pub zero: f64,
        pub exponent: f64,
        pub mantissa: f64,
        pub sign: f64,
        pub tns: f64,
        pub pvq: f64,
        pub magnitudes: [u64; 16],
        pub zero_count: u64,
        pub nonzero_count: u64,
        pub pvq_bands: u64,
        pub pvq_used: u64,
    }

    impl BitStats {
        pub fn total(&self) -> f64 {
            self.gain
                + self.stereo
                + self.scalefactor
                + self.pns
                + self.intensity
                + self.active
                + self.zero
                + self.exponent
                + self.mantissa
                + self.sign
                + self.tns
                + self.pvq
        }
    }

    static ENABLED: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static CURRENT: Cell<usize> = const { Cell::new(0) };
        static BITS: RefCell<[f64; CATEGORIES]> = const { RefCell::new([0.0; CATEGORIES]) };
        static MAGNITUDES: RefCell<[u64; 16]> = const { RefCell::new([0; 16]) };
        static ZERO_COUNT: Cell<u64> = const { Cell::new(0) };
        static NONZERO_COUNT: Cell<u64> = const { Cell::new(0) };
        static PVQ_BANDS: Cell<u64> = const { Cell::new(0) };
        static PVQ_USED: Cell<u64> = const { Cell::new(0) };
    }

    pub fn enable(enabled: bool) {
        ENABLED.store(enabled, Ordering::Relaxed);
    }

    pub fn enabled() -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    pub fn set_category(category: Cat) {
        if enabled() {
            CURRENT.with(|slot| slot.set(category as usize));
        }
    }

    pub fn reset_frame() {
        if enabled() {
            BITS.with(|slot| *slot.borrow_mut() = [0.0; CATEGORIES]);
            MAGNITUDES.with(|slot| *slot.borrow_mut() = [0; 16]);
            ZERO_COUNT.with(|slot| slot.set(0));
            NONZERO_COUNT.with(|slot| slot.set(0));
            PVQ_BANDS.with(|slot| slot.set(0));
            PVQ_USED.with(|slot| slot.set(0));
        }
    }

    pub fn add_pvq(used: bool) {
        if enabled() {
            PVQ_BANDS.with(|slot| slot.set(slot.get() + 1));
            if used {
                PVQ_USED.with(|slot| slot.set(slot.get() + 1));
            }
        }
    }

    pub fn add_zero(nonzero: bool) {
        if enabled() {
            if nonzero {
                NONZERO_COUNT.with(|slot| slot.set(slot.get() + 1));
            } else {
                ZERO_COUNT.with(|slot| slot.set(slot.get() + 1));
            }
        }
    }

    pub fn add_magnitude(magnitude: u32) {
        if enabled() {
            let index = magnitude.min(15) as usize;
            MAGNITUDES.with(|slot| slot.borrow_mut()[index] += 1);
        }
    }

    pub fn add(prob: u16, bit: bool) {
        if !enabled() {
            return;
        }
        let p0 = f64::from(prob) / 2048.0;
        let p = if bit { 1.0 - p0 } else { p0 };
        let cost = -(p.max(1e-12)).log2();
        let category = CURRENT.with(Cell::get);
        BITS.with(|slot| slot.borrow_mut()[category] += cost);
    }

    pub fn add_bypass() {
        if !enabled() {
            return;
        }
        let category = CURRENT.with(Cell::get);
        BITS.with(|slot| slot.borrow_mut()[category] += 1.0);
    }

    pub fn snapshot() -> BitStats {
        BITS.with(|slot| {
            let bits = *slot.borrow();
            BitStats {
                gain: bits[Cat::Gain as usize],
                stereo: bits[Cat::Stereo as usize],
                scalefactor: bits[Cat::Scalefactor as usize],
                pns: bits[Cat::Pns as usize],
                intensity: bits[Cat::Intensity as usize],
                active: bits[Cat::Active as usize],
                zero: bits[Cat::Zero as usize],
                exponent: bits[Cat::Exponent as usize],
                mantissa: bits[Cat::Mantissa as usize],
                sign: bits[Cat::Sign as usize],
                tns: bits[Cat::Tns as usize],
                pvq: bits[Cat::Pvq as usize],
                magnitudes: MAGNITUDES.with(|slot| *slot.borrow()),
                zero_count: ZERO_COUNT.with(Cell::get),
                nonzero_count: NONZERO_COUNT.with(Cell::get),
                pvq_bands: PVQ_BANDS.with(Cell::get),
                pvq_used: PVQ_USED.with(Cell::get),
            }
        })
    }
}

/// Range encoder.
#[derive(Debug, Clone)]
pub struct RangeEncoder {
    low: u64,
    range: u32,
    cache: u8,
    cache_size: u64,
    out: Vec<u8>,
}

impl Default for RangeEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl RangeEncoder {
    /// Create a fresh encoder.
    pub fn new() -> Self {
        Self {
            low: 0,
            range: 0xFFFF_FFFF,
            cache: 0,
            cache_size: 1,
            out: Vec::with_capacity(1024),
        }
    }

    /// The range-coder carry handling (Annexe C.2).
    #[inline(always)]
    fn shift_low(&mut self) {
        if self.low < 0xFF00_0000 || self.low > 0xFFFF_FFFF {
            let carry = (self.low >> 32) as u8;
            let mut temp = self.cache;
            loop {
                self.out.push(temp.wrapping_add(carry));
                temp = 0xFF;
                self.cache_size -= 1;
                if self.cache_size == 0 {
                    break;
                }
            }
            self.cache = (self.low >> 24) as u8;
        }
        self.cache_size += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }

    /// Encode one bit with an adaptive probability.
    #[inline(always)]
    pub fn encode_bit(&mut self, prob: &mut Prob, bit: bool) {
        stats::add(*prob, bit);
        let bound = (self.range >> PROB_BITS) * u32::from(*prob);
        if bit {
            self.low += u64::from(bound);
            self.range -= bound;
            *prob -= *prob >> MOVE_BITS;
        } else {
            self.range = bound;
            *prob += (PROB_TOTAL - *prob) >> MOVE_BITS;
        }
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    /// Encode one bit with a fixed probability of 1/2, without adaptation.
    #[inline(always)]
    pub fn encode_bypass(&mut self, bit: bool) {
        stats::add_bypass();
        let bound = (self.range >> PROB_BITS) * u32::from(PROB_INIT);
        if bit {
            self.low += u64::from(bound);
            self.range -= bound;
        } else {
            self.range = bound;
        }
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    /// Flush the encoder and return the emitted bytes.
    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        self.out
    }
}

/// Range decoder.
#[derive(Debug)]
pub struct RangeDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
}

impl<'a> RangeDecoder<'a> {
    /// Initialise a decoder over a byte slice. Reads past the end return 0.
    pub fn new(data: &'a [u8]) -> Self {
        let mut dec = Self {
            data,
            pos: 0,
            range: 0xFFFF_FFFF,
            code: 0,
        };
        for _ in 0..5 {
            dec.code = (dec.code << 8) | u32::from(dec.next_byte());
        }
        dec
    }

    fn next_byte(&mut self) -> u8 {
        let byte = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        byte
    }

    /// Decode one bit with an adaptive probability.
    pub fn decode_bit(&mut self, prob: &mut Prob) -> bool {
        let bound = (self.range >> PROB_BITS) * u32::from(*prob);
        let bit = if self.code < bound {
            self.range = bound;
            *prob += (PROB_TOTAL - *prob) >> MOVE_BITS;
            false
        } else {
            self.code -= bound;
            self.range -= bound;
            *prob -= *prob >> MOVE_BITS;
            true
        };
        while self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(self.next_byte());
        }
        bit
    }

    /// Decode one bit with a fixed probability of 1/2, without adaptation.
    pub fn decode_bypass(&mut self) -> bool {
        let bound = (self.range >> PROB_BITS) * u32::from(PROB_INIT);
        let bit = if self.code < bound {
            self.range = bound;
            false
        } else {
            self.code -= bound;
            self.range -= bound;
            true
        };
        while self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(self.next_byte());
        }
        bit
    }
}
