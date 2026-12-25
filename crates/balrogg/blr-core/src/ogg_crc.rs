// SPDX-License-Identifier: GPL-3.0-only

//! Ogg page CRC.
//!
//! Ogg uses a *different* CRC from CRC-32C: polynomial `0x04C11DB7`,
//! MSB-first, initial value zero and no final inversion. The checksum covers
//! the whole page with the four checksum bytes treated as zero.
//!
//! Ported from `src/fmt/ogg.c` (`crcrun`, `ogg_crc_page`).

const POLY: u32 = 0x04C1_1DB7;

const fn make_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ POLY
            } else {
                c << 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static TABLE: [u32; 256] = make_table();

/// Feed `data` into an Ogg CRC and return the updated value.
pub fn update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc = (crc << 8) ^ TABLE[(((crc >> 24) as u8) ^ b) as usize];
    }
    crc
}

/// Compute the Ogg CRC of `data` with a zero initial value.
pub fn crc(data: &[u8]) -> u32 {
    update(0, data)
}

/// Compute the checksum stored in an Ogg page.
///
/// Returns `0` for pages shorter than the fixed Ogg header, mirroring
/// `ogg_crc_page`. The four bytes at offset 22 (the stored checksum) are
/// zeroed while hashing.
pub fn page_crc(page: &[u8]) -> u32 {
    if page.len() < 26 {
        return 0;
    }
    let mut c = update(0, &page[..22]);
    c = update(c, &[0, 0, 0, 0]);
    update(c, &page[26..])
}

/// Check the checksum embedded in an Ogg page.
pub fn page_crc_ok(page: &[u8]) -> bool {
    page.len() >= 26
        && u32::from_le_bytes([page[22], page[23], page[24], page[25]]) == page_crc(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogg_crc_of_known_page() {
        // First page of tests/data/tiny.ogg (a valid Ogg Vorbis file).
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/data/tiny.ogg"
        ))
        .unwrap();
        let nseg = data[26] as usize;
        let hlen = 27 + nseg;
        let body: usize = data[27..hlen].iter().map(|&b| b as usize).sum();
        let page = &data[..hlen + body];
        assert!(page_crc_ok(page));
        assert!(!page_crc_ok(&page[..page.len() - 1]));
    }

    #[test]
    fn incremental_matches_one_shot() {
        let data: Vec<u8> = (0..=255u8).cycle().take(777).collect();
        let one = crc(&data);
        for split in [0, 1, 7, 22, 26, 300, 776, 777] {
            let a = update(0, &data[..split]);
            assert_eq!(update(a, &data[split..]), one, "split at {split}");
        }
    }
}
