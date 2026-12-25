//! SBR Huffman decoding for envelope and noise-floor band values, and
//! table-driven encoding with precomputed nearest-symbol lookups.

use std::sync::OnceLock;

use crate::bitstream::{BitBoolReader, PackedBits};
use crate::sbr::tables::{
    HUFF_46CC7C, HUFF_46CCDC, HUFF_46CE34, HUFF_46CE64, HUFF_46CF10,
};

/// Decode one SBR Huffman symbol; returns the signed delta value (`leaf + 64`).
pub fn decode_symbol(reader: &mut BitBoolReader<'_>, table: &[i16]) -> Option<i32> {
    let mut state: usize = 0;
    for _ in 0..64 {
        let bit = usize::from(reader.read_bit()?);
        let idx = state.checked_mul(2)?.checked_add(bit)?;
        let entry = i32::from(*table.get(idx)?);
        if entry < 0 {
            return Some(entry + 64);
        }
        state = entry as usize;
    }
    None
}

/// Envelope Huffman table for non-delta (absolute first, then frequency deltas)
/// bands in mp3PRO mode 2.
pub fn env_non_delta_table(amp_res: u8) -> &'static [i16] {
    if amp_res != 0 {
        &HUFF_46CE64
    } else {
        &HUFF_46CCDC
    }
}

/// Envelope Huffman table for temporal-delta envelopes in mp3PRO mode 2.
pub fn env_delta_table(amp_res: u8) -> &'static [i16] {
    if amp_res != 0 {
        &HUFF_46CE34
    } else {
        &HUFF_46CC7C
    }
}

/// Noise-floor Huffman table for non-delta noise envelopes in mp3PRO mode 2.
pub fn noise_non_delta_table() -> &'static [i16] {
    &HUFF_46CE64
}

/// Noise-floor Huffman table for temporal-delta noise envelopes in mp3PRO mode 2.
pub fn noise_delta_table() -> &'static [i16] {
    &HUFF_46CF10
}

/// Compact Huffman code word: the low `len` bits of `bits`, MSB-first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HuffCode {
    pub(crate) bits: u64,
    pub(crate) len: u8,
}

impl HuffCode {
    #[inline]
    pub(crate) fn write(self, writer: &mut PackedBits) {
        if self.len > 0 {
            writer.write_bits64(self.bits, self.len);
        }
    }

    fn to_bool_vec(self) -> Vec<bool> {
        let mut out = Vec::with_capacity(usize::from(self.len));
        for shift in (0..self.len).rev() {
            out.push(((self.bits >> shift) & 1) != 0);
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
struct HuffEntry {
    symbol: i32,
    code: HuffCode,
}

/// Precomputed code words and nearest-symbol lookup for one Huffman table.
#[derive(Debug)]
pub(crate) struct HuffEncoder {
    entries: Vec<HuffEntry>,
    nearest: Vec<(i32, HuffCode)>,
    min_symbol: i32,
    max_symbol: i32,
}

fn collect_entries(
    table: &[i16],
    state: usize,
    depth: usize,
    code: u64,
    entries: &mut Vec<HuffEntry>,
) {
    if depth > 32 {
        return;
    }
    for bit in 0..=1u64 {
        let Some(idx) = state.checked_mul(2).and_then(|v| v.checked_add(bit as usize)) else {
            continue;
        };
        let Some(&raw) = table.get(idx) else {
            continue;
        };
        let entry = i32::from(raw);
        let next_code = (code << 1) | bit;
        let next_len = depth as u8 + 1;
        if entry < 0 {
            entries.push(HuffEntry {
                symbol: entry + 64,
                code: HuffCode {
                    bits: next_code,
                    len: next_len,
                },
            });
        } else {
            collect_entries(table, entry as usize, depth + 1, next_code, entries);
        }
    }
}

impl HuffEncoder {
    fn from_table(table: &[i16]) -> Self {
        let mut entries = Vec::new();
        collect_entries(table, 0, 0, 0, &mut entries);
        if entries.is_empty() {
            return Self {
                entries,
                nearest: Vec::new(),
                min_symbol: 0,
                max_symbol: 0,
            };
        }
        let min_symbol = entries.iter().map(|e| e.symbol).min().unwrap();
        let max_symbol = entries.iter().map(|e| e.symbol).max().unwrap();
        let range = (i64::from(max_symbol) - i64::from(min_symbol) + 1) as usize;
        let mut nearest = Vec::new();
        if range <= 4096 {
            nearest.reserve(range);
            for target in min_symbol..=max_symbol {
                let mut best: Option<(i32, HuffCode)> = None;
                let mut best_dist = 0i64;
                for entry in &entries {
                    let dist = (i64::from(entry.symbol) - i64::from(target)).abs();
                    let replace = match best {
                        None => true,
                        Some((_, best_code)) => {
                            dist < best_dist
                                || (dist == best_dist && entry.code.len < best_code.len)
                        }
                    };
                    if replace {
                        best = Some((entry.symbol, entry.code));
                        best_dist = dist;
                    }
                }
                nearest.push(best.unwrap());
            }
        }
        Self {
            entries,
            nearest,
            min_symbol,
            max_symbol,
        }
    }

    pub(crate) fn symbol_code(&self, value: i32) -> Option<HuffCode> {
        self.entries
            .iter()
            .find(|entry| entry.symbol == value)
            .map(|entry| entry.code)
    }

    pub(crate) fn nearest_code(&self, target: i32) -> Option<(i32, HuffCode)> {
        if self.entries.is_empty() {
            return None;
        }
        if !self.nearest.is_empty() {
            let clamped = target.clamp(self.min_symbol, self.max_symbol);
            let idx = (clamped - self.min_symbol) as usize;
            let (symbol, code) = self.nearest[idx];
            return Some((symbol, code));
        }
        let mut best: Option<(i32, HuffCode)> = None;
        let mut best_dist = 0i64;
        for entry in &self.entries {
            let dist = (i64::from(entry.symbol) - i64::from(target)).abs();
            let replace = match best {
                None => true,
                Some((_, best_code)) => {
                    dist < best_dist || (dist == best_dist && entry.code.len < best_code.len)
                }
            };
            if replace {
                best = Some((entry.symbol, entry.code));
                best_dist = dist;
            }
        }
        best
    }
}

fn env_non_delta_amp1() -> &'static HuffEncoder {
    static CELL: OnceLock<HuffEncoder> = OnceLock::new();
    CELL.get_or_init(|| HuffEncoder::from_table(&HUFF_46CE64))
}

fn env_non_delta_amp0() -> &'static HuffEncoder {
    static CELL: OnceLock<HuffEncoder> = OnceLock::new();
    CELL.get_or_init(|| HuffEncoder::from_table(&HUFF_46CCDC))
}

fn env_delta_amp1() -> &'static HuffEncoder {
    static CELL: OnceLock<HuffEncoder> = OnceLock::new();
    CELL.get_or_init(|| HuffEncoder::from_table(&HUFF_46CE34))
}

