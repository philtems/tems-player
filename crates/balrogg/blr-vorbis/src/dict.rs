// SPDX-License-Identifier: GPL-3.0-only

//! Setup-header dictionary (`src/vorbis/dict.c`).

use std::sync::OnceLock;

const RAW: &[u8] = include_bytes!("dict.bin");
const NBOOK: usize = 1097;
const NTAIL: usize = 436;
const NSETUP: usize = 659;

/// Parsed dictionary tables and offsets.
pub struct Dict {
    bookbits: Vec<u32>,
    tailbits: Vec<u32>,
    recipe: Vec<u16>,
    data: Vec<u8>,
    boff: Vec<u32>,
    toff: Vec<u32>,
    soff: Vec<u32>,
    slen: Vec<u32>,
    key: Vec<u64>,
}

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn rd64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        b[at],
        b[at + 1],
        b[at + 2],
        b[at + 3],
        b[at + 4],
        b[at + 5],
        b[at + 6],
        b[at + 7],
    ])
}

fn build() -> Dict {
    let mut at = 0usize;
    let nbook = rd32(RAW, at) as usize;
    at += 4;
    let ntail = rd32(RAW, at) as usize;
    at += 4;
    let nsetup = rd32(RAW, at) as usize;
    at += 4;
    let nrecipe = rd32(RAW, at) as usize;
    at += 4;
    let ndata = rd32(RAW, at) as usize;
    at += 4;
    assert_eq!((nbook, ntail, nsetup), (NBOOK, NTAIL, NSETUP));
    let mut bookbits = Vec::with_capacity(nbook);
    for i in 0..nbook {
        bookbits.push(rd32(RAW, at + 4 * i));
    }
    at += 4 * nbook;
    let mut tailbits = Vec::with_capacity(ntail);
    for i in 0..ntail {
        tailbits.push(rd32(RAW, at + 4 * i));
    }
    at += 4 * ntail;
    let mut recipe = Vec::with_capacity(nrecipe);
    for i in 0..nrecipe {
        recipe.push(u16::from_le_bytes([RAW[at + 2 * i], RAW[at + 2 * i + 1]]));
    }
    at += 2 * nrecipe;
    let data = RAW[at..at + ndata].to_vec();
    assert_eq!(at + ndata, RAW.len());

    let mut boff = vec![0u32; nbook];
    let mut key = vec![0u64; nbook];
    let mut cur = 0u32;
    for i in 0..nbook {
        boff[i] = cur;
        key[i] = rd64(&data, cur as usize);
        cur += (bookbits[i] + 7) >> 3;
    }
    let mut toff = vec![0u32; ntail];
    for i in 0..ntail {
        toff[i] = cur;
        cur += (tailbits[i] + 7) >> 3;
    }
    let mut soff = vec![0u32; nsetup];
    let mut slen = vec![0u32; nsetup];
    let mut r = 0usize;
    for i in 0..nsetup {
        let bits = 64
            + tailbits[recipe[r] as usize]
            + (0..recipe[r + 1] as usize)
                .map(|j| bookbits[recipe[r + 2 + j] as usize])
                .sum::<u32>();
        soff[i] = r as u32;
        slen[i] = (bits + 7) >> 3;
        r += 2 + recipe[r + 1] as usize;
    }
    Dict {
        bookbits,
        tailbits,
        recipe,
        data,
        boff,
        toff,
        soff,
        slen,
        key,
    }
}

/// Access the lazily prepared dictionary.
pub fn dict() -> &'static Dict {
    static D: OnceLock<Dict> = OnceLock::new();
    D.get_or_init(build)
}

impl Dict {
    /// Number of setup recipes.
    pub fn setups(&self) -> usize {
        NSETUP
    }

    /// Number of dictionary books.
    pub fn books(&self) -> usize {
        NBOOK
    }

    /// Number of dictionary tails.
    pub fn tails(&self) -> usize {
        NTAIL
    }

    /// Byte length of setup recipe `k`.
    pub fn setup_len(&self, k: usize) -> usize {
        self.slen[k] as usize
    }

