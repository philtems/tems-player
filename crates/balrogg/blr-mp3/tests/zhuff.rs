// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the `z` Huffman/spectrum coder.

use blr_mp3::z::bits::{BitReader, BitWriter, BITBUF_GUARD, OUT_START};
use blr_mp3::z::frame::{granule_regions, Granule, Mp3Frame, MP3_LINES};
use blr_mp3::z::huff::{get_spectrum, put_spectrum};
use blr_mp3::z::tables::MP3_HUFF_DIMS;

const FIXTURE: &str = include_str!("fixtures/zhuff_vectors.txt");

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

fn fnv_bytes(mut h: u64, b: &[u8]) -> u64 {
    for &x in b {
        h = fnv_byte(h, x);
    }
    h
}

fn fnv_coef(co: &[i16; MP3_LINES]) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    for &v in co {
        h = fnv_byte(h, (v as u16 >> 8) as u8);
        h = fnv_byte(h, v as u8);
    }
    h
}

fn val_for(t: usize, r: u32, sign: &mut bool) -> i16 {
    let lin = MP3_HUFF_DIMS[t][2] as i32;
    let maxv = if lin != 0 {
        14 + (1 << lin)
    } else {
        MP3_HUFF_DIMS[t][0] as i32 - 1
    };
    let v = (r % (maxv + 1) as u32) as i16;
    *sign = (r >> 31) & 1 != 0;
    v
}

fn build(t0: usize, t1: usize, t2: usize, seed: u32, big: i32) -> (Mp3Frame, Granule) {
    let mut f = Mp3Frame {
        header: 0xFFFB_9064,
        ..Default::default()
    };
    let mut g = Granule {
        big_values: big,
        region0_count: 0,
        region1_count: 0,
        ..Granule::default()
    };
    g.table_select = [t0 as i32, t1 as i32, t2 as i32];
    g.count1table_select = 0;
    f.gr[0][0] = g;
    let r = granule_regions(f.header, &f.gr[0][0]);
    let bound = [0, r.end0, r.end1, r.big_end];
    let mut st = seed;
    for i in 0..MP3_LINES as i32 {
        let k = if i < bound[1] {
            0
        } else if i < bound[2] {
            1
        } else if i < bound[3] {
            2
        } else {
            3
        };
        let v = if k == 3 {
            (rnd(&mut st) % 3) as i32 - 1
        } else {
            let t = if k == 0 {
                t0
            } else if k == 1 {
                t1
            } else {
                t2
            };
            let mut sign = false;
            let m = val_for(t, rnd(&mut st), &mut sign);
            if sign {
                -(m as i32)
            } else {
                m as i32
            }
        };
        f.coef[0][0][i as usize] = v as i16;
    }
    (f, g)
}

struct Want {
    end: i32,
    bitpos: i32,
    start: i64,
    bytes: i64,
    bits: u64,
    coef: u64,
    err: u32,
}

fn parse() -> Vec<(&'static str, Want)> {
    let mut out = Vec::new();
    let mut lines = FIXTURE.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(f[0], "case");
        let name = f[1];
        let w = Want {
            end: f[3].parse().unwrap(),
            bitpos: f[5].parse().unwrap(),
            start: f[7].parse().unwrap(),
            bytes: f[9].parse().unwrap(),
            bits: f[11].parse().unwrap(),
            coef: f[13].parse().unwrap(),
            err: lines
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap(),
        };
        out.push((name, w));
    }
    out
}

#[test]
fn zhuff_matches_c() {
    let cases = parse();
    assert_eq!(cases.len(), 4);
    for (name, w) in cases {
        let (t0, t1, t2, seed) = match name {
            "small" => (5, 6, 7, 1),
            "escape" => (16, 17, 24, 2),
            "mid" => (7, 8, 9, 3),
            "unaligned" => (10, 11, 12, 4),
            _ => panic!("unknown case {name}"),
        };
        let (f, g) = build(t0, t1, t2, seed, 4);
        let mut bw = BitWriter::new();
        put_spectrum(f.header, &g, &f.coef[0][0], w.end, &mut bw);
        assert_eq!(bw.bitpos, w.bitpos, "{name} bitpos");
        let start = (w.end >> 3) as usize;
        assert_eq!(start as i64, w.start, "{name} start");
        assert_eq!((OUT_START - start as i32) as i64, w.bytes, "{name} bytes");
        let h = fnv_bytes(
            1_469_598_103_934_665_603,
            &bw.buf[start..OUT_START as usize],
        );
        assert_eq!(h, w.bits, "{name} stream");

        let mut br = BitReader::new();
        br.mem[BITBUF_GUARD..BITBUF_GUARD + OUT_START as usize]
            .copy_from_slice(&bw.buf[..OUT_START as usize]);
        br.top = 0;
        br.bitpos = OUT_START * 8;
        br.frame_bits = OUT_START * 8;
        let mut dec = [0i16; MP3_LINES];
        let err = get_spectrum(f.header, &g, &mut dec, w.end, &mut br);
        assert_eq!(err, w.err, "{name} err");
        assert_eq!(fnv_coef(&dec), w.coef, "{name} coef");
        assert_eq!(dec, f.coef[0][0], "{name} coefficients");
        assert_eq!(br.bitpos, w.end, "{name} final bitpos");
    }
}
