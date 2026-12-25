// SPDX-License-Identifier: GPL-3.0-only

//! Huffman and scalefactor coding for the `z` engine (`zhuff.c`).

use std::sync::OnceLock;

use crate::z::bits::{rd32le, wr32le, BitReader, BitWriter};
use crate::z::frame::{granule_regions, Granule, MP3_LINES, MP3_SCF_COUNT, SCF_SHORT};
use crate::z::hufftab::{HUFF_CODE, HUFF_LEN, HUFF_LIST};
use crate::z::tables::{
    COUNT1A_TREES, MP3_HUFF_DIMS, MP3_LSF_NR, MP3_SCFSI_BAND, MP3_SLEN1, MP3_SLEN2,
};

const OVERRUN_BITS: i32 = 24;
const OVERRUN_MASK: u32 = (1 << OVERRUN_BITS) - 1;
const HUFF_ESCAPE: i32 = 15;
const HUFF_PEEK: usize = 10;

struct HuffTables {
    huff_fast: [[u16; 1 << HUFF_PEEK]; 34],
    huff_long: [u16; 34],
    huff_pair_bits: [[u8; 256]; 34],
    quad_fast: [[u16; 1 << HUFF_PEEK]; 2],
    count1_codes: [[u16; 256]; 2],
}

fn tables() -> &'static HuffTables {
    static T: OnceLock<HuffTables> = OnceLock::new();
    T.get_or_init(build_tables)
}

fn build_tables() -> HuffTables {
    let mut t = HuffTables {
        huff_fast: [[0; 1 << HUFF_PEEK]; 34],
        huff_long: [0; 34],
        huff_pair_bits: [[0; 256]; 34],
        quad_fast: [[0; 1 << HUFF_PEEK]; 2],
        count1_codes: [[0; 256]; 2],
    };
    for i in 0..34 {
        let Some(list) = HUFF_LIST[i] else { continue };
        let dims = MP3_HUFF_DIMS[i];
        if i < 32 {
            for x in 0..dims[0] as usize {
                for y in 0..dims[1] as usize {
                    let idx = x * dims[1] as usize + y;
                    let len = HUFF_LEN[i].unwrap()[idx] as usize;
                    let esc = ((x == HUFF_ESCAPE as usize) as usize
                        + (y == HUFF_ESCAPE as usize) as usize)
                        * dims[2] as usize;
                    t.huff_pair_bits[i][x * 16 + y] =
                        (len + (x > 0) as usize + (y > 0) as usize + esc) as u8;
                }
            }
        }
        for (k, &entry) in list.iter().enumerate() {
            let code = entry >> 8;
            if code == 0 {
                break;
            }
            let mut len = 0u32;
            while (code >> (len + 1)) != 0 {
                len += 1;
            }
            if len > HUFF_PEEK as u32 {
                if t.huff_long[i] == 0 {
                    t.huff_long[i] = k as u16;
                }
                continue;
            }
            let lo = (code - (1u32 << len)) << (HUFF_PEEK as u32 - len);
            for j in 0..(1usize << (HUFF_PEEK as u32 - len)) {
                t.huff_fast[i][lo as usize + j] = ((len as u16) << 8) | (entry & 0xff) as u16;
            }
        }
    }
    build_quad_fast(&mut t);
    build_quad_table(&mut t);
    t
}

fn build_quad_fast(t: &mut HuffTables) {
    for tb in 0..2u32 {
        for w in 0..1024u32 {
            let mut p = 10i32;
            let mut rd = |n: i32| -> u32 {
                p -= n;
                (w >> p) & ((1u32 << n) - 1)
            };
            let v = if tb != 0 {
                15 - rd(4)
            } else if rd(1) != 0 {
                0
            } else {
                let u = rd(3);
                if u >= 4 {
                    u32::from(COUNT1A_TREES[u as usize])
                } else {
                    let x = u * 2 + rd(1);
                    if x >= 3 {
                        u32::from(COUNT1A_TREES[5 + x as usize])
                    } else {
                        u32::from(COUNT1A_TREES[13 + (x * 2 + rd(1)) as usize])
                    }
                }
            };
            let mut q = 0u32;
            for j in 0..4 {
                if v & (8 >> j) != 0 {
                    q |= (if rd(1) != 0 { 3 } else { 1 }) << (6 - 2 * j);
                }
            }
            t.quad_fast[tb as usize][w as usize] = (((10 - p) as u32) << 8 | q) as u16;
        }
    }
}

