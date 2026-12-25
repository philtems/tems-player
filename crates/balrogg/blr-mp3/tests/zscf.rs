// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the `z` scalefactor models.

#![allow(clippy::needless_range_loop)]

use blr_mp3::z::coef::ZcState;
use blr_mp3::z::frame::{
    hdr_channels, hdr_granules, hdr_mpeg1, Granule, Mp3Frame, BLOCK_LONG, BLOCK_SHORT,
    MP3_SCF_COUNT, SCF_SHORT,
};
use blr_mp3::z::rc::Rc;
use blr_mp3::z::scf::{lsf_scf_model_code, lsf_sfb_count, scf_model_code, LsfModel, ScfModel};

const FIXTURE: &str = include_str!("fixtures/zscf_vectors.txt");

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

fn fnv_sf(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            for &v in &f.scalefac[i][j][..MP3_SCF_COUNT] {
                h = fnv_u16(h, v);
            }
        }
    }
    h
}

fn fnv_p2(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            h = fnv_i32(h, f.gr[i][j].part2_length);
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

fn fnv_prev(z: &ZcState, nch: usize) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    for ch in 0..nch {
        for &v in &z.scf_prev()[ch][..40] {
            h = fnv_byte(h, v);
        }
    }
    h
}

fn fnv_in(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    for i in 0..ngr {
        for j in 0..nch {
            let g = &f.gr[i][j];
            h = fnv_i32(h, g.block_type);
            h = fnv_i32(h, g.mixed_block);
            h = fnv_i32(h, g.window_switching);
            h = fnv_i32(h, g.scalefac_compress);
            for k in 0..4 {
                h = fnv_i32(h, f.scfsi[j][k]);
            }
        }
    }
    h
}

fn long_coded(g: &Granule, sfb: usize) -> bool {
    g.block_type != BLOCK_SHORT || (g.mixed_block != 0 && sfb < 8)
}

fn fill_frame(header: u32, seed: u32, short_blocks: bool, mixed: bool, dup: [bool; 2]) -> Mp3Frame {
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
            g.window_switching = i32::from(short_blocks);
            g.scalefac_compress = (rnd(&mut st) % if mpeg1 { 16 } else { 512 }) as i32;
            g.preflag = (rnd(&mut st) & 1) as i32;
            g.scalefac_scale = (rnd(&mut st) & 1) as i32;
            g.count1table_select = (rnd(&mut st) & 1) as i32;
            for v in &mut g.table_select {
                *v = (rnd(&mut st) % 32) as i32;
            }
            for v in &mut f.scfsi[j] {
                *v = (rnd(&mut st) & 1) as i32;
            }
            f.scalefac[i][j] = [0; MP3_SCF_COUNT];
            if mpeg1 {
                if short_blocks {
                    if mixed {
                        for k in 0..8 {
                            f.scalefac[i][j][k] = (rnd(&mut st) % 16) as u16;
                        }
                    }
                    for sfb in if mixed { 3 } else { 0 }..12 {
                        for k in 0..3 {
                            f.scalefac[i][j][SCF_SHORT + sfb * 3 + k] = (rnd(&mut st) % 16) as u16;
                        }
                    }
                } else {
                    for k in 0..21 {
                        f.scalefac[i][j][k] = (rnd(&mut st) % 16) as u16;
                    }
                }
            } else {
                let n = lsf_sfb_count(header, g, j);
                for k in 0..n {
                    f.scalefac[i][j][k] = (rnd(&mut st) % 16) as u16;
                }
            }
        }
    }

    if mpeg1 {
        for j in 0..nch {
            for b in 0..4 {
                if f.scfsi[j][b] != 0 {
                    let bands = [0usize, 6, 11, 16, 21];
                    for sfb in bands[b]..bands[b + 1] {
                        f.scalefac[1][j][sfb] = if long_coded(&f.gr[0][j], sfb) {
                            f.scalefac[0][j][sfb]
                        } else {
                            0
                        };
                    }
                }
            }
        }
    }

    for i in 0..ngr {
        if dup[i] && nch == 2 {
            f.gr[i][1].block_type = f.gr[i][0].block_type;
            f.gr[i][1].mixed_block = f.gr[i][0].mixed_block;
            f.gr[i][1].window_switching = f.gr[i][0].window_switching;
            f.gr[i][1].scalefac_compress = f.gr[i][0].scalefac_compress;
            f.scalefac[i][1] = f.scalefac[i][0];
        }
    }
    f
}

