//! Small MSB-first bit reader/writer used by the mp3PRO extension layer.

/// MSB-first bit writer.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bits: Vec<bool>,
}

impl BitWriter {
    #[must_use]
    pub fn new() -> Self {
        Self { bits: Vec::new() }
    }

    #[must_use]
    pub fn with_capacity(bits: usize) -> Self {
        Self {
            bits: Vec::with_capacity(bits),
        }
    }

    pub fn write_bit(&mut self, bit: bool) {
        self.bits.push(bit);
    }

    pub fn write_bits(&mut self, value: u32, count: u8) {
        debug_assert!(count <= 32);
        for shift in (0..count).rev() {
            self.bits.push(((value >> shift) & 1) != 0);
        }
    }

    #[must_use]
    pub fn bit_len(&self) -> usize {
        self.bits.len()
    }

    #[must_use]
    pub fn bits(&self) -> &[bool] {
        &self.bits
    }

    pub fn into_bits(self) -> Vec<bool> {
        self.bits
    }

    pub fn write_bool_slice(&mut self, bits: &[bool]) {
        self.bits.extend_from_slice(bits);
    }

    pub fn pad_to_byte(&mut self) {
        while self.bits.len() % 8 != 0 {
            self.bits.push(false);
        }
    }

    pub fn pad_to_len(&mut self, len: usize) {
        if self.bits.len() < len {
            self.bits.resize(len, false);
        }
    }

    /// Pack bits MSB-first into bytes. The final byte is zero padded.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.bits.len().div_ceil(8)];
        for (i, &bit) in self.bits.iter().enumerate() {
            if bit {
                out[i / 8] |= 1 << (7 - (i % 8));
            }
        }
        out
    }
}

/// MSB-first sink implemented by both the public bool-based writer and the
/// packed encoder scratch buffer.
pub(crate) trait BitSink {
    fn write_bit(&mut self, bit: bool);
    fn write_bits(&mut self, value: u32, count: u8);
}

impl BitSink for BitWriter {
    fn write_bit(&mut self, bit: bool) {
        BitWriter::write_bit(self, bit);
    }

    fn write_bits(&mut self, value: u32, count: u8) {
        BitWriter::write_bits(self, value, count);
    }
}

/// Packed MSB-first bit buffer used internally by the mp3PRO encoder so that
/// writing code words and extension payloads does not allocate or store one
/// byte per bit.
#[derive(Debug, Default, Clone)]
pub(crate) struct PackedBits {
    bytes: Vec<u8>,
    len_bits: usize,
}