fn build_quad_table(t: &mut HuffTables) {
    for k in 0..2usize {
        let code = HUFF_CODE[32 + k].unwrap();
        let len = HUFF_LEN[32 + k].unwrap();
        for v in -1i32..=1 {
            for w in -1i32..=1 {
                for x in -1i32..=1 {
                    for y in -1i32..=1 {
                        let idx = ((v != 0) as usize) << 3
                            | ((w != 0) as usize) << 2
                            | ((x != 0) as usize) << 1
                            | (y != 0) as usize;
                        let mut c = code[idx];
                        let mut l = u32::from(len[idx]);
                        for q in [v, w, x, y] {
                            if q != 0 {
                                c = c << 1 | u32::from(q < 0);
                                l += 1;
                            }
                        }
                        let at = (((v & 3) as usize) << 6)
                            | (((w & 3) as usize) << 4)
                            | (((x & 3) as usize) << 2)
                            | ((y & 3) as usize);
                        t.count1_codes[k][at] = (c + (l << 10)) as u16;
                    }
                }
            }
        }
    }
}

fn huff_pair_index(x: i16, y: i16) -> usize {
    let x = x.unsigned_abs().min(HUFF_ESCAPE as u16) as usize;
    let y = y.unsigned_abs().min(HUFF_ESCAPE as u16) as usize;
    x * 16 + y
}

/// Count1 quad code for one table (`count1_codes` in C).
pub(crate) fn count1_code(table_b: usize, idx: usize) -> u16 {
    tables().count1_codes[table_b][idx]
}

/// Huffman bit counts for one table (`huff_pair_bits` in C).
pub(crate) fn pair_bits_table(t: usize) -> &'static [u8; 256] {
    &tables().huff_pair_bits[t]
}

/// Index into a Huffman bit-count table.
pub(crate) fn pair_index(x: i16, y: i16) -> usize {
    huff_pair_index(x, y)
}

/// Number of Huffman bits for a run of coefficients (`huff_bits`).
pub fn huff_bits(coef: &[i16], lo: i32, hi: i32, t: usize) -> i32 {
    if t == 0 || t == 4 || t == 14 {
        return 0;
    }
    let mut sum = 0i32;
    for k in (lo..hi).step_by(2) {
        sum += i32::from(
            tables().huff_pair_bits[t][huff_pair_index(coef[k as usize], coef[k as usize + 1])],
        );
    }
    sum
}

struct Bacc<'a> {
    out: &'a mut BitWriter,
    pos: i32,
    n: i32,
    acc: u64,
}

impl Bacc<'_> {
    fn put(&mut self, n: i32, v: u32) {
        self.acc = self.acc << n | u64::from(v);
        self.n += n;
        if self.n >= 32 {
            let k = 24 + if (self.pos & 7) != 0 { self.pos & 7 } else { 8 };
            self.n -= k;
            self.pos -= k;
            let at = (self.pos >> 3) as usize;
            let cur = rd32le(&self.out.buf, at);
            wr32le(
                &mut self.out.buf,
                at,
                cur | (((self.acc >> self.n) as u32) & (((1u64 << k) - 1) as u32)),
            );
        }
    }
}

fn ba_end(w: &mut Bacc<'_>) {
    w.out.bitpos = w.pos;
    if w.n > 16 {
        let n = w.n - 16;
        w.out.put(n, ((w.acc >> 16) & ((1u64 << n) - 1)) as u32);
        w.n = 16;
    }
    if w.n > 0 {
        w.out.put(w.n, (w.acc & ((1u64 << w.n) - 1)) as u32);
    }
}

