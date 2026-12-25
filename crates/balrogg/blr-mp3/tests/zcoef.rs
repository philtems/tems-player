// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the `z` coefficient context model.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::coef::{CoefModel, ZcState};
use blr_mp3::z::frame::{
    hdr_channels, hdr_granules, Granule, Mp3Frame, BLOCK_LONG, BLOCK_SHORT, MP3_LINES,
    MP3_SCF_COUNT,
};
use blr_mp3::z::rc::Rc;

const FIXTURE: &str = include_str!("fixtures/zcoef_vectors.txt");

fn rnd(s: &mut u32) -> u32 {
    let mut x = *s;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *s = x;
    x
}

fn fnv_byte(mut h: u64, b: u8) -> u64 {
    h ^= u64::from(b);
    h.wrapping_mul(1_099_511_628_211)
}

fn fnv_u16(mut h: u64, v: u16) -> u64 {
    h = fnv_byte(h, v as u8);
    fnv_byte(h, (v >> 8) as u8)
}

fn fnv_i16(h: u64, v: i16) -> u64 {
    fnv_u16(h, v as u16)
}

fn fnv_i32(mut h: u64, v: i32) -> u64 {
    h = fnv_u16(h, v as u16);
    fnv_u16(h, ((v as u32) >> 16) as u16)
}

fn fnv_granule(mut h: u64, g: &Granule) -> u64 {
    h = fnv_i32(h, g.big_values);
    h = fnv_i32(h, g.global_gain);
    h = fnv_i32(h, g.scalefac_compress);
    h = fnv_i32(h, g.window_switching);
    h = fnv_i32(h, g.block_type);
    h = fnv_i32(h, g.mixed_block);
    for &v in &g.table_select {
        h = fnv_i32(h, v);
    }
    for &v in &g.subblock_gain {
        h = fnv_i32(h, v);
    }
    h = fnv_i32(h, g.region0_count);
    h = fnv_i32(h, g.region1_count);
    h = fnv_i32(h, g.preflag);
    h = fnv_i32(h, g.scalefac_scale);
    fnv_i32(h, g.count1table_select)
}

fn fnv_grs(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    for i in 0..ngr {
        for j in 0..nch {
            h = fnv_granule(h, &f.gr[i][j]);
            for &v in &f.scalefac[i][j][..MP3_SCF_COUNT] {
                h = fnv_u16(h, v);
            }
        }
    }
    h
}

fn fnv_coefs(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            for &v in &f.coef[i][j][..MP3_LINES] {
                h = fnv_i16(h, v);
            }
        }
    }
    h
}

fn fnv_frame(f: &Mp3Frame) -> u64 {
    let mut h = fnv_grs(f);
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            for &v in &f.coef[i][j][..MP3_LINES] {
                h = fnv_i16(h, v);
            }
        }
    }
    h
}

fn fnv_bytes(p: &[u8]) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    for &b in p {
        h = fnv_byte(h, b);
    }
    h
}

fn fill_frame(header: u32, seed: u32, short_blocks: bool, mixed: bool, dup: [bool; 2]) -> Mp3Frame {
    let mut f = Mp3Frame {
        header,
        ..Default::default()
    };
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mut st = seed;
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            g.big_values = 4 + (rnd(&mut st) % 180) as i32;
            g.global_gain = 120 + (rnd(&mut st) % 100) as i32;
            g.scalefac_compress = (rnd(&mut st) % 16) as i32;
            g.window_switching = i32::from(short_blocks);
            if short_blocks {
                g.block_type = BLOCK_SHORT;
                g.mixed_block = i32::from(mixed);
                g.table_select[0] = (rnd(&mut st) % 32) as i32;
                g.table_select[1] = (rnd(&mut st) % 32) as i32;
                for v in &mut g.subblock_gain {
                    *v = (rnd(&mut st) % 8) as i32;
                }
            } else {
                g.block_type = BLOCK_LONG;
                g.region0_count = (rnd(&mut st) % 16) as i32;
                g.region1_count = (rnd(&mut st) % 8) as i32;
                for v in &mut g.table_select {
                    *v = (rnd(&mut st) % 32) as i32;
                }
            }
            g.preflag = (rnd(&mut st) & 1) as i32;
            g.scalefac_scale = (rnd(&mut st) & 1) as i32;
            g.count1table_select = (rnd(&mut st) & 1) as i32;
            for v in &mut f.scalefac[i][j] {
                *v = (rnd(&mut st) % 16) as u16;
            }

            let big = g.big_values * 2;
            for k in 0..MP3_LINES {
                let v = if (k as i32) < big {
                    let r = rnd(&mut st);
                    let mag = match r % 16 {
                        0..=6 => 0,
                        7..=10 => 1,
                        11..=12 => 2 + ((r >> 8) % 4),
                        13 => 6 + ((r >> 8) % 10),
                        14 => 16 + ((r >> 8) % 48),
                        _ => 64 + ((r >> 8) % 400),
                    };
                    let mut v = mag as i32;
                    if mag != 0 && (r >> 16) & 1 != 0 {
                        v = -v;
                    }
                    v
                } else {
                    (rnd(&mut st) % 3) as i32 - 1
                };
                f.coef[i][j][k] = v as i16;
            }
            if big > 0 {
                f.coef[i][j][0] = (1 + (rnd(&mut st) % 7)) as i16;
            }
            if big > 1 {
                f.coef[i][j][1] = (2 + (rnd(&mut st) % 30)) as i16;
            }
        }
    }
    for i in 0..ngr {
        if dup[i] && nch == 2 {
            f.gr[i][1].big_values = f.gr[i][0].big_values;
            f.coef[i][1] = f.coef[i][0];
        }
    }
    f
}

