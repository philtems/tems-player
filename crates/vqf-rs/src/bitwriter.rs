/// MSB-first bit writer matching [`crate::bitreader::BitReader`].
///
/// VQF frames are not byte-aligned, so the encoder appends every frame to one
/// continuous bitstream and only pads the very last byte.
pub(crate) struct BitWriter {
    data: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    pub(crate) fn new() -> Self {
        Self {
            data: Vec::new(),
            bit_len: 0,
        }
    }

    pub(crate) fn write(&mut self, value: u32, n: u32) {
        debug_assert!(n <= 32);
        for shift in (0..n).rev() {
            let bit = ((value >> shift) & 1) as u8;
            let byte = self.bit_len >> 3;
            if byte == self.data.len() {
                self.data.push(0);
            }
            self.data[byte] |= bit << (7 - (self.bit_len & 7));
            self.bit_len += 1;
        }
    }

    pub(crate) fn write_bit(&mut self, value: bool) {
        self.write(value as u32, 1);
    }

    pub(crate) fn bit_len(&self) -> usize {
        self.bit_len
    }

    /// Returns the written bytes, padding the final byte with zero bits.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitreader::BitReader;

    #[test]
    fn round_trips_unaligned_values() {
        let mut writer = BitWriter::new();
        writer.write(0b101, 3);
        writer.write(0xdead_beef, 32);
        writer.write(0, 5);
        writer.write(0b11, 2);
        let bytes = writer.into_bytes();
        assert_eq!(bytes.len(), 6);

        let mut reader = BitReader::new(&bytes);
        assert_eq!(reader.read(3), 0b101);
        assert_eq!(reader.read(32), 0xdead_beef);
        assert_eq!(reader.read(5), 0);
        assert_eq!(reader.read(2), 0b11);
    }
}