fn env_delta_amp0() -> &'static HuffEncoder {
    static CELL: OnceLock<HuffEncoder> = OnceLock::new();
    CELL.get_or_init(|| HuffEncoder::from_table(&HUFF_46CC7C))
}

fn noise_delta_only() -> &'static HuffEncoder {
    static CELL: OnceLock<HuffEncoder> = OnceLock::new();
    CELL.get_or_init(|| HuffEncoder::from_table(&HUFF_46CF10))
}

pub(crate) fn env_non_delta_encoder(amp_res: u8) -> &'static HuffEncoder {
    if amp_res != 0 {
        env_non_delta_amp1()
    } else {
        env_non_delta_amp0()
    }
}

pub(crate) fn env_delta_encoder(amp_res: u8) -> &'static HuffEncoder {
    if amp_res != 0 {
        env_delta_amp1()
    } else {
        env_delta_amp0()
    }
}

pub(crate) fn noise_non_delta_encoder() -> &'static HuffEncoder {
    env_non_delta_amp1()
}

fn known_encoder(table: &[i16]) -> Option<&'static HuffEncoder> {
    let ptr = table.as_ptr();
    let len = table.len();
    if ptr == HUFF_46CE64.as_ptr() && len == HUFF_46CE64.len() {
        Some(env_non_delta_amp1())
    } else if ptr == HUFF_46CCDC.as_ptr() && len == HUFF_46CCDC.len() {
        Some(env_non_delta_amp0())
    } else if ptr == HUFF_46CE34.as_ptr() && len == HUFF_46CE34.len() {
        Some(env_delta_amp1())
    } else if ptr == HUFF_46CC7C.as_ptr() && len == HUFF_46CC7C.len() {
        Some(env_delta_amp0())
    } else if ptr == HUFF_46CF10.as_ptr() && len == HUFF_46CF10.len() {
        Some(noise_delta_only())
    } else {
        None
    }
}

/// Find the bit path encoding `value` in an SBR Huffman table.
pub fn encode_symbol_bits(table: &[i16], value: i32) -> Option<Vec<bool>> {
    if let Some(enc) = known_encoder(table) {
        return enc.symbol_code(value).map(HuffCode::to_bool_vec);
    }
    let enc = HuffEncoder::from_table(table);
    enc.symbol_code(value).map(HuffCode::to_bool_vec)
}

/// Encode the representable symbol closest to `target`, returning the chosen
/// symbol value and its codeword bits.
pub fn encode_nearest_symbol(table: &[i16], target: i32) -> Option<(i32, Vec<bool>)> {
    let nearest = if let Some(enc) = known_encoder(table) {
        enc.nearest_code(target)
    } else {
        HuffEncoder::from_table(table).nearest_code(target)
    };
    nearest.map(|(symbol, code)| (symbol, code.to_bool_vec()))
}