    /// First eight bytes of book `id`, used for fast dictionary matching.
    pub fn book_key(&self, id: usize) -> u64 {
        self.key[id]
    }

    /// Bit length of book `id`.
    pub fn book_bits(&self, id: usize) -> u32 {
        self.bookbits[id]
    }

    /// Dictionary payload for book `id`.
    pub fn book_data(&self, id: usize) -> &[u8] {
        &self.data[self.boff[id] as usize..]
    }

    /// Bit length of tail `id`.
    pub fn tail_bits(&self, id: usize) -> u32 {
        self.tailbits[id]
    }

    /// Dictionary payload for tail `id`.
    pub fn tail_data(&self, id: usize) -> &[u8] {
        &self.data[self.toff[id] as usize..]
    }

    /// Build setup recipe `k` into a fresh packet buffer.
    pub fn build(&self, k: usize) -> Vec<u8> {
        let mut b = vec![0u8; self.slen[k] as usize];
        b[..7].copy_from_slice(b"\x05vorbis");
        let r = self.soff[k] as usize;
        b[7] = self.recipe[r + 1] as u8 - 1;
        let mut at = 64usize;
        for i in 0..self.recipe[r + 1] as usize {
            let id = self.recipe[r + 2 + i] as usize;
            self.put(&mut b, at, id);
            at += self.bookbits[id] as usize;
        }
        self.put_tail(&mut b, at, self.recipe[r] as usize);
        b
    }

    /// Check whether `b` is exactly setup recipe `k`.
    pub fn is(&self, k: usize, b: &[u8]) -> bool {
        let r = self.soff[k] as usize;
        if b.len() != self.slen[k] as usize
            || &b[..7] != b"\x05vorbis"
            || b[7] != self.recipe[r + 1] as u8 - 1
        {
            return false;
        }
        let mut at = 64usize;
        for i in 0..self.recipe[r + 1] as usize {
            let id = self.recipe[r + 2 + i] as usize;
            if !self.same(b, at, id) {
                return false;
            }
            at += self.bookbits[id] as usize;
        }
        if !self.same_tail(b, at, self.recipe[r] as usize) {
            return false;
        }
        at += self.tailbits[self.recipe[r] as usize] as usize;
        for bit in at..b.len() * 8 {
            if (b[bit >> 3] >> (bit & 7)) & 1 != 0 {
                return false;
            }
        }
        true
    }

    fn same(&self, b: &[u8], at: usize, id: usize) -> bool {
        let n = self.bookbits[id] as usize;
        let d = &self.data[self.boff[id] as usize..];
        same_bits(b, at, d, n)
    }

    fn same_tail(&self, b: &[u8], at: usize, id: usize) -> bool {
        let n = self.tailbits[id] as usize;
        let d = &self.data[self.toff[id] as usize..];
        same_bits(b, at, d, n)
    }

    fn put(&self, b: &mut [u8], at: usize, id: usize) {
        let n = self.bookbits[id] as usize;
        let d = &self.data[self.boff[id] as usize..];
        put_bits(b, at, d, n);
    }

    fn put_tail(&self, b: &mut [u8], at: usize, id: usize) {
        let n = self.tailbits[id] as usize;
        let d = &self.data[self.toff[id] as usize..];
        put_bits(b, at, d, n);
    }
}

fn same_bits(b: &[u8], at: usize, d: &[u8], n: usize) -> bool {
    if at + n > b.len() * 8 {
        return false;
    }
    for i in 0..n {
        let x = (b[(at + i) >> 3] >> ((at + i) & 7)) & 1;
        let y = (d[i >> 3] >> (i & 7)) & 1;
        if x != y {
            return false;
        }
    }
    true
}

fn put_bits(b: &mut [u8], at: usize, d: &[u8], n: usize) {
    assert!(at + n <= b.len() * 8);
    for i in 0..n {
        let v = (d[i >> 3] >> (i & 7)) & 1;
        b[(at + i) >> 3] |= v << ((at + i) & 7);
    }
}