struct Case {
    name: String,
    opt: u32,
    in_hash: u64,
    enc_hash: u64,
    nbytes: usize,
    enc_sf: u64,
    enc_p2: u64,
    enc_prev: u64,
    dec_sf: u64,
    dec_p2: u64,
    dec_prev: u64,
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
            opt: f[3].parse().unwrap(),
            in_hash: f[5].parse().unwrap(),
            enc_hash: enc[1].parse().unwrap(),
            nbytes: enc[2].parse().unwrap(),
            enc_sf: enc[4].parse().unwrap(),
            enc_p2: enc[6].parse().unwrap(),
            enc_prev: enc[8].parse().unwrap(),
            dec_sf: dec[2].parse().unwrap(),
            dec_p2: dec[4].parse().unwrap(),
            dec_prev: dec[6].parse().unwrap(),
        });
    }
    out
}

#[test]
fn zscf_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 14);
    for c in cases {
        let (header, seed, short, mixed, dup) = match c.name.as_str() {
            "m1_long_l4" => (0xFFFB_9064, 1, false, false, [false, false]),
            "m1_long_l7" => (0xFFFB_9064, 2, false, false, [false, false]),
            "m1_short_l4" => (0xFFFB_9064, 3, true, false, [false, false]),
            "m1_mixed_l4" => (0xFFFB_9064, 4, true, true, [false, false]),
            "m1_scfsi_l4" => (0xFFFB_9064, 5, false, false, [false, false]),
            "m1_dup_l4" => (0xFFFB_9064, 6, false, false, [true, false]),
            "m1_short_l7" => (0xFFFB_9064, 7, true, false, [false, false]),
            "lsf_long_l4" => (0xFFF3_9064, 8, false, false, [false, false]),
            "lsf_short_l4" => (0xFFF3_9064, 9, true, false, [false, false]),
            "lsf_mixed_l4" => (0xFFF3_9064, 10, true, true, [false, false]),
            "lsf_dup_l4" => (0xFFF3_9064, 11, false, false, [true, false]),
            "lsf_is_l4" => (0xFFF3_B074, 12, false, false, [false, false]),
            "lsf_long_l7" => (0xFFF3_9064, 13, false, false, [false, false]),
            "lsf_short_l7" => (0xFFF3_9064, 14, true, false, [false, false]),
            other => panic!("unknown case {other}"),
        };

        let mut f = fill_frame(header, seed, short, mixed, dup);
        assert_eq!(fnv_in(&f), c.in_hash, "{} input", c.name);

        let mut scf = ScfModel::new();
        let mut lsf = LsfModel::new();
        let mut zc = ZcState::new(c.opt, 0, 0);
        zc.dup = dup;
        let mut rc = Rc::encoder();
        if hdr_mpeg1(header) != 0 {
            scf_model_code(&mut f, &mut rc, &mut zc, &mut scf);
        } else {
            lsf_scf_model_code(&mut f, &mut rc, &mut zc, &mut lsf);
        }
        rc.finish();
        let bytes = rc.into_bytes();
        let nch = hdr_channels(header) as usize;
        assert_eq!(fnv_bytes(&bytes), c.enc_hash, "{} stream", c.name);
        assert_eq!(bytes.len(), c.nbytes, "{} length", c.name);
        assert_eq!(fnv_sf(&f), c.enc_sf, "{} encoded sf", c.name);
        assert_eq!(fnv_p2(&f), c.enc_p2, "{} encoded p2", c.name);
        assert_eq!(fnv_prev(&zc, nch), c.enc_prev, "{} encoded prev", c.name);

        let mut d = fill_frame(header, seed, short, mixed, dup);
        for i in 0..hdr_granules(header) as usize {
            for j in 0..nch {
                d.scalefac[i][j] = [0; MP3_SCF_COUNT];
                d.gr[i][j].part2_length = 0;
            }
        }
        let mut scf = ScfModel::new();
        let mut lsf = LsfModel::new();
        let mut zc = ZcState::new(c.opt, 0, 0);
        zc.dup = dup;
        let mut rc = Rc::decoder(&bytes);
        if hdr_mpeg1(header) != 0 {
            scf_model_code(&mut d, &mut rc, &mut zc, &mut scf);
        } else {
            lsf_scf_model_code(&mut d, &mut rc, &mut zc, &mut lsf);
        }
        assert_eq!(fnv_sf(&d), c.dec_sf, "{} decoded sf", c.name);
        assert_eq!(fnv_p2(&d), c.dec_p2, "{} decoded p2", c.name);
        assert_eq!(fnv_prev(&zc, nch), c.dec_prev, "{} decoded prev", c.name);
    }
}
