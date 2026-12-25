// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks against the C `z` range-coder vectors.

use blr_mp3::z::rates;
use blr_mp3::z::rc::{code_bit, code_runbit, code_tree, counters_init, Ctr, Rc, RunBit};

const FIXTURE: &str = include_str!("fixtures/zrc_vectors.txt");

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
    h = fnv_byte(h, (v >> 8) as u8);
    fnv_byte(h, v as u8)
}

fn case_bits() -> Vec<u8> {
    let mut st = 1u32;
    let mut rc = Rc::encoder();
    for _ in 0..2048 {
        let p0 = ((rnd(&mut st) >> 7) & 0x7fff) | 1;
        let bit = ((rnd(&mut st) >> 15) & 1) != 0;
        rc.rc_bit(p0, bit);
    }
    rc.finish();
    rc.into_bytes()
}

fn case_ctr() -> (Vec<u8>, u64) {
    let mut st = 2u32;
    let mut c = [Ctr::default(); 8];
    counters_init(&mut c);
    let mut rc = Rc::encoder();
    for _ in 0..4096 {
        let k = ((rnd(&mut st) >> 8) & 7) as usize;
        let bit = ((rnd(&mut st) >> 15) & 1) != 0;
        code_bit(&mut rc, &mut c[k], bit, &rates::RATES_W150, 0x4000);
    }
    rc.finish();
    let bytes = rc.into_bytes();

    let mut rc = Rc::decoder(&bytes);
    let mut c = [Ctr::default(); 8];
    counters_init(&mut c);
    let mut h = 1_469_598_103_934_665_603u64;
    for _ in 0..4096 {
        let k = ((rnd(&mut st) >> 8) & 7) as usize;
        let bit = ((rnd(&mut st) >> 15) & 1) != 0;
        let got = code_bit(&mut rc, &mut c[k], bit, &rates::RATES_W150, 0x4000);
        h = fnv_byte(h, u8::from(got));
    }
    (bytes, h)
}

fn case_tree() -> (Vec<u8>, u64) {
    let mut st = 3u32;
    let mut nodes = [Ctr::default(); 256];
    counters_init(&mut nodes);
    let mut rc = Rc::encoder();
    for _ in 0..1024 {
        let val = rnd(&mut st) % 200;
        code_tree(
            &mut rc,
            &mut nodes,
            8,
            val,
            -1,
            200,
            &rates::RATES_W250,
            0x5a,
        );
    }
    rc.finish();
    let bytes = rc.into_bytes();

    let mut rc = Rc::decoder(&bytes);
    let mut nodes = [Ctr::default(); 256];
    counters_init(&mut nodes);
    let mut h = 1_469_598_103_934_665_603u64;
    for _ in 0..1024 {
        let val = rnd(&mut st) % 200;
        let got = code_tree(
            &mut rc,
            &mut nodes,
            8,
            val,
            -1,
            200,
            &rates::RATES_W250,
            0x5a,
        );
        h = fnv_byte(h, (got & 0xff) as u8);
    }
    (bytes, h)
}

fn case_runbit() -> (Vec<u8>, u64) {
    let mut st = 4u32;
    let mut r = RunBit::new();
    let mut rc = Rc::encoder();
    for _ in 0..2048 {
        let bit = (rnd(&mut st) >> 16) % 5 == 0;
        code_runbit(&mut rc, &mut r, bit, &rates::RATES_W100, 0x2000);
    }
    rc.finish();
    let bytes = rc.into_bytes();

    let mut rc = Rc::decoder(&bytes);
    let mut r = RunBit::new();
    let mut h = 1_469_598_103_934_665_603u64;
    for _ in 0..2048 {
        let bit = (rnd(&mut st) >> 16) % 5 == 0;
        let got = code_runbit(&mut rc, &mut r, bit, &rates::RATES_W100, 0x2000);
        h = fnv_byte(h, u8::from(got));
    }
    (bytes, h)
}

fn case_raw() -> (Vec<u8>, u64) {
    let mut st = 5u32;
    let mut rc = Rc::encoder();
    for _ in 0..1024 {
        let nb = (rnd(&mut st) % 16) as i32 + 1;
        let v = rnd(&mut st);
        rc.raw_bits(nb, v);
    }
    rc.finish();
    let bytes = rc.into_bytes();

    let mut rc = Rc::decoder(&bytes);
    let mut h = 1_469_598_103_934_665_603u64;
    for _ in 0..1024 {
        let nb = (rnd(&mut st) % 16) as i32 + 1;
        let v = rnd(&mut st);
        let got = rc.raw_bits(nb, v);
        h = fnv_byte(h, (got & 0xff) as u8);
    }
    (bytes, h)
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[test]
fn zrc_matches_c() {
    let mut cases: Vec<(&str, String)> = Vec::new();
    let mut decs: Vec<(&str, u64)> = Vec::new();
    for line in FIXTURE.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        match f[0] {
            "rate" => {
                let t = rates::by_name(f[1]).unwrap_or_else(|| panic!("unknown rate {}", f[1]));
                let mut h = 1_469_598_103_934_665_603u64;
                for &v in t {
                    h = fnv_u16(h, v);
                }
                assert_eq!(h, f[2].parse::<u64>().unwrap(), "rate {}", f[1]);
            }
            "case" => cases.push((f[1], f[2].to_string())),
            "dec" => decs.push((f[1], f[2].parse().unwrap())),
            other => panic!("unexpected fixture line: {other}"),
        }
    }

    assert_eq!(cases.len(), 5);
    assert_eq!(decs.len(), 4);

    let run = |name: &str| -> (Vec<u8>, u64) {
        match name {
            "bits" => (case_bits(), 0),
            "ctr" => case_ctr(),
            "tree" => case_tree(),
            "runbit" => case_runbit(),
            "raw" => case_raw(),
            _ => panic!("unknown case {name}"),
        }
    };

    for (name, want_hex) in &cases {
        let (bytes, h) = run(name);
        assert_eq!(&hex(&bytes), want_hex, "case {name}");
        if let Some(&(_, want)) = decs.iter().find(|(n, _)| n == name) {
            assert_eq!(h, want, "dec {name}");
        }
    }
}