fn ba_pair(w: &mut Bacc<'_>, t: usize, x: i16, y: i16) {
    let dims = MP3_HUFF_DIMS[t];
    let mut x = i32::from(x);
    let mut y = i32::from(y);
    let sx = x < 0;
    let sy = y < 0;
    if sx {
        x = -x;
    }
    if sy {
        y = -y;
    }
    let idx = dims[1] as i32 * x.min(HUFF_ESCAPE) + y.min(HUFF_ESCAPE);
    let code = HUFF_CODE[t].unwrap();
    let len = HUFF_LEN[t].unwrap();
    if x < HUFF_ESCAPE && y < HUFF_ESCAPE {
        let mut v = code[idx as usize];
        let mut n = i32::from(len[idx as usize]);
        if x != 0 {
            v = v << 1 | u32::from(sx);
            n += 1;
        }
        if y != 0 {
            v = v << 1 | u32::from(sy);
            n += 1;
        }
        w.put(n, v);
        return;
    }
    w.put(i32::from(len[idx as usize]), code[idx as usize]);
    if x >= HUFF_ESCAPE {
        w.put(i32::from(dims[2]), (x - HUFF_ESCAPE) as u32);
    }
    if x != 0 {
        w.put(1, u32::from(sx));
    }
    if y >= HUFF_ESCAPE {
        w.put(i32::from(dims[2]), (y - HUFF_ESCAPE) as u32);
    }
    if y != 0 {
        w.put(1, u32::from(sy));
    }
}

/// Encode the spectrum of one granule (`put_spectrum`).
pub fn put_spectrum(
    header: u32,
    g: &Granule,
    co: &[i16; MP3_LINES],
    end: i32,
    out: &mut BitWriter,
) {
    let r = granule_regions(header, g);
    let bound = [0, r.end0, r.end1, r.big_end];
    let mut w = Bacc {
        out,
        pos: 0,
        n: 0,
        acc: 0,
    };
    w.pos = w.out.bitpos;
    for k in 0..3usize {
        let t = g.table_select[k] as usize;
        if t != 0 {
            let mut i = bound[k];
            while end < w.pos - w.n && i < bound[k + 1] {
                ba_pair(&mut w, t, co[i as usize], co[i as usize + 1]);
                i += 2;
            }
        }
    }
    let t = tables();
    let quad = &t.count1_codes[g.count1table_select as usize];
    let mut i = r.big_end;
    while end < w.pos - w.n && i + 4 <= MP3_LINES as i32 {
        let e = quad[(((co[i as usize] & 3) as usize) << 6)
            | (((co[i as usize + 1] & 3) as usize) << 4)
            | (((co[i as usize + 2] & 3) as usize) << 2)
            | ((co[i as usize + 3] & 3) as usize)];
        w.put(i32::from(e >> 10), u32::from(e & 0x3ff));
        i += 4;
    }
    while end < w.pos - w.n {
        let n = (w.pos - w.n - end).min(24);
        w.put(n, (1u32 << n) - 1);
    }
    ba_end(&mut w);
    w.out.bitpos = end;
    let at = ((end - OVERRUN_BITS) >> 3) as usize;
    let cur = rd32le(&w.out.buf, at);
    wr32le(
        &mut w.out.buf,
        at,
        cur & !(OVERRUN_MASK.wrapping_shl((end & 7) as u32)),
    );
}

fn get_pair_lin(inp: &mut BitReader, dims: &[u8; 3], mut x: i32, mut y: i32) -> (i32, i32) {
    let lin = i32::from(dims[2]);
    if lin != 0 && x + 1 == i32::from(dims[0]) {
        x += inp.read(lin) as i32;
    }
    if x != 0 && inp.read(1) == 1 {
        x = -x;
    }
    if lin != 0 && y + 1 == i32::from(dims[1]) {
        y += inp.read(lin) as i32;
    }
    if y != 0 && inp.read(1) == 1 {
        y = -y;
    }
    (x, y)
}

