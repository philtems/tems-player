// SPDX-License-Identifier: GPL-3.0-only

//! `part2_3_length` coding (`zpart23.c`).

#![allow(clippy::needless_range_loop)]

use crate::z::coef::FlatCtr;
use crate::z::frame::{granule_regions, Mp3Frame, MP3_LINES};
use crate::z::huff::{count1_code, huff_bits};
use crate::z::rates::RATES_W64;
use crate::z::rc::{code_bit, code_tree_lt, counters_init, Ctr, Rc};

const P23_BITS: i32 = 12;
const BIAS: u32 = 16;
const Z_CTR: Ctr = Ctr { p: 0, n: 0 };

/// Adaptive model for the part2/part3 lengths (`p23_model` in C).
pub struct Part23Model {
    raw: Ctr,
    nonzero: [[Ctr; 2]; 2],
    negative: [[Ctr; 2]; 2],
    magnitude: Box<[[[[Ctr; 4096]; 2]; 2]]>,
}

impl Part23Model {
    /// Create an initialised part2/part3 model.
    pub fn new() -> Self {
        let mut p = Self {
            raw: Ctr::default(),
            nonzero: [[Ctr::default(); 2]; 2],
            negative: [[Ctr::default(); 2]; 2],
            magnitude: vec![[[[Z_CTR; 4096]; 2]; 2]; 2].into_boxed_slice(),
        };
        counters_init(std::slice::from_mut(&mut p.raw));
        counters_init(p.nonzero.flatten_mut());
        counters_init(p.negative.flatten_mut());
        counters_init(p.magnitude.flatten_mut());
        p
    }
}

impl Default for Part23Model {
    fn default() -> Self {
        Self::new()
    }
}

fn line_at(f: &Mp3Frame, gr: usize, ch: usize, k: i32) -> i32 {
    let flat = (gr * 2 + ch) as i32 * MP3_LINES as i32 + k;
    if flat < 4 * MP3_LINES as i32 {
        let flat = flat as usize;
        i32::from(f.coef[flat / (2 * MP3_LINES)][flat / MP3_LINES % 2][flat % MP3_LINES])
    } else if flat == 4 * MP3_LINES as i32 {
        i32::from(f.crc_computed)
    } else {
        1
    }
}

fn count1_bits(f: &Mp3Frame, gr: usize, ch: usize, from: i32, nz: i32) -> i32 {
    let table_b = f.gr[gr][ch].count1table_select as usize;
    let mut est = 0;
    let mut i = from;
    while i < nz {
        let q = (line_at(f, gr, ch, i) as u32 & 3) << 6
            | (line_at(f, gr, ch, i + 1) as u32 & 3) << 4
            | (line_at(f, gr, ch, i + 2) as u32 & 3) << 2
            | (line_at(f, gr, ch, i + 3) as u32 & 3);
        est += i32::from(count1_code(table_b, q as usize) >> 10);
        i += 4;
    }
    est
}

fn estimate_bits(f: &Mp3Frame, gr: usize, ch: usize) -> i32 {
    let g = &f.gr[gr][ch];
    let coef = &f.coef[gr][ch];
    let r = granule_regions(f.header, g);
    let mut nz = MP3_LINES as i32;
    while nz > 0 && coef[(nz - 1) as usize] == 0 {
        nz -= 1;
    }
    huff_bits(coef, 0, r.end0, g.table_select[0] as usize)
        + huff_bits(coef, r.end0, r.end1, g.table_select[1] as usize)
        + huff_bits(coef, r.end1, r.big_end, g.table_select[2] as usize)
        + count1_bits(f, gr, ch, r.big_end, nz)
}

fn code_error(p: &mut Part23Model, rc: &mut Rc<'_>, gr: usize, ch: usize, mut err: i32) -> i32 {
    if !code_bit(rc, &mut p.nonzero[gr][ch], err != 0, &RATES_W64, BIAS) {
        return 0;
    }
    if err > 0 {
        err -= 1;
    }
    let mut neg = err < 0;
    if neg {
        err = -err;
    }
    neg = code_bit(rc, &mut p.negative[gr][ch], neg, &RATES_W64, BIAS);
    let mut a = code_tree_lt(
        rc,
        &mut p.magnitude[gr][ch][usize::from(neg)],
        P23_BITS,
        err as u32,
        1 << P23_BITS,
        &RATES_W64,
        BIAS,
    );
    if neg {
        a = a.wrapping_neg();
    }
    let ai = a as i32;
    if ai >= 0 {
        ai + 1
    } else {
        ai
    }
}

fn code_raw_lengths(f: &mut Mp3Frame, rc: &mut Rc<'_>, ngr: usize, nch: usize) {
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            g.raw_part2_3_length = rc.raw_bits(P23_BITS, g.raw_part2_3_length as u32) as i32;
            g.part2_3_length = 0;
        }
    }
}

/// Code the part2/part3 lengths of one frame (`part23_model_code`).
pub fn part23_model_code(f: &mut Mp3Frame, rc: &mut Rc<'_>, p: &mut Part23Model) {
    let ngr = crate::z::frame::hdr_granules(f.header) as usize;
    let nch = crate::z::frame::hdr_channels(f.header) as usize;
    f.raw = i32::from(code_bit(rc, &mut p.raw, f.raw != 0, &RATES_W64, BIAS));
    if f.raw != 0 {
        code_raw_lengths(f, rc, ngr, nch);
        return;
    }
    for i in 0..ngr {
        for j in 0..nch {
            let est = estimate_bits(f, i, j) + f.gr[i][j].part2_length;
            let err = f.gr[i][j].part2_3_length - est;
            f.gr[i][j].part2_3_length = code_error(p, rc, i, j, err) + est;
        }
    }
}
