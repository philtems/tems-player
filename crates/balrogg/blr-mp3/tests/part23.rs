// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the `z` part2/part3-length model.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::frame::{hdr_channels, hdr_granules, Mp3Frame, MP3_LINES};
use blr_mp3::z::part23::{part23_model_code, Part23Model};
use blr_mp3::z::rc::Rc;

const FIXTURE: &str = include_str!("fixtures/zpart23_vectors.txt");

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

fn fnv_bytes(p: &[u8]) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    for &b in p {
        h = fnv_byte(h, b);
    }
    h
}

fn fnv_in(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    h = fnv_i32(h, f.raw);
    h = fnv_i32(h, i32::from(f.crc_computed));
    for i in 0..ngr {
        for j in 0..nch {
            let g = &f.gr[i][j];
            h = fnv_i32(h, g.big_values);
            for &v in &g.table_select {
                h = fnv_i32(h, v);
            }
            h = fnv_i32(h, g.region0_count);
            h = fnv_i32(h, g.region1_count);
            h = fnv_i32(h, g.count1table_select);
            h = fnv_i32(h, g.part2_length);
            for &v in &f.coef[i][j][..MP3_LINES] {
                h = fnv_i16(h, v);
            }
        }
    }
    h
}

fn fnv_lengths(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.raw);
    for i in 0..ngr {
        for j in 0..nch {
            h = fnv_i32(h, f.gr[i][j].part2_3_length);
            h = fnv_i32(h, f.gr[i][j].raw_part2_3_length);
        }
    }
    h
}

fn fill_frame(header: u32, seed: u32, raw: i32) -> Mp3Frame {
    let mut f = Mp3Frame {
        header,
        raw,
        ..Default::default()
    };
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mut st = seed;
    f.crc_computed = rnd(&mut st) as u16;
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            g.big_values = (rnd(&mut st) % 289) as i32;
            for v in &mut g.table_select {
                let mut x = (rnd(&mut st) % 32) as i32;
                if x == 4 || x == 14 {
                    x = 0;
                }
                *v = x;
            }
            g.region0_count = (rnd(&mut st) % 16) as i32;
            g.region1_count = (rnd(&mut st) % 8) as i32;
            g.count1table_select = (rnd(&mut st) & 1) as i32;
            g.part2_length = (rnd(&mut st) % 500) as i32;
            if raw != 0 {
                g.raw_part2_3_length = (rnd(&mut st) % 4096) as i32;
            } else {
                g.part2_3_length = (rnd(&mut st) % 4096) as i32;
            }

            let big = g.big_values * 2;
            for k in 0..MP3_LINES {
                let v = if (k as i32) < big {
                    let r = rnd(&mut st);
                    let mag = match r % 16 {
                        0..=4 => 0,
                        5..=7 => 1,
                        8..=9 => 2 + ((r >> 8) % 6),
                        10..=12 => 8 + ((r >> 8) % 24),
                        13..=14 => 32 + ((r >> 8) % 64),
                        _ => 96 + ((r >> 8) % 512),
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
        }
    }
    f
}

struct Case {
    name: String,
    in_hash: u64,
    enc_hash: u64,
    nbytes: usize,
    enc_len: u64,
    dec_len: u64,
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
        let dec: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        out.push(Case {
            name: f[1].to_string(),
            in_hash: f[3].parse().unwrap(),
            enc_hash: enc[1].parse().unwrap(),
            nbytes: enc[2].parse().unwrap(),
            enc_len: enc[4].parse().unwrap(),
            dec_len: dec[2].parse().unwrap(),
        });
    }
    out
}

#[test]
fn part23_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 6);
    for c in cases {
        let (header, seed, raw) = match c.name.as_str() {
            "m1_long" => (0xFFFB_9064, 1, 0),
            "m1_dense" => (0xFFFB_9064, 2, 0),
            "m1_count1" => (0xFFFB_9064, 3, 0),
            "m1_raw" => (0xFFFB_9064, 4, 1),
            "lsf_long" => (0xFFF3_9064, 5, 0),
            "lsf_raw" => (0xFFF3_9064, 6, 1),
            other => panic!("unknown case {other}"),
        };
        let mut f = fill_frame(header, seed, raw);
        assert_eq!(fnv_in(&f), c.in_hash, "{} input", c.name);

        let mut p = Part23Model::new();
        let mut rc = Rc::encoder();
        part23_model_code(&mut f, &mut rc, &mut p);
        rc.finish();
        let bytes = rc.into_bytes();
        assert_eq!(fnv_bytes(&bytes), c.enc_hash, "{} stream", c.name);
        assert_eq!(bytes.len(), c.nbytes, "{} length", c.name);
        assert_eq!(fnv_lengths(&f), c.enc_len, "{} encoded lengths", c.name);

        let mut d = fill_frame(header, seed, raw);
        for i in 0..hdr_granules(header) as usize {
            for j in 0..hdr_channels(header) as usize {
                d.gr[i][j].part2_3_length = 0;
                d.gr[i][j].raw_part2_3_length = 0;
            }
        }
        let mut p = Part23Model::new();
        let mut rc = Rc::decoder(&bytes);
        part23_model_code(&mut d, &mut rc, &mut p);
        assert_eq!(fnv_lengths(&d), c.dec_len, "{} decoded lengths", c.name);
    }
}