fn get_pair_rest(inp: &mut BitReader, dims: &[u8; 3], mut x: i32, mut y: i32) -> (i32, i32) {
    if dims[2] == 0 || (x + 1 != i32::from(dims[0]) && y + 1 != i32::from(dims[1])) {
        let ns = (x != 0) as i32 + (y != 0) as i32;
        if ns != 0 {
            let mut sg = inp.read(ns);
            if y != 0 {
                if sg & 1 != 0 {
                    y = -y;
                }
                sg >>= 1;
            }
            if sg & 1 != 0 {
                x = -x;
            }
        }
        (x, y)
    } else {
        get_pair_lin(inp, dims, x, y)
    }
}

fn get_pair(inp: &mut BitReader, t: usize, co: &mut [i16], at: usize) -> u32 {
    let dims = &MP3_HUFF_DIMS[t];
    let list = HUFF_LIST[t].unwrap();
    let mut v = 1u32;
    let tab = tables();
    let e = tab.huff_fast[t][(inp.peek(inp.bitpos - HUFF_PEEK as i32) & 1023) as usize];
    if e != 0 {
        inp.bitpos -= i32::from(e >> 8);
        let x = i32::from((e >> 4) & 0xf);
        let y = i32::from(e & 0xf);
        let (x, y) = get_pair_rest(inp, dims, x, y);
        co[at] = x as i16;
        co[at + 1] = y as i16;
        return 0;
    }
    let mut k = tab.huff_long[t] as usize;
    loop {
        let code = list[k] >> 8;
        if code == 0 {
            return 1;
        }
        while v < code {
            v = v * 2 + inp.read(1);
        }
        if v == code {
            let x = ((list[k] >> 4) & 0xf) as i32;
            let y = (list[k] & 0xf) as i32;
            let (x, y) = get_pair_lin(inp, dims, x, y);
            co[at] = x as i16;
            co[at + 1] = y as i16;
            return 0;
        }
        k += 1;
    }
}

fn get_quad(inp: &mut BitReader, table_b: usize, co: &mut [i16], at: usize) {
    let e = tables().quad_fast[table_b][(inp.peek(inp.bitpos - 10) & 1023) as usize];
    inp.bitpos -= i32::from(e >> 8);
    for j in 0..4 {
        let shift = 6 - 2 * j;
        let v = ((u32::from(e) >> shift) as i32).wrapping_shl(30) >> 30;
        co[at + j] = v as i16;
    }
}

/// Decode the spectrum of one granule (`get_spectrum`).
pub fn get_spectrum(
    header: u32,
    g: &Granule,
    co: &mut [i16; MP3_LINES],
    end: i32,
    inp: &mut BitReader,
) -> u32 {
    let r = granule_regions(header, g);
    let bound = [0, r.end0, r.end1, r.big_end];
    let mut err = 0u32;
    let base = inp.base();
    let at = (base as i32 + ((end - OVERRUN_BITS) >> 3)) as usize;
    let saved = rd32le(&inp.mem, at);
    wr32le(
        &mut inp.mem,
        at,
        saved | OVERRUN_MASK.wrapping_shl((end & 7) as u32),
    );
    co.fill(0);
    for k in 0..3usize {
        let t = g.table_select[k] as usize;
        if t != 0 {
            let mut i = bound[k];
            while end < inp.bitpos && i < bound[k + 1] {
                err |= get_pair(inp, t, co, i as usize);
                i += 2;
            }
        }
    }
    let mut i = r.big_end;
    while end < inp.bitpos && i + 4 <= MP3_LINES as i32 {
        get_quad(inp, g.count1table_select as usize, co, i as usize);
        i += 4;
    }
    while end < inp.bitpos {
        let n = (inp.bitpos - end).min(24);
        if inp.read(n) != (1u32 << n) - 1 {
            err = 1;
        }
    }
    inp.bitpos = end;
    wr32le(&mut inp.mem, at, saved);
    err
}

// Keep the scalefactor tables referenced until the scalefactor coding lands.
#[allow(dead_code)]
fn scalefactor_placeholder(slen: u32) {
    let _ = (
        MP3_LSF_NR,
        MP3_SCFSI_BAND,
        MP3_SLEN1,
        MP3_SLEN2,
        MP3_SCF_COUNT,
        SCF_SHORT,
    );
    let _ = slen;
}
