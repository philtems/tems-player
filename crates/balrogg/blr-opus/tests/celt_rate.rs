// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the ported CELT bit allocator.
//!
//! `tools/celt-rate-vectors.c` drives the real `celt_rate.c` from a fixed
//! byte stream over 192 parameter combinations. The Rust allocator must
//! reproduce every output array from the same stream.

use blr_opus::celt::rate::compute_allocation;
use blr_opus::celt::CELT_MODE_48000_960_120;
use blr_opus::ec::EcCtx;

const VECTORS: &str = include_str!("fixtures/celt_rate.txt");

#[derive(Debug)]
struct Case {
    start: i32,
    c: i32,
    lm: i32,
    trim: i32,
    total: i32,
    coded: i32,
    balance: i32,
    intensity: i32,
    dual: i32,
    pulses: [i32; 21],
    ebits: [i32; 21],
    fine: [i32; 21],
}

fn parse() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        match f[0] {
            "case" => {
                if let Some(c) = cur.take() {
                    cases.push(c);
                }
                let mut c = Case {
                    start: 0,
                    c: 0,
                    lm: 0,
                    trim: 0,
                    total: 0,
                    coded: 0,
                    balance: 0,
                    intensity: 0,
                    dual: 0,
                    pulses: [0; 21],
                    ebits: [0; 21],
                    fine: [0; 21],
                };
                for field in &f[1..] {
                    let (k, v) = field.split_once('=').unwrap();
                    let v: i32 = v.parse().unwrap();
                    match k {
                        "start" => c.start = v,
                        "c" => c.c = v,
                        "lm" => c.lm = v,
                        "trim" => c.trim = v,
                        "total" => c.total = v,
                        _ => {}
                    }
                }
                cur = Some(c);
            }
            "result" => {
                let c = cur.as_mut().unwrap();
                for field in &f[1..] {
                    let (k, v) = field.split_once('=').unwrap();
                    let v: i32 = v.parse().unwrap();
                    match k {
                        "coded" => c.coded = v,
                        "balance" => c.balance = v,
                        "intensity" => c.intensity = v,
                        "dual" => c.dual = v,
                        _ => {}
                    }
                }
            }
            "pulses" | "ebits" | "fine" => {
                let c = cur.as_mut().unwrap();
                let vals: Vec<i32> = f[1..].iter().map(|x| x.parse().unwrap()).collect();
                assert_eq!(vals.len(), 21);
                let dst = match f[0] {
                    "pulses" => &mut c.pulses,
                    "ebits" => &mut c.ebits,
                    _ => &mut c.fine,
                };
                dst.copy_from_slice(&vals);
            }
            _ => {}
        }
    }
    if let Some(c) = cur {
        cases.push(c);
    }
    cases
}

#[test]
fn matches_c_allocation() {
    let cases = parse();
    assert_eq!(cases.len(), 192);
    let m = &CELT_MODE_48000_960_120;
    let buf: Vec<u8> = (0..256u32)
        .map(|i| (i.wrapping_mul(73).wrapping_add(17) & 0xFF) as u8)
        .collect();

    for case in cases {
        let mut offsets = [0i32; 21];
        let mut cap = [0i32; 21];
        for j in 0..21i32 {
            offsets[j as usize] = (j * 7 + case.start * 3 + case.c) % 9 - 4;
            cap[j as usize] = (j * 13 + case.lm * 5 + case.c * 7) % 500 + 50;
        }
        let mut d = EcCtx::new_decoder(buf.clone(), 256);
        let a = compute_allocation(
            m, case.start, 21, &offsets, &cap, case.trim, case.total, case.c, case.lm, &mut d,
        );
        let tag = format!("{:?}", case);
        assert_eq!(a.coded_bands, case.coded, "coded {tag}");
        assert_eq!(a.balance, case.balance, "balance {tag}");
        assert_eq!(a.intensity, case.intensity, "intensity {tag}");
        assert_eq!(a.dual_stereo, case.dual, "dual {tag}");
        assert_eq!(a.pulses, case.pulses, "pulses {tag}");
        assert_eq!(a.ebits, case.ebits, "ebits {tag}");
        assert_eq!(a.fine_priority, case.fine, "fine {tag}");
    }
}
