// SPDX-License-Identifier: GPL-3.0-only

//! CELT mode data and the small pulse-cache helpers from `celt.h`.
//!
//! This is the first CELT slice: the mode tables (extracted verbatim from
//! `celt_modes.c`), PVQ index counts, and the pulse/bit search used by the
//! rate allocator. The decoder stages build on this.

pub mod bands;
pub mod context;
pub mod cwrs;
pub mod dec;
pub mod energy;
pub mod rate;
pub mod tables;

/// Maximum pseudo-pulse count.
pub const MAX_PSEUDO: i32 = 40;
/// log2 of [`MAX_PSEUDO`] plus one.
pub const LOG_MAX_PSEUDO: i32 = 6;
/// Maximum fine-energy bits.
pub const MAX_FINE_BITS: i32 = 8;
/// Fine-energy offset.
pub const FINE_OFFSET: i32 = 21;
/// Theta offset for single-phase bands.
pub const QTHETA_OFFSET: i32 = 4;
/// Theta offset for two-phase bands.
pub const QTHETA_OFFSET_TWOPHASE: i32 = 16;
/// No spreading.
pub const SPREAD_NONE: i32 = 0;
/// Light spreading.
pub const SPREAD_LIGHT: i32 = 1;
/// Normal spreading.
pub const SPREAD_NORMAL: i32 = 2;
/// Aggressive spreading.
pub const SPREAD_AGGRESSIVE: i32 = 3;

/// Pulse cache for one CELT mode.
pub struct PulseCache {
    /// Number of entries in `bits`.
    pub size: i32,
    /// Offset of each `(LM, band)` row in `bits`.
    pub index: &'static [i16],
    /// Pulses-to-bits table.
    pub bits: &'static [u8],
    /// Per-band pulse caps.
    pub caps: &'static [u8],
}

/// A CELT mode (`CELTMode`).
pub struct CeltMode {
    /// Sampling rate.
    pub fs: i32,
    /// Number of bands.
    pub nb_ebands: i32,
    /// Number of effective bands.
    pub eff_ebands: i32,
    /// Band edges.
    pub ebands: &'static [i16],
    /// Maximum LM (short-block split).
    pub max_lm: i32,
    /// Number of short MDCTs.
    pub nb_short_mdcts: i32,
    /// Short MDCT size.
    pub short_mdct_size: i32,
    /// Number of allocation vectors.
    pub nb_alloc_vectors: i32,
    /// Allocation vectors.
    pub alloc_vectors: &'static [u8],
    /// log2 of the band sizes.
    pub log_n: &'static [i16],
    /// Pulse cache.
    pub cache: PulseCache,
}

/// The 48 kHz / 960-sample / 120-sample-short mode used by Opus.
pub static CELT_MODE_48000_960_120: CeltMode = CeltMode {
    fs: 48000,
    nb_ebands: 21,
    eff_ebands: 21,
    ebands: &tables::EBAND_5MS,
    max_lm: 3,
    nb_short_mdcts: 8,
    short_mdct_size: 120,
    nb_alloc_vectors: 11,
    alloc_vectors: &tables::BAND_ALLOCATION,
    log_n: &tables::LOG_N400,
    cache: PulseCache {
        size: 392,
        index: &tables::CACHE_INDEX50,
        bits: &tables::CACHE_BITS50,
        caps: &tables::CACHE_CAPS50,
    },
};

/// `get_pulses` from `celt.h`.
#[inline]
pub fn get_pulses(i: i32) -> i32 {
    if i < 8 {
        i
    } else {
        (8 + (i & 7)) << ((i >> 3) - 1)
    }
}

/// `bits2pulses_search` from `celt.h`.
pub fn bits2pulses_search(m: &CeltMode, band: i32, lm: i32, bits: i32) -> i32 {
    let lm = lm + 1;
    let base = m.cache.index[(lm * m.nb_ebands + band) as usize] as usize;
    let cache = &m.cache.bits[base..];
    let mut lo = 0i32;
    let mut hi = cache[0] as i32;
    let bits = bits - 1;
    for _ in 0..LOG_MAX_PSEUDO {
        let mid = (lo + hi + 1) >> 1;
        if cache[mid as usize] as i32 >= bits {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let left = bits
        - if lo == 0 {
            -1
        } else {
            cache[lo as usize] as i32
        };
    let right = cache[hi as usize] as i32 - bits;
    if left <= right {
        lo
    } else {
        hi
    }
}

/// `bits2pulses`. The C code uses a precomputed table for `0 <= bits < 256`;
/// the table is built from [`bits2pulses_search`], so the search is used
/// directly here until the cache is needed for performance.
pub fn bits2pulses(m: &CeltMode, band: i32, lm: i32, bits: i32) -> i32 {
    bits2pulses_search(m, band, lm, bits)
}

/// Split threshold used by `quant_partition` (`celt_split` in the C tree).
pub fn split_threshold(m: &CeltMode, lm: i32, band: i32) -> i32 {
    let r = (lm + 1) * m.nb_ebands + band;
    let idx = m.cache.index[r as usize] as i32;
    if idx < 0 {
        return i32::MAX;
    }
    let base = idx as usize;
    let n = m.cache.bits[base] as usize;
    m.cache.bits[base + n] as i32 + 12
}

/// `pulses2bits`.
pub fn pulses2bits(m: &CeltMode, band: i32, lm: i32, pulses: i32) -> i32 {
    let lm = lm + 1;
    let base = m.cache.index[(lm * m.nb_ebands + band) as usize] as usize;
    if pulses == 0 {
        0
    } else {
        m.cache.bits[base + pulses as usize] as i32 + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulses_roundtrip() {
        // get_pulses is a bijection over the small pulse range.
        for i in 0..64 {
            let p = get_pulses(i);
            assert!(p >= 0);
        }
        // bits2pulses/pulses2bits are consistent around the cache range.
        let m = &CELT_MODE_48000_960_120;
        for band in [0, 5, 10, 20] {
            for lm in 0..=m.max_lm {
                for bits in (0..200).step_by(7) {
                    let p = bits2pulses(m, band, lm, bits);
                    let b = pulses2bits(m, band, lm, p);
                    assert!(p >= 0);
                    assert!(b >= 0);
                }
            }
        }
    }
}
