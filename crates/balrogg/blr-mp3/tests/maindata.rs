// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for raw MP3 main-data coding.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::bits::{BitReader, BitWriter, BITBUF_GUARD, OUT_START};
use blr_mp3::z::frame::{
    hdr_channels, hdr_granules, hdr_mpeg1, Mp3Frame, BLOCK_LONG, BLOCK_SHORT, MP3_LINES,
    MP3_SCF_COUNT, SCF_SHORT,
};
use blr_mp3::z::maindata::mp3_code_main_data;
use blr_mp3::z::scf::lsf_partition_info;
use blr_mp3::z::tables::{MP3_SLEN1, MP3_SLEN2};

const FIXTURE: &str = include_str!("fixtures/zmaindata_vectors.txt");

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

fn fnv_state(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            h = fnv_i32(h, f.gr[i][j].preflag);
            for &v in &f.scalefac[i][j][..MP3_SCF_COUNT] {
                h = fnv_u16(h, v);
            }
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

fn fill_frame(header: u32, seed: u32, short_blocks: bool, mixed: bool) -> Mp3Frame {
    let mut f = Mp3Frame {
        header,
        ..Default::default()
    };
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mpeg1 = hdr_mpeg1(header) != 0;
    let mut st = seed;
    for i in 0..ngr {
        for j in 0..nch {
            let g = &mut f.gr[i][j];
            g.block_type = if short_blocks {
                BLOCK_SHORT
            } else {
                BLOCK_LONG
            };
            g.mixed_block = if short_blocks && mixed { 1 } else { 0 };
            g.scalefac_compress = (rnd(&mut st) % if mpeg1 { 16 } else { 512 }) as i32;
            g.part2_3_length = 12000;
            g.table_select = [13, 13, 13];
            g.region0_count = 5;
            g.region1_count = 5;
            g.big_values = 10 + (rnd(&mut st) % 30) as i32;
            g.preflag = if mpeg1 { (rnd(&mut st) & 1) as i32 } else { 0 };
            g.scalefac_scale = 0;
            g.count1table_select = 0;
            f.scalefac[i][j] = [0; MP3_SCF_COUNT];

            if mpeg1 {
                let sfc = g.scalefac_compress as usize;
                let slen1 = MP3_SLEN1[sfc] as u32;
                let slen2 = MP3_SLEN2[sfc] as u32;
                if short_blocks {
                    if mixed {
                        for k in 0..8 {
                            f.scalefac[i][j][k] = if slen1 != 0 {
                                (rnd(&mut st) % (1 << slen1)) as u16
                            } else {
                                0
                            };
                        }
                    }
                    for sfb in if mixed { 3 } else { 0 }..12 {
                        let slen = if sfb < 6 { slen1 } else { slen2 };
                        for k in 0..3 {
                            f.scalefac[i][j][SCF_SHORT + sfb * 3 + k] = if slen != 0 {
                                (rnd(&mut st) % (1 << slen)) as u16
                            } else {
                                0
                            };
                        }
                    }
                } else {
                    for k in 0..21 {
                        let slen = if k < 11 { slen1 } else { slen2 };
                        f.scalefac[i][j][k] = if slen != 0 {
                            (rnd(&mut st) % (1 << slen)) as u16
                        } else {
                            0
                        };
                    }
                }
            } else {
                let (nbits, counts) = lsf_partition_info(header, g, j);
                let mut k = 0;
                for p in 0..4 {
                    for _ in 0..counts[p] {
                        f.scalefac[i][j][k] = if nbits[p] != 0 {
                            (rnd(&mut st) % (1 << nbits[p])) as u16
                        } else {
                            0
                        };
                        k += 1;
                    }
                }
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
            if big > 0 {
                f.coef[i][j][0] = 1;
            }
        }
    }
    f
}

struct Case {
    name: String,
    enc_hash: u64,
    nbytes: usize,
    enc_state: u64,
    dec_state: u64,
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
            enc_hash: enc[1].parse().unwrap(),
            nbytes: enc[2].parse().unwrap(),
            enc_state: enc[4].parse().unwrap(),
            dec_state: dec[2].parse().unwrap(),
        });
    }
    out
}

#[test]
fn maindata_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 7);
    for c in cases {
        let (header, seed, short, mixed) = match c.name.as_str() {
            "m1_long" => (0xFFFB_9064, 1, false, false),
            "m1_short" => (0xFFFB_9064, 2, true, false),
            "m1_mixed" => (0xFFFB_9064, 3, true, true),
            "lsf_long" => (0xFFF3_9064, 4, false, false),
            "lsf_short" => (0xFFF3_9064, 5, true, false),
            "lsf_mixed" => (0xFFF3_9064, 6, true, true),
            "lsf_is" => (0xFFF3_B074, 7, false, false),
            other => panic!("unknown case {other}"),
        };
        let mut f = fill_frame(header, seed, short, mixed);
        let mut d = f.clone();
        let mut br = BitReader::new();
        let mut bw = BitWriter::new();
        mp3_code_main_data(&mut f, false, &mut br, &mut bw);
        let start = (bw.bitpos / 8) as usize;
        let stream = bw.buf[start..OUT_START as usize].to_vec();
        assert_eq!(fnv_bytes(&stream), c.enc_hash, "{} stream", c.name);
        assert_eq!(stream.len(), c.nbytes, "{} length", c.name);
        assert_eq!(fnv_state(&f), c.enc_state, "{} encoded state", c.name);

        for i in 0..hdr_granules(header) as usize {
            for j in 0..hdr_channels(header) as usize {
                d.scalefac[i][j] = [0; MP3_SCF_COUNT];
                d.coef[i][j] = [0; MP3_LINES];
            }
        }
        let mut br = BitReader::new();
        br.mem[BITBUF_GUARD..BITBUF_GUARD + OUT_START as usize]
            .copy_from_slice(&bw.buf[..OUT_START as usize]);
        br.top = 0;
        br.bitpos = OUT_START * 8;
        br.frame_bits = OUT_START * 8;
        let mut bw = BitWriter::new();
        mp3_code_main_data(&mut d, true, &mut br, &mut bw);
        assert_eq!(fnv_state(&d), c.dec_state, "{} decoded state", c.name);
    }
}
