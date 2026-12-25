// SPDX-License-Identifier: GPL-3.0-only

//! CRC-32C (Castagnoli), as used by the `.blr` archive checksum.
//!
//! This is a direct port of the portable implementation in
//! `src/sys/crc.c`. Like the C API, [`crc32c`] takes the previous result so
//! that a buffer can be checksummed incrementally:
//!
//! ```
//! use blr_core::crc32c::crc32c;
//! let a = crc32c(0, b"hello ");
//! assert_eq!(crc32c(a, b"world"), crc32c(0, b"hello world"));
//! ```

const POLY: u32 = 0x82F6_3B78;

const fn make_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ POLY } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut j = 1;
    while j < 8 {
        let mut i = 0;
        while i < 256 {
            t[j][i] = (t[j - 1][i] >> 8) ^ t[0][(t[j - 1][i] & 0xFF) as usize];
            i += 1;
        }
        j += 1;
    }
    t
}

static TABLE: [[u32; 256]; 8] = make_tables();

/// Update a CRC-32C with `data` and return the new checksum.
///
/// Pass `0` for a fresh checksum. The result is the conventional CRC-32C
/// value (initial and final inversion included), matching
/// `crc32c(crc, p, n)` from the C implementation.
pub fn crc32c(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;

    let mut chunks = data.chunks_exact(8);
    for ch in &mut chunks {
        let a = c ^ u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
        c = TABLE[7][(a & 0xFF) as usize]
            ^ TABLE[6][((a >> 8) & 0xFF) as usize]
            ^ TABLE[5][((a >> 16) & 0xFF) as usize]
            ^ TABLE[4][(a >> 24) as usize]
            ^ TABLE[3][ch[4] as usize]
            ^ TABLE[2][ch[5] as usize]
            ^ TABLE[1][ch[6] as usize]
            ^ TABLE[0][ch[7] as usize];
    }

    for &b in chunks.remainder() {
        c = (c >> 8) ^ TABLE[0][((c ^ b as u32) & 0xFF) as usize];
    }

    !c
}

#[cfg(test)]
mod tests {
    use super::crc32c;

    #[test]
    fn known_answers() {
        // Standard CRC-32C check value.
        assert_eq!(crc32c(0, b"123456789"), 0xE306_9283);
        assert_eq!(crc32c(0, b""), 0);
        assert_eq!(crc32c(0, b"a"), 0xC1D0_4330);
    }

    #[test]
    fn incremental_matches_one_shot() {
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let one = crc32c(0, &data);
        for split in [0, 1, 3, 7, 8, 9, 511, 999, 1000] {
            let a = crc32c(0, &data[..split]);
            let b = crc32c(a, &data[split..]);
            assert_eq!(b, one, "split at {split}");
        }
    }
}
