// SPDX-License-Identifier: GPL-3.0-only

//! Raw side-information coding (`zframe.c`).

#![allow(clippy::needless_range_loop)]

use crate::z::bits::{BitReader, BitWriter};
use crate::z::frame::{
    hdr_channels, hdr_granules, hdr_mpeg1, Mp3Frame, BLOCK_LONG, BLOCK_SHORT, MP3_LINES,
};

const MAX_BIG_VALUES: i32 = (MP3_LINES / 2) as i32;
const MP3_LONG_BANDS: i32 = 22;

fn code_field(
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
    nbits: i32,
    f: &mut i32,
) -> i32 {
    if reading {
        *f = br.read(nbits) as i32;
    } else {
        bw.put(nbits, *f as u32);
    }
    *f
}

fn code_frame_fields(
    f: &mut Mp3Frame,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
    mpeg1: bool,
    nch: usize,
) {
    code_field(
        reading,
        br,
        bw,
        if mpeg1 { 9 } else { 8 },
        &mut f.main_data_begin,
    );
    let db = if mpeg1 {
        if nch == 2 {
            3
        } else {
            5
        }
    } else if nch == 2 {
        2
    } else {
        1
    };
    code_field(reading, br, bw, db, &mut f.private_bits);
    if mpeg1 {
        for i in 0..nch {
            for j in 0..4 {
                code_field(reading, br, bw, 1, &mut f.scfsi[i][j]);
            }
        }
    }
}

fn code_regions(
    g: &mut crate::z::frame::Granule,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) -> bool {
    g.block_type = BLOCK_LONG;
    g.mixed_block = 0;
    for v in &mut g.table_select {
        code_field(reading, br, bw, 5, v);
    }
    code_field(reading, br, bw, 4, &mut g.region0_count);
    code_field(reading, br, bw, 3, &mut g.region1_count);
    g.region0_count + 2 + g.region1_count > MP3_LONG_BANDS
}

fn code_window_switching(
    g: &mut crate::z::frame::Granule,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
    mpeg1: bool,
) {
    code_field(reading, br, bw, 2, &mut g.block_type);
    code_field(reading, br, bw, 1, &mut g.mixed_block);
    for v in g.table_select.iter_mut().take(2) {
        code_field(reading, br, bw, 5, v);
    }
    g.table_select[2] = 0;
    for v in &mut g.subblock_gain {
        code_field(reading, br, bw, 3, v);
    }
    g.region0_count = if !mpeg1 && g.block_type == BLOCK_SHORT {
        5
    } else {
        7
    };
    g.region1_count = 22;
}

fn code_granule(
    raw: i32,
    g: &mut crate::z::frame::Granule,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
    mpeg1: bool,
) -> bool {
    let mut bad = false;
    if raw != 0 {
        code_field(reading, br, bw, 12, &mut g.raw_part2_3_length);
    } else {
        code_field(reading, br, bw, 12, &mut g.part2_3_length);
    }
    if code_field(reading, br, bw, 9, &mut g.big_values) > MAX_BIG_VALUES {
        bad = true;
    }
    code_field(reading, br, bw, 8, &mut g.global_gain);
    code_field(
        reading,
        br,
        bw,
        if mpeg1 { 4 } else { 9 },
        &mut g.scalefac_compress,
    );
    if code_field(reading, br, bw, 1, &mut g.window_switching) == 0 {
        if code_regions(g, reading, br, bw) {
            bad = true;
        }
    } else {
        code_window_switching(g, reading, br, bw, mpeg1);
    }
    for &v in &g.table_select {
        if v == 4 || v == 14 {
            bad = true;
        }
    }
    if mpeg1 {
        code_field(reading, br, bw, 1, &mut g.preflag);
    }
    code_field(reading, br, bw, 1, &mut g.scalefac_scale);
    code_field(reading, br, bw, 1, &mut g.count1table_select);
    bad
}

/// Code one frame's side information (`mp3_code_side_info`).
pub fn mp3_code_side_info(
    f: &mut Mp3Frame,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) -> bool {
    let mpeg1 = hdr_mpeg1(f.header) != 0;
    let nch = hdr_channels(f.header) as usize;
    let ngr = hdr_granules(f.header) as usize;
    let mut bad = false;
    code_frame_fields(f, reading, br, bw, mpeg1, nch);
    for i in 0..ngr {
        for j in 0..nch {
            if code_granule(f.raw, &mut f.gr[i][j], reading, br, bw, mpeg1) {
                bad = true;
            }
        }
    }
    bad
}