impl PackedBits {
    pub(crate) fn with_capacity(bits: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(bits.div_ceil(8)),
            len_bits: 0,
        }
    }

    pub(crate) fn bit_len(&self) -> usize {
        self.len_bits
    }

    #[inline]
    pub(crate) fn write_bit(&mut self, bit: bool) {
        let offset = self.len_bits & 7;
        if offset == 0 {
            self.bytes.push(0);
        }
        if bit {
            let byte = self.bytes.len() - 1;
            self.bytes[byte] |= 0x80 >> offset;
        }
        self.len_bits += 1;
    }

    #[inline]
    pub(crate) fn write_bits(&mut self, value: u32, count: u8) {
        self.write_bits64(u64::from(value), count);
    }

    #[inline]
    pub(crate) fn write_bits64(&mut self, value: u64, count: u8) {
        debug_assert!(count <= 64);
        let mut remaining = usize::from(count);
        while remaining > 0 {
            let offset = self.len_bits & 7;
            if offset == 0 {
                self.bytes.push(0);
            }
            let byte_idx = self.bytes.len() - 1;
            let take = (8 - offset).min(remaining);
            let shift = remaining - take;
            let mask = (1u64 << take) - 1;
            let chunk = ((value >> shift) & mask) as u8;
            self.bytes[byte_idx] |= chunk << (8 - offset - take);
            self.len_bits += take;
            remaining -= take;
        }
    }

    #[inline]
    pub(crate) fn bit(&self, index: usize) -> bool {
        let byte = self.bytes.get(index >> 3).copied().unwrap_or(0);
        (byte & (0x80 >> (index & 7))) != 0
    }

    pub(crate) fn set_bit(&mut self, index: usize, bit: bool) {
        debug_assert!(index < self.len_bits);
        let mask = 0x80 >> (index & 7);
        if bit {
            self.bytes[index >> 3] |= mask;
        } else {
            self.bytes[index >> 3] &= !mask;
        }
    }

    fn read_u8_at(&self, pos: usize) -> u8 {
        let byte_idx = pos >> 3;
        let offset = pos & 7;
        let first = self.bytes.get(byte_idx).copied().unwrap_or(0);
        if offset == 0 {
            first
        } else {
            let second = self.bytes.get(byte_idx + 1).copied().unwrap_or(0);
            let combined = (u16::from(first) << 8) | u16::from(second);
            ((combined >> (8 - offset)) & 0xFF) as u8
        }
    }

    pub(crate) fn append_packed(&mut self, other: &PackedBits) {
        let mut pos = 0usize;
        let n = other.len_bits;
        while pos + 8 <= n {
            self.write_bits(u32::from(other.read_u8_at(pos)), 8);
            pos += 8;
        }
        while pos < n {
            self.write_bit(other.bit(pos));
            pos += 1;
        }
    }

    pub(crate) fn from_bools(bits: &[bool]) -> Self {
        let mut out = Self {
            bytes: Vec::with_capacity(bits.len().div_ceil(8)),
            len_bits: bits.len(),
        };
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &bit) in chunk.iter().enumerate() {
                if bit {
                    byte |= 0x80 >> i;
                }
            }
            out.bytes.push(byte);
        }
        out
    }

    pub(crate) fn to_bool_vec(&self) -> Vec<bool> {
        let mut out = Vec::with_capacity(self.len_bits);
        for i in 0..self.len_bits {
            out.push(self.bit(i));
        }
        out
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl BitSink for PackedBits {
    fn write_bit(&mut self, bit: bool) {
        PackedBits::write_bit(self, bit);
    }

    fn write_bits(&mut self, value: u32, count: u8) {
        PackedBits::write_bits(self, value, count);
    }
}

/// MSB-first bit reader over a byte slice.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    #[must_use]
    pub fn from_bits(bits: &'a [bool]) -> BitBoolReader<'a> {
        BitBoolReader { bits, pos: 0 }
    }

    #[must_use]
    pub fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    #[must_use]
    pub fn remaining_bits(&self) -> usize {
        self.data.len() * 8 - self.bit_pos.min(self.data.len() * 8)
    }

    pub fn read_bit(&mut self) -> Option<bool> {
        if self.bit_pos >= self.data.len() * 8 {
            return None;
        }
        let byte = self.data[self.bit_pos / 8];
        let bit = ((byte >> (7 - (self.bit_pos % 8))) & 1) != 0;
        self.bit_pos += 1;
        Some(bit)
    }

    pub fn read_bits(&mut self, count: u8) -> Option<u32> {
        if count > 32 || self.remaining_bits() < usize::from(count) {
            return None;
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.read_bit()?);
        }
        Some(value)
    }

    pub fn skip_bits(&mut self, count: usize) -> Option<()> {
        if self.remaining_bits() < count {
            return None;
        }
        self.bit_pos += count;
        Some(())
    }

    pub fn align_to_byte(&mut self) -> usize {
        let rem = self.bit_pos % 8;
        let skip = if rem == 0 { 0 } else { 8 - rem };
        let actual = skip.min(self.remaining_bits());
        self.bit_pos += actual;
        skip
    }
}

/// MSB-first reader over a boolean slice.
#[derive(Debug, Clone)]
pub struct BitBoolReader<'a> {
    bits: &'a [bool],
    pos: usize,
}

impl<'a> BitBoolReader<'a> {
    #[must_use]
    pub fn from_bits(bits: &'a [bool]) -> Self {
        Self { bits, pos: 0 }
    }

    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    #[must_use]
    pub fn remaining(&self) -> usize {
        self.bits.len().saturating_sub(self.pos)
    }

    pub fn read_bit(&mut self) -> Option<bool> {
        let bit = *self.bits.get(self.pos)?;
        self.pos += 1;
        Some(bit)
    }

    pub fn read_bits(&mut self, count: u8) -> Option<u32> {
        if self.remaining() < usize::from(count) {
            return None;
        }
        let mut v = 0u32;
        for _ in 0..count {
            v = (v << 1) | u32::from(self.read_bit()?);
        }
        Some(v)
    }

    pub fn skip_bits(&mut self, count: usize) -> Option<()> {
        if self.remaining() < count {
            return None;
        }
        self.pos += count;
        Some(())
    }

    pub fn remaining_bits(&self) -> &'a [bool] {
        &self.bits[self.pos.min(self.bits.len())..]
    }
}
