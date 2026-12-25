// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the raw MP3 side-information coder.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::bits::{BitReader, BitWriter, BITBUF_GUARD, OUT_START};
use blr_mp3::z::frame::{hdr_channels, hdr_granules, hdr_mpeg1, Mp3Frame};
use blr_mp3::z::sideinfo::mp3_code_side_info;

const FIXTURE: &str = include_str!("fixtures/zsideinfo_vectors.txt");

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

fn fnv_frame(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    h = fnv_i32(h, f.raw);
    h = fnv_i32(h, f.main_data_begin);
    h = fnv_i32(h, f.private_bits);
    for j in 0..nch {
        for k in 0..4 {
            h = fnv_i32(h, f.scfsi[j][k]);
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
    let mpeg1 = hdr_mpeg1(header) != 0;
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mut st = seed;
    f.main_data_begin = (rnd(&mut st) % if mpeg1 { 512 } else { 256 }) as i32;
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
    f.private_bits = (rnd(&mut st) % (1 << db)) as i32;
    if mpeg1 {
        for j in 0..nch {
            for k in 0..4 {
                f.scfsi[j][k] = (rnd(&mut st) & 1) as i32;
            }
        }
    }
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            if raw != 0 {
                g.raw_part2_3_length = (rnd(&mut st) % 4096) as i32;
            } else {
                g.part2_3_length = (rnd(&mut st) % 4096) as i32;
            }
            g.big_values = (rnd(&mut st) % 289) as i32;
            g.global_gain = (rnd(&mut st) % 256) as i32;
            g.scalefac_compress = (rnd(&mut st) % if mpeg1 { 16 } else { 512 }) as i32;
            g.window_switching = (rnd(&mut st) & 1) as i32;
            if g.window_switching == 0 {
                for v in &mut g.table_select {
                    let mut x = (rnd(&mut st) % 32) as i32;
                    if x == 4 || x == 14 {
                        x = 0;
                    }
                    *v = x;
                }
                g.region0_count = (rnd(&mut st) % 16) as i32;
                g.region1_count = (rnd(&mut st) % 8) as i32;
            } else {
                g.block_type = (rnd(&mut st) % 4) as i32;
                g.mixed_block = (rnd(&mut st) & 1) as i32;
                for v in &mut g.table_select {
                    let mut x = (rnd(&mut st) % 32) as i32;
                    if x == 4 || x == 14 {
                        x = 0;
                    }
                    *v = x;
                }
                for v in &mut g.subblock_gain {
                    *v = (rnd(&mut st) % 8) as i32;
                }
            }
            g.preflag = if mpeg1 { (rnd(&mut st) & 1) as i32 } else { 0 };
            g.scalefac_scale = (rnd(&mut st) & 1) as i32;
            g.count1table_select = (rnd(&mut st) & 1) as i32;
        }
    }
    f
}

struct Case {
    name: String,
    in_hash: u64,
    enc_hash: u64,
    nbytes: usize,
    bad: bool,
    after: u64,
    dec: u64,
    dec_bad: bool,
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
            bad: enc[4] != "0",
            after: enc[6].parse().unwrap(),
            dec: dec[1].parse().unwrap(),
            dec_bad: dec[3] != "0",
        });
    }
    out
}

#[test]
fn sideinfo_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 5);
    for c in cases {
        let (header, seed, raw) = match c.name.as_str() {
            "m1_long" => (0xFFFB_9064, 1, 0),
            "m1_short" => (0xFFFB_9064, 2, 0),
            "m1_raw" => (0xFFFB_9064, 3, 1),
            "lsf_long" => (0xFFF3_9064, 4, 0),
            "lsf_raw" => (0xFFF3_9064, 5, 1),
            other => panic!("unknown case {other}"),
        };
        let mut f = fill_frame(header, seed, raw);
        assert_eq!(fnv_frame(&f), c.in_hash, "{} input", c.name);

        let mut br = BitReader::new();
        let mut bw = BitWriter::new();
        let bad = mp3_code_side_info(&mut f, false, &mut br, &mut bw);
        assert_eq!(bad, c.bad, "{} bad", c.name);
        let start = (bw.bitpos / 8) as usize;
        let stream = bw.buf[start..OUT_START as usize].to_vec();
        assert_eq!(fnv_bytes(&stream), c.enc_hash, "{} stream", c.name);
        assert_eq!(stream.len(), c.nbytes, "{} length", c.name);
        assert_eq!(fnv_frame(&f), c.after, "{} after", c.name);

        let mut d = Mp3Frame {
            header,
            raw,
            ..Default::default()
        };
        let mut br = BitReader::new();
        let at = BITBUF_GUARD + OUT_START as usize - stream.len();
        br.mem[at..BITBUF_GUARD + OUT_START as usize].copy_from_slice(&stream);
        br.top = 0;
        br.bitpos = OUT_START * 8;
        br.frame_bits = OUT_START * 8;
        let mut bw = BitWriter::new();
        let bad = mp3_code_side_info(&mut d, true, &mut br, &mut bw);
        assert_eq!(bad, c.dec_bad, "{} dec bad", c.name);
        assert_eq!(fnv_frame(&d), c.dec, "{} decoded", c.name);
    }
}
