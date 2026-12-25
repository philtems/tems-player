// SPDX-License-Identifier: GPL-3.0-only

//! Bit buffer reader and writer used by the `z` engine (`zlayer.h`).

/// Bit buffer size.
pub const BITBUF_SIZE: usize = 0x8000;
/// Guard bytes around the bit buffer.
pub const BITBUF_GUARD: usize = 8;
/// Half of the bit buffer.
pub const BITBUF_HALF: usize = BITBUF_SIZE / 2;
/// Initial writer position in bits.
pub const OUT_START: i32 = 0x7c00;

/// Little-endian 32-bit read at `at`.
pub fn rd32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Little-endian 32-bit write at `at`.
pub fn wr32le(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Bit reader (`bitreader` in C).
pub struct BitReader {
    /// Buffered bytes.
    pub mem: Vec<u8>,
    /// Current top offset.
    pub top: usize,
    /// Bit position.
    pub bitpos: i32,
    /// Bits fetched for this frame.
    pub frame_bits: i32,
}

impl BitReader {
    /// Create a zeroed reader.
    pub fn new() -> Self {
        Self {
            mem: vec![0; BITBUF_GUARD + BITBUF_SIZE + BITBUF_GUARD],
            top: 0,
            bitpos: 0,
            frame_bits: 0,
        }
    }

    /// Start of the active window.
    pub fn base(&self) -> usize {
        BITBUF_GUARD + self.top
    }

    /// Read the 16/32-bit window starting at `pos` (`br_peek`).
    pub fn peek(&self, pos: i32) -> u32 {
        let at = (self.base() as i32 + (pos >> 3)) as usize;
        rd32le(&self.mem, at) >> (pos & 7)
    }

    /// Read `n` bits (`br_read`).
    pub fn read(&mut self, n: i32) -> u32 {
        self.bitpos -= n;
        self.peek(self.bitpos) & ((1u32 << n) - 1)
    }
}

impl Default for BitReader {
    fn default() -> Self {
        Self::new()
    }
}

/// Bit writer (`bitwriter` in C).
pub struct BitWriter {
    /// Output buffer.
    pub buf: Vec<u8>,
    /// Bit position.
    pub bitpos: i32,
    /// Read position.
    pub readpos: i32,
}

impl BitWriter {
    /// Create a zeroed writer positioned at `OUT_START`.
    pub fn new() -> Self {
        Self {
            buf: vec![0; BITBUF_SIZE + BITBUF_GUARD],
            bitpos: OUT_START * 8,
            readpos: OUT_START - 1,
        }
    }

    /// Write `n` bits (`bw_put`).
    pub fn put(&mut self, n: i32, v: u32) {
        self.bitpos -= n;
        let at = (self.bitpos >> 3) as usize;
        let cur = rd32le(&self.buf, at);
        wr32le(
            &mut self.buf,
            at,
            cur | v.wrapping_shl((self.bitpos & 7) as u32),
        );
    }
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}
