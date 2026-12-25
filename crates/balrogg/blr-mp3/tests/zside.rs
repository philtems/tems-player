// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks for the adaptive `z` side model.

#![allow(clippy::needless_range_loop, clippy::while_let_on_iterator)]

use blr_mp3::z::coef::ZcState;
use blr_mp3::z::frame::{hdr_channels, hdr_granules, hdr_mpeg1, Mp3Frame};
use blr_mp3::z::rc::Rc;
use blr_mp3::z::side::{side_model_code, SideModel};

const FIXTURE: &str = include_str!("fixtures/zside_vectors.txt");
const HEADERS: [u32; 5] = [
    0xFFFB_9064,
    0xFFFB_A064,
    0xFFF3_9064,
    0xFFFB_0064,
    0xFFFB_D064,
];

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

fn fnv_side(f: &Mp3Frame) -> u64 {
    let mut h = 1_469_598_103_934_665_603;
    let ngr = hdr_granules(f.header) as usize;
    let nch = hdr_channels(f.header) as usize;
    h = fnv_i32(h, f.header as i32);
    h = fnv_i32(h, f.private_bits);
    for i in 0..nch {
        for j in 0..4 {
            h = fnv_i32(h, f.scfsi[i][j]);
        }
    }
    for i in 0..ngr {
        for j in 0..nch {
            let g = &f.gr[i][j];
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
            h = fnv_i32(h, g.preflag);
            h = fnv_i32(h, g.scalefac_scale);
            h = fnv_i32(h, g.count1table_select);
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
            g.global_gain = (rnd(&mut st) % 256) as i32;
            g.scalefac_compress = (rnd(&mut st) % if mpeg1 { 16 } else { 512 }) as i32;
            g.window_switching = (rnd(&mut st) & 1) as i32;
            if g.window_switching != 0 {
                g.block_type = (rnd(&mut st) % 4) as i32;
                g.mixed_block = (rnd(&mut st) & 1) as i32;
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

#[test]
fn side_matches_c() {
    let mut lines = FIXTURE.lines();
    let mut header = None;
    let mut frames = Vec::new();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("case ") {
            let f: Vec<&str> = rest.split_whitespace().collect();
            assert_eq!(f[0], "seq");
            header = Some((f[4].parse::<u64>().unwrap(), f[5].parse::<usize>().unwrap()));
        } else if let Some(rest) = line.strip_prefix("f ") {
            let f: Vec<&str> = rest.split_whitespace().collect();
            frames.push((
                f[2].parse::<u64>().unwrap(),
                f[4].parse::<u64>().unwrap(),
                f[6].parse::<u64>().unwrap(),
            ));
        }
    }
    let (stream, nbytes) = header.expect("fixture header");
    assert_eq!(frames.len(), HEADERS.len());

    let mut side = SideModel::new();
    let mut zc = ZcState::new(0, 0, 0);
    let mut free_bytes = 0;
    let mut rc = Rc::encoder();
    for (i, &h) in HEADERS.iter().enumerate() {
        let mut f = fill_frame(h, i as u32 + 1);
        assert_eq!(fnv_side(&f), frames[i].0, "frame {i} input");
        side_model_code(&mut f, &mut rc, &mut zc, &mut side, &mut free_bytes);
        assert_eq!(fnv_side(&f), frames[i].1, "frame {i} encoded");
    }
    rc.finish();
    let bytes = rc.into_bytes();
    assert_eq!(fnv_bytes(&bytes) as u32, stream as u32, "stream");
    assert_eq!(bytes.len(), nbytes, "stream length");

    let mut side = SideModel::new();
    let mut zc = ZcState::new(0, 0, 0);
    let mut free_bytes = 0;
    let mut rc = Rc::decoder(&bytes);
    for (i, &_) in HEADERS.iter().enumerate() {
        let mut f = Mp3Frame::default();
        side_model_code(&mut f, &mut rc, &mut zc, &mut side, &mut free_bytes);
        assert_eq!(fnv_side(&f), frames[i].2, "frame {i} decoded");
    }
}
