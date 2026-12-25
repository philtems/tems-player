//! The adaptive run-length coder used for sample lists and predictor taps.
//!
//! This is a direct port of `write_list` / `read_list` from Bonk 0.6.

use std::io::{Read, Write};

use crate::bitstream::{BitReader, BitWriter};
use crate::consts::bits_to_store;
use crate::{Error, Result};

const ADAPT_LEVEL: u32 = 8;

/// Encode a list of signed integers.
///
/// When `base_2_part` is true, a low-order binary part is stored first, which
/// is what makes large residuals cheap to encode.
pub fn write_list<W: Write>(list: &[i32], base_2_part: bool, out: &mut BitWriter<W>) -> Result<()> {
    let mut low_bits = 0u32;

    if base_2_part {
        let energy: u64 = list.iter().map(|v| u64::from(v.unsigned_abs())).sum();
        let divisor = (list.len() as u64) * 2;
        if let Some(mean) = energy.checked_div(divisor) {
            low_bits = if mean > u64::from(u32::MAX) {
                32
            } else {
                bits_to_store(mean as u32)
            };
            if low_bits > 15 {
                low_bits = 15;
            }
        }
        out.write_uint(low_bits, 4)?;
    }

    let mut copy = Vec::with_capacity(list.len());
    for &value in list {
        let magnitude = value.unsigned_abs();
        out.write_uint(magnitude, low_bits)?;
        copy.push(magnitude >> low_bits);
    }

    // Convert the high-order parts into a level-major unary bitstream.
    let mut max = 0u32;
    for &value in &copy {
        if value > max {
            max = value;
        }
    }

    let mut bits = Vec::new();
    for level in 0..=max {
        for &value in &copy {
            if value >= level {
                bits.push(value > level);
            }
        }
    }

    // Store the bitstream with an adaptive run-length code.
    let mut step = 256u32;
    let mut pos = 0usize;
    let mut dominant = false;
    while pos < bits.len() {
        let mut steplet = step >> 8;
        if pos + steplet as usize > bits.len() {
            steplet = (bits.len() - pos) as u32;
        }

        let mut any = false;
        for &bit in &bits[pos..pos + steplet as usize] {
            if bit != dominant {
                any = true;
            }
        }

        out.write_bit(any)?;

        if !any {
            pos += steplet as usize;
            step = step.saturating_add(step / ADAPT_LEVEL);
        } else {
            let mut interloper = 0usize;
            while pos + interloper < bits.len() && bits[pos + interloper] == dominant {
                interloper += 1;
            }
            if pos + interloper >= bits.len() {
                return Err(Error::Corrupt("invalid run-length encoding"));
            }
            // `steplet >= 1` here, and `any` guarantees `interloper < steplet`.
            debug_assert!(interloper < steplet as usize);
            out.write_uint_max(interloper as u32, (step >> 8).saturating_sub(1))?;
            pos += interloper + 1;
            step = step.saturating_sub(step / ADAPT_LEVEL);
        }

        if step < 256 {
            step = 65536 / step;
            dominant = !dominant;
        }
    }

    // Store the signs.
    for &value in list {
        if value != 0 {
            out.write_bit(value < 0)?;
        }
    }

    Ok(())
}

/// Decode a list of signed integers written by [`write_list`].
pub fn read_list<R: Read>(
    list: &mut [i32],
    base_2_part: bool,
    input: &mut BitReader<R>,
) -> Result<()> {
    let low_bits = if base_2_part { input.read_uint(4)? } else { 0 };
    let low_unit = 1i32 << low_bits;

    for value in list.iter_mut() {
        *value = input.read_uint(low_bits)? as i32;
    }

    // Decode the adaptive run-length coded bitstream.
    let mut n_zeros = 0usize;
    let mut step = 256u32;
    let mut dominant = false;
    let mut bits: Vec<bool> = Vec::new();
    // A generous safety bound against malformed streams producing an unbounded
    // run of dominant bits.
    const MAX_BITS: usize = 1 << 29;

    while n_zeros < list.len() {
        let steplet = (step >> 8) as usize;

        if !input.read_bit()? {
            if bits.len().saturating_add(steplet) > MAX_BITS {
                return Err(Error::Corrupt("run-length data is too large"));
            }
            for _ in 0..steplet {
                bits.push(dominant);
            }
            if !dominant {
                n_zeros += steplet;
            }
            step = step.saturating_add(step / ADAPT_LEVEL);
        } else {
            // `read_uint_max` with a zero maximum reads zero bits.
            let actual_run = input.read_uint_max((steplet as u32).saturating_sub(1))? as usize;
            if actual_run >= steplet {
                return Err(Error::Corrupt("invalid run length"));
            }
            if bits.len().saturating_add(actual_run + 1) > MAX_BITS {
                return Err(Error::Corrupt("run-length data is too large"));
            }
            for _ in 0..actual_run {
                bits.push(dominant);
            }
            bits.push(!dominant);

            if !dominant {
                n_zeros += actual_run;
            } else {
                n_zeros += 1;
            }
            step = step.saturating_sub(step / ADAPT_LEVEL);
        }

        if step < 256 {
            step = 65536 / step;
            dominant = !dominant;
        }
    }

    // Reconstruct the unsigned values.
    n_zeros = 0;
    let mut pos = 0usize;
    let mut level = 0i32;
    let mut bit_index = 0usize;

    while n_zeros < list.len() {
        loop {
            if pos >= list.len() {
                pos = 0;
                level = level.wrapping_add(low_unit);
            }
            if list[pos] >= level {
                break;
            }
            pos += 1;
        }

        let bit = *bits
            .get(bit_index)
            .ok_or(Error::Corrupt("truncated run-length data"))?;
        bit_index += 1;

        if bit {
            list[pos] = list[pos].wrapping_add(low_unit);
        } else {
            n_zeros += 1;
        }

        pos += 1;
    }

    // Read the signs.
    for value in list.iter_mut() {
        if *value != 0 && input.read_bit()? {
            *value = -*value;
        }
    }

    Ok(())
}