struct Case {
    name: String,
    opt: u32,
    kshift: i32,
    nzshift: i32,
    in_hash: u64,
    enc_hash: u64,
    nbytes: usize,
    enc_gr: u64,
    enc_coef: u64,
    dec_gr: u64,
    dec_coef: u64,
}

fn parse() -> Vec<Case> {
    let mut out = Vec::new();
    let mut lines = FIXTURE.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(f[0], "case");
        let enc: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(enc[0], "enc");
        let dec: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(dec[0], "dec");
        out.push(Case {
            name: f[1].to_string(),
            opt: f[3].parse().unwrap(),
            kshift: f[5].parse().unwrap(),
            nzshift: f[7].parse().unwrap(),
            in_hash: f[9].parse().unwrap(),
            enc_hash: enc[1].parse().unwrap(),
            nbytes: enc[2].parse().unwrap(),
            enc_gr: enc[4].parse().unwrap(),
            enc_coef: enc[6].parse().unwrap(),
            dec_gr: dec[2].parse().unwrap(),
            dec_coef: dec[4].parse().unwrap(),
        });
    }
    out
}

#[test]
fn zcoef_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 12);
    for c in cases {
        let (header, seed, short, mixed, dup) = match c.name.as_str() {
            "long_l0" => (0xFFFB_9064, 1, false, false, [false, false]),
            "long_l4" => (0xFFFB_9064, 2, false, false, [false, false]),
            "long_l5" => (0xFFFB_9064, 3, false, false, [false, false]),
            "long_l6" => (0xFFFB_9064, 4, false, false, [false, false]),
            "long_l7" => (0xFFFB_9064, 5, false, false, [false, false]),
            "dup_l5" => (0xFFFB_9064, 6, false, false, [true, false]),
            "short_l5" => (0xFFFB_9064, 7, true, false, [false, false]),
            "mixed_l5" => (0xFFFB_9064, 8, true, true, [false, false]),
            "joint_l6" => (0xFFFB_B064, 9, false, false, [false, false]),
            "lsf_l4" => (0xFFF3_9064, 10, false, false, [false, false]),
            "long_l4_t3" => (0xFFFB_9064, 11, false, false, [false, false]),
            "long_l7_t1" => (0xFFFB_9064, 12, false, false, [false, false]),
            other => panic!("unknown case {other}"),
        };

        let mut f = fill_frame(header, seed, short, mixed, dup);
        assert_eq!(fnv_frame(&f), c.in_hash, "{} input", c.name);

        let mut cm = CoefModel::new();
        let mut zc = ZcState::new(c.opt, c.kshift, c.nzshift);
        zc.dup = dup;
        let mut rc = Rc::encoder();
        cm.code(&mut f, &mut rc, &mut zc);
        rc.finish();
        let bytes = rc.into_bytes();
        assert_eq!(fnv_bytes(&bytes), c.enc_hash, "{} stream", c.name);
        assert_eq!(bytes.len(), c.nbytes, "{} length", c.name);
        assert_eq!(fnv_grs(&f), c.enc_gr, "{} encoded fields", c.name);
        assert_eq!(fnv_coefs(&f), c.enc_coef, "{} encoded coef", c.name);

        let mut d = fill_frame(header, seed, short, mixed, dup);
        for i in 0..hdr_granules(header) as usize {
            for j in 0..hdr_channels(header) as usize {
                d.gr[i][j].big_values = 0;
                d.gr[i][j].region0_count = 0;
                d.gr[i][j].region1_count = 0;
                d.gr[i][j].table_select = [0; 3];
                d.coef[i][j] = [0; MP3_LINES];
            }
        }
        let mut cm = CoefModel::new();
        let mut zc = ZcState::new(c.opt, c.kshift, c.nzshift);
        zc.dup = dup;
        let mut rc = Rc::decoder(&bytes);
        cm.code(&mut d, &mut rc, &mut zc);
        assert_eq!(fnv_grs(&d), c.dec_gr, "{} decoded fields", c.name);
        assert_eq!(fnv_coefs(&d), c.dec_coef, "{} decoded coef", c.name);
    }
}
