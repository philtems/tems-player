// SPDX-License-Identifier: GPL-3.0-only

//! Differential tests for the context mixer against `coder/cm.c`.

use blr_core::rc::{Decoder, Encoder};
use blr_vorbis::cm::Cm;

const W0: [[i16; 4]; 5] = [
    [28600, 3700, 3700, 0],
    [25200, 10000, 0, 0],
    [28000, 5600, 500, 0],
    [30500, 5000, 1400, 800],
    [31000, 2700, 0, 300],
];

fn make() -> Cm {
    let mut c = Cm::new(5, 10, 200, 7);
    c.prior(&W0, 9);
    c.second(8);
    c.apm(4, 2, false);
    c.hist2();
    c.set_dlim(100);
    c.h2b = 0x1234_5678;
    c.h2x = 0xabcd_ef01;
    c
}

fn next(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

fn bits() -> Vec<(usize, usize, u32, i32)> {
    let mut s = 0x9e37_79b9u32;
    let mut out = Vec::with_capacity(512);
    for _ in 0..512 {
        let st = (next(&mut s) % 5) as usize;
        let sel = (next(&mut s) % 200) as usize;
        let h = next(&mut s);
        let bit = (next(&mut s) & 1) as i32;
        out.push((st, sel, h, bit));
    }
    out
}

#[test]
fn matches_c_cm_vectors() {
    let text = include_str!("fixtures/vorbis_cm_vectors.txt");
    let line = text.lines().find(|l| l.starts_with("cm ")).unwrap();
    let mut it = line.split_whitespace();
    assert_eq!(it.next(), Some("cm"));
    let n: usize = it.next().unwrap().parse().unwrap();
    let hex = it.next().unwrap();
    let expected: Vec<u8> = (0..n)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();

    let seq = bits();
    let mut c = make();
    let mut p = 0x8000u32;
    let mut dq = 0x8000u32;
    let mut enc = Encoder::new();
    for (i, &(st, sel, h, bit)) in seq.iter().enumerate() {
        if i % 3 != 0 {
            c.bit(st, sel, h, &mut p, bit, Some(&mut enc), None, Some(&mut dq));
        } else {
            c.plain(st, sel, h, &mut p, bit, Some(&mut enc), None);
        }
    }
    assert_eq!(enc.finish(), expected);

    let mut c = make();
    let mut p = 0x8000u32;
    let mut dq = 0x8000u32;
    let mut dec = Decoder::new(&expected);
    for (i, &(st, sel, h, bit)) in seq.iter().enumerate() {
        let got = if i % 3 != 0 {
            c.bit(st, sel, h, &mut p, 0, None, Some(&mut dec), Some(&mut dq))
        } else {
            c.plain(st, sel, h, &mut p, 0, None, Some(&mut dec))
        };
        assert_eq!(got, bit, "bit {i}");
    }
}
