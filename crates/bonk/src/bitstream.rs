//! Least-significant-bit-first bit reader and writer, as used by Bonk.

use std::io::{Read, Write};

use crate::consts::bits_to_store;
use crate::{Error, Result};

/// Bit order used by the Bonk format: the first bit written/read is the
/// least significant bit of the current byte.
#[derive(Debug)]
pub struct BitWriter<W: Write> {
    inner: W,
    byte: u8,
    bit_no: u8,
    bytes_written: u64,
}

impl<W: Write> BitWriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            byte: 0,
            bit_no: 0,
            bytes_written: 0,
        }
    }

    /// Total number of complete bytes handed to the underlying writer.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Write a single bit.
    pub fn write_bit(&mut self, bit: bool) -> Result<()> {
        if bit {
            self.byte |= 1 << self.bit_no;
        }
        self.bit_no += 1;
        if self.bit_no == 8 {
            self.inner.write_all(&[self.byte])?;
            self.bytes_written += 1;
            self.byte = 0;
            self.bit_no = 0;
        }
        Ok(())
    }

    /// Write the low `bits` bits of `value`, least significant bit first.
    pub fn write_uint(&mut self, value: u32, bits: u32) -> Result<()> {
        for i in 0..bits {
            self.write_bit(value & (1u32 << i) != 0)?;
        }
        Ok(())
    }

    /// Write a value in `0..=max` using the truncated binary code used by Bonk.
    pub fn write_uint_max(&mut self, value: u32, max: u32) -> Result<()> {
        if max == 0 {
            return Ok(());
        }
        let bits = bits_to_store(max);
        for i in 0..bits - 1 {
            self.write_bit(value & (1u32 << i) != 0)?;
        }
        if (value | (1u32 << (bits - 1))) <= max {
            self.write_bit(value & (1u32 << (bits - 1)) != 0)?;
        }
        Ok(())
    }

    /// Write whole bytes. The writer must be byte-aligned.
    pub fn write_aligned(&mut self, bytes: &[u8]) -> Result<()> {
        if self.bit_no != 0 {
            return Err(Error::Corrupt("unaligned header write"));
        }
        self.inner.write_all(bytes)?;
        self.bytes_written += bytes.len() as u64;
        Ok(())
    }

    /// Pad the current byte with zero bits and flush it.
    pub fn flush(&mut self) -> Result<()> {
        while self.bit_no != 0 {
            self.write_bit(false)?;
        }
        Ok(())
    }

    /// Consume the writer.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

/// Least-significant-bit-first bit reader.
#[derive(Debug)]
pub struct BitReader<R: Read> {
    inner: R,
    byte: u8,
    bit_no: u8,
    bytes_read: u64,
}

impl<R: Read> BitReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            byte: 0,
            bit_no: 8,
            bytes_read: 0,
        }
    }

    /// Total number of bytes consumed from the underlying reader.
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    fn next_byte(&mut self) -> Result<u8> {
        let mut buf = [0u8; 1];
        self.inner.read_exact(&mut buf)?;
        self.bytes_read += 1;
        Ok(buf[0])
    }

    /// Read a byte from a byte-aligned position.
    pub fn read_aligned_byte(&mut self) -> Result<u8> {
        if self.bit_no != 8 {
            return Err(Error::Corrupt("unaligned header read"));
        }
        self.next_byte()
    }

    /// Read `len` bytes from a byte-aligned position.
    pub fn read_aligned_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        if self.bit_no != 8 {
            return Err(Error::Corrupt("unaligned header read"));
        }
        self.inner.read_exact(buf)?;
        self.bytes_read += buf.len() as u64;
        Ok(())
    }

    /// Read a single bit.
    pub fn read_bit(&mut self) -> Result<bool> {
        if self.bit_no == 8 {
            self.byte = self.next_byte()?;
            self.bit_no = 0;
        }
        let bit = self.byte & (1 << self.bit_no) != 0;
        self.bit_no += 1;
        Ok(bit)
    }

    /// Read `bits` bits, least significant bit first.
    pub fn read_uint(&mut self, bits: u32) -> Result<u32> {
        let mut value = 0u32;
        for i in 0..bits {
            if self.read_bit()? {
                value |= 1u32 << i;
            }
        }
        Ok(value)
    }

    /// Read a value in `0..=max` using Bonk's truncated binary code.
    pub fn read_uint_max(&mut self, max: u32) -> Result<u32> {
        if max == 0 {
            return Ok(0);
        }
        let bits = bits_to_store(max);
        let mut value = 0u32;
        for i in 0..bits - 1 {
            if self.read_bit()? {
                value |= 1u32 << i;
            }
        }
        if (value | (1u32 << (bits - 1))) <= max && self.read_bit()? {
            value |= 1u32 << (bits - 1);
        }
        Ok(value)
    }

    /// Consume the reader.
    pub fn into_inner(self) -> R {
        self.inner
    }
}
