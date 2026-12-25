/// MSB-first bit reader matching FFmpeg's `get_bits()` behaviour for the
/// small bit widths used by TwinVQ.
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    /// Reads `n` bits (0..=32), MSB first.  Reading past the end behaves as if
    /// the buffer were zero-padded; callers can inspect [`BitReader::overrun`].
    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> u32 {
        debug_assert!(n <= 32);
        let mut value = 0u32;
        for _ in 0..n {
            let byte = self.data.get(self.bit_pos >> 3).copied().unwrap_or(0);
            let bit = (byte >> (7 - (self.bit_pos & 7))) & 1;
            value = (value << 1) | bit as u32;
            self.bit_pos += 1;
        }
        value
    }

    #[inline]
    pub(crate) fn read_bool(&mut self) -> bool {
        self.read(1) != 0
    }

    pub(crate) fn skip(&mut self, n: usize) {
        self.bit_pos = self.bit_pos.saturating_add(n);
    }

    pub(crate) fn bits_read(&self) -> usize {
        self.bit_pos
    }

    pub(crate) fn overrun(&self) -> bool {
        self.bit_pos > self.data.len() * 8
    }
}
