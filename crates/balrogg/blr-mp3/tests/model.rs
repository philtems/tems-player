// SPDX-License-Identifier: GPL-3.0-only

//! Full frame-model round-trip checks.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::frame::{
    hdr_channels, hdr_granules, hdr_mpeg1, Mp3Frame, BLOCK_LONG, MP3_LINES, MP3_SCF_COUNT,
};
use blr_mp3::z::model::Model;
use blr_mp3::z::rc::Rc;

const FIXTURE: &str = include_str!("fixtures/zmodel_vectors.txt");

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

fn fnv_frame(f: &Mp3Frame, zc: &blr_mp3::z::coef::ZcState) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    h = fnv_i32(h, f.raw);
    h = fnv_i32(h, f.main_data_begin);
    h = fnv_i32(h, f.main_data_begin_used);
    h = fnv_i32(h, f.private_bits);
    for i in 0..nch {
        for j in 0..4 {
            h = fnv_i32(h, f.scfsi[i][j]);
        }
    }
    for i in 0..ngr {
        for j in 0..nch {
            let g = &f.gr[i][j];
            h = fnv_i32(h, g.part2_3_length);
            h = fnv_i32(h, g.raw_part2_3_length);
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
            h = fnv_i32(h, g.count1table_select);
            for &v in &f.scalefac[i][j][..MP3_SCF_COUNT] {
                h = fnv_u16(h, v);
            }
            for &v in &f.coef[i][j][..MP3_LINES] {
                h = fnv_i16(h, v);
            }
        }
    }
    for i in 0..nch {
        for &v in &zc.scf_prev()[i][..40] {
            h = fnv_byte(h, v);
        }
    }
    h
}

fn fill_frame(header: u32, seed: u32) -> Mp3Frame {
    let mut f = Mp3Frame {
        header,
        ..Default::default()
    };
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mpeg1 = hdr_mpeg1(header) != 0;
    let mut st = seed;
    f.private_bits = (rnd(&mut st) % 32) as i32;
    f.crc_computed = rnd(&mut st) as u16;
    if mpeg1 {
        for i in 0..nch {
            for j in 0..4 {
                f.scfsi[i][j] = (rnd(&mut st) & 1) as i32;
            }
        }
    }
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            g.global_gain = 120 + (rnd(&mut st) % 100) as i32;
            g.scalefac_compress = (rnd(&mut st) % if mpeg1 { 16 } else { 512 }) as i32;
            g.window_switching = 0;
            g.block_type = BLOCK_LONG;
            g.table_select = [13, 13, 13];
            g.region0_count = 5;
            g.region1_count = 5;
            g.big_values = 10 + (rnd(&mut st) % 30) as i32;
            g.preflag = 0;
            g.scalefac_scale = 0;
            g.count1table_select = (rnd(&mut st) & 1) as i32;
            g.part2_3_length = 50 + (rnd(&mut st) % 150) as i32;
            for v in &mut f.scalefac[i][j][..21] {
                *v = (rnd(&mut st) % 16) as u16;
            }
            let big = g.big_values * 2;
            for k in 0..MP3_LINES {
                let v = if (k as i32) < big {
                    let r = rnd(&mut st);
                    let mut v = (r % 16) as i32;
                    if v != 0 && (r >> 8) & 1 != 0 {
                        v = -v;
                    }
                    v
                } else {
                    0
                };
                f.coef[i][j][k] = v as i16;
            }
        }
    }
    f
}

struct Case {
    name: String,
    opt: u32,
    nframes: usize,
    enc_hash: u64,
    nbytes: usize,
    enc: Vec<(u64, bool)>,
    dec: Vec<(u64, bool)>,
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
        let n = f[5].parse().unwrap();
        let mut encf = Vec::new();
        let mut decf = Vec::new();
        for _ in 0..n {
            let a: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
            let b: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
            encf.push((a[3].parse().unwrap(), a[5] != "0"));
            decf.push((b[3].parse().unwrap(), b[5] != "0"));
        }
        out.push(Case {
            name: f[1].to_string(),
            opt: f[3].parse().unwrap(),
            nframes: n,
            enc_hash: enc[1].parse().unwrap(),
            nbytes: enc[2].parse().unwrap(),
            enc: encf,
            dec: decf,
        });
    }
    out
}

#[test]
fn model_round_trips() {
    let cases = parse();
    assert_eq!(cases.len(), 3);
    for c in cases {
        let seed = match c.name.as_str() {
            "level4" => 1,
            "level5" => 2,
            "level7" => 3,
            other => panic!("unknown case {other}"),
        };
        let mut model = Model::new(c.opt, 0, 0);
        let mut rc = Rc::encoder();
        for i in 0..c.nframes {
            model.frame = fill_frame(0xFFFB_9064, seed + i as u32);
            model.code_frame(&mut rc);
            assert!(!model.bad, "{} frame {i} encode bad", c.name);
            assert_eq!(
                fnv_frame(&model.frame, model.zc()),
                c.enc[i].0,
                "{} frame {i} encoded",
                c.name
            );
            assert_eq!(model.bad, c.enc[i].1);
        }
        rc.finish();
        let bytes = rc.into_bytes();
        assert_eq!(fnv_bytes(&bytes), c.enc_hash, "{} stream", c.name);
        assert_eq!(bytes.len(), c.nbytes, "{} length", c.name);

        let mut model = Model::new(c.opt, 0, 0);
        let mut rc = Rc::decoder(&bytes);
        for i in 0..c.nframes {
            model.frame = Mp3Frame::default();
            model.code_frame(&mut rc);
            assert_eq!(
                fnv_frame(&model.frame, model.zc()),
                c.dec[i].0,
                "{} frame {i} decoded",
                c.name
            );
            assert_eq!(model.bad, c.dec[i].1);
        }
    }
}
