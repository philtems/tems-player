// SPDX-License-Identifier: GPL-3.0-only

//! Little-endian packet bit I/O (`io` in `src/vorbis/vb.c`).

/// Bit reader/writer over one Vorbis packet.
#[derive(Debug, Clone)]
pub struct BitIo<'a> {
    data: &'a [u8],
    pos: usize,
    len: usize,
}

impl<'a> BitIo<'a> {
    /// Wrap a packet. Bits are read least-significant first.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            len: data.len() * 8,
        }
    }

    /// Current bit position.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Total packet length in bits.
    pub fn bits(&self) -> usize {
        self.len
    }

    /// Move to an absolute bit position.
    pub fn seek(&mut self, pos: usize) -> bool {
        if pos > self.len {
            return false;
        }
        self.pos = pos;
        true
    }

    /// Read `n` bits (`bget`).
    pub fn get(&mut self, n: u32) -> Option<u32> {
        if n > 32 || self.pos.checked_add(n as usize)? > self.len {
            return None;
        }
        let mut v = 0u32;
        for i in 0..n as usize {
            let bit = (self.data[(self.pos + i) >> 3] >> ((self.pos + i) & 7)) & 1;
            v |= u32::from(bit) << i;
        }
        self.pos += n as usize;
        Some(v)
    }

    /// Read one bit (`bget1`).
    pub fn get1(&mut self) -> Option<u32> {
        self.get(1)
    }
}

/// Little-endian packet bit writer.
pub struct BitOut {
    data: Vec<u8>,
    pos: usize,
}

impl BitOut {
    /// Create an empty writer.
    pub fn new() -> Self {
        Self {
            data: Vec::new(),
            pos: 0,
        }
    }

    /// Write `n` bits (`bput`).
    pub fn put(&mut self, n: u32, v: u32) {
        for i in 0..n {
            let bit = (v >> i) & 1;
            if self.pos >> 3 >= self.data.len() {
                self.data.push(0);
            }
            self.data[self.pos >> 3] |= (bit as u8) << (self.pos & 7);
            self.pos += 1;
        }
    }

    /// Finish and return the packet bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

impl Default for BitOut {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut w = BitOut::new();
        w.put(3, 5);
        w.put(13, 0x1234);
        w.put(8, 0xa5);
        let b = w.into_bytes();
        let mut r = BitIo::new(&b);
        assert_eq!(r.get(3), Some(5));
        assert_eq!(r.get(13), Some(0x1234));
        assert_eq!(r.get(8), Some(0xa5));
    }
}
