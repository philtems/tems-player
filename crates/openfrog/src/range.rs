#![forbid(unsafe_code)]
/// OptimFROG's 31-bit carry-safe range encoder.
#[derive(Debug)]
pub(crate) struct RangeEncoder {
    low: u64,
    range: u32,
    cache: u8,
    cache_size: u64,
    out: Vec<u8>,
}

impl RangeEncoder {
    pub(crate) fn new() -> Self {
        Self {
            low: 0,
            range: 0x8000_0000,
            cache: 0,
            cache_size: 1,
            out: Vec::new(),
        }
    }

    fn shift_low(&mut self) {
        let low = self.low;
        if low < 0x7F80_0000 || (low >> 31) != 0 {
            let carry = ((low >> 31) & 0xFF) as u8;
            let mut temp = self.cache;
            loop {
                self.out.push(temp.wrapping_add(carry));
                temp = 0xFF;
                self.cache_size -= 1;
                if self.cache_size == 0 {
                    break;
                }
            }
            self.cache = ((low >> 23) & 0xFF) as u8;
        }
        self.cache_size += 1;
        self.low = (low & 0x7F_FFFF) << 8;
    }

    fn normalize(&mut self) {
        while self.range <= 0x80_0000 {
            self.shift_low();
            self.range = self.range.wrapping_shl(8);
        }
    }

    /// Encode one symbol whose cumulative frequency is `cum` and frequency is
    /// `freq` out of `total`. The last symbol also receives the rounding
    /// remainder, exactly like the OptimFROG decoder.
    pub(crate) fn encode_interval(&mut self, cum: u64, freq: u64, total: u64) {
        debug_assert!(total > 0);
        debug_assert!(cum + freq <= total);
        let unit = (self.range as u64) / total;
        self.low += unit * cum;
        if cum + freq == total {
            self.range = (self.range as u64 - unit * cum) as u32;
        } else {
            self.range = (unit * freq) as u32;
        }
        self.normalize();
    }

    /// Encode a uniformly distributed value in `0..total`.
    pub(crate) fn encode_uniform(&mut self, value: u64, total: u64) {
        debug_assert!(value < total);
        self.encode_interval(value, 1, total);
    }

    /// Encode an unsigned value made of `bits` bits, least-significant 12-bit
    /// chunks first, matching the decoder's variable-width raw value reader.
    pub(crate) fn encode_bits(&mut self, mut value: u64, mut bits: u32) {
        while bits > 12 {
            self.encode_uniform(value & 0xFFF, 4096);
            value >>= 12;
            bits -= 12;
        }
        if bits > 0 {
            let mask = (1u64 << bits) - 1;
            self.encode_uniform(value & mask, 1u64 << bits);
        }
    }

    /// Encode a signed value stored on `bits` bits (two's complement).
    pub(crate) fn encode_signed_bits(&mut self, value: i64, bits: u32) {
        let raw = if bits == 64 {
            value as u64
        } else if bits == 0 {
            0
        } else {
            (value as u64) & ((1u64 << bits) - 1)
        };
        self.encode_bits(raw, bits);
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        // The first byte is a guard/header byte; the reference decoder ignores it.
        self.out
    }
}

pub(crate) fn floor_log2(x: u64) -> u32 {
    debug_assert!(x > 0);
    63 - x.leading_zeros()
}
