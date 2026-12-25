// SPDX-License-Identifier: GPL-3.0-only

//! Logistic mixing helpers shared by the MP3 `z` models (`zc.h`).
//!
//! Only the small `acm` squashing table is needed: the coefficient model
//! mixes two or four counters with the same update rule as the C code.

use std::sync::OnceLock;

use crate::z::rc::{counter_update, Ctr, Rc};

/// Number of inputs in a `mixn` mixer.
pub const ZC_MIXN: usize = 4;
/// Bias used when updating the secondary counters.
pub const ZC_BIAS2: u32 = 16;
const MIX_LR: i32 = 6;

/// Squash a logit to a 12-bit probability (`acm_squash`).
pub fn acm_squash(d: i32) -> i32 {
    const SQT: [i32; 33] = [
        1, 2, 3, 6, 10, 16, 27, 45, 73, 120, 194, 310, 488, 747, 1101, 1546, 2047, 2549, 2994,
        3348, 3607, 3785, 3901, 3975, 4022, 4050, 4068, 4079, 4085, 4089, 4092, 4093, 4094,
    ];
    if d > 2047 {
        return 4095;
    }
    if d < -2047 {
        return 1;
    }
    let w = d & 127;
    let i = ((d >> 7) + 16) as usize;
    ((SQT[i] * (128 - w) + SQT[i + 1] * w + 64) >> 7).clamp(1, 4095)
}

fn acm_str_table() -> &'static [i16; 4096] {
    static T: OnceLock<[i16; 4096]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0i16; 4096];
        let mut pi = 0usize;
        for x in -2047..=2047 {
            let v = (acm_squash(x) as usize).min(4095);
            for slot in t.iter_mut().take(v + 1).skip(pi) {
                *slot = x as i16;
            }
            pi = v + 1;
        }
        for slot in t.iter_mut().skip(pi.min(4096)) {
            *slot = 2047;
        }
        t
    })
}

fn stretch(p: u32) -> i32 {
    acm_str_table()[((0x8000u32 - p) >> 3) as usize] as i32
}

/// Two-input mixer (`mix2` in C).
#[derive(Debug, Clone, Copy, Default)]
pub struct Mix2 {
    /// Weights.
    pub w: [i32; 3],
}

/// Initialise every two-input mixer (`mix_init`).
pub fn mix_init(x: &mut [Mix2]) {
    for m in x {
        m.w = [65536, 0, 0];
    }
}

/// `ZC_MIXN`-input mixer (`mixn` in C).
#[derive(Debug, Clone, Copy, Default)]
pub struct MixN {
    /// Weights.
    pub w: [i32; ZC_MIXN + 2],
}

/// Initialise every four-input mixer (`mixn_init`).
pub fn mixn_init(x: &mut [MixN]) {
    for m in x {
        m.w = [0; ZC_MIXN + 2];
        m.w[0] = 65536;
    }
}

/// Mix one bit (`mix_code`).
pub fn mix_code(rc: &mut Rc<'_>, p0: u32, p2: u16, x: &mut Mix2, bit: bool) -> bool {
    let x0 = stretch(p0);
    let x1 = stretch(u32::from(p2));
    let dot = (((x.w[0] as i64 * x0 as i64) + (x.w[1] as i64 * x1 as i64) + (x.w[2] as i64 * 256))
        >> 16) as i32;
    let pm = acm_squash(dot.min(2047));
    let pc0 = 0x8000 - pm * 8;
    let bit = rc.rc_bit(pc0.clamp(1, 0x7fff) as u32, bit);
    let err = ((if bit { 4095 } else { 0 }) - pm) * MIX_LR;
    x.w[0] += (x0 * err) >> 14;
    x.w[1] += (x1 * err) >> 14;
    x.w[2] += (256 * err) >> 14;
    bit
}

/// Mix one bit with `ZC_MIXN` counters (`mixn_code`).
pub fn mixn_code(rc: &mut Rc<'_>, p0: u32, c: &[u16], nc: usize, x: &mut MixN, bit: bool) -> bool {
    let mut input = [0i32; ZC_MIXN + 2];
    input[0] = stretch(p0);
    for i in 0..nc {
        input[i + 1] = stretch(u32::from(c[i]));
    }
    input[nc + 1] = 256;
    let mut dot = 0i64;
    for i in 0..nc + 2 {
        dot += x.w[i] as i64 * input[i] as i64;
    }
    let pm = acm_squash(((dot >> 16) as i32).min(2047));
    let pc0 = 0x8000 - pm * 8;
    let bit = rc.rc_bit(pc0.clamp(1, 0x7fff) as u32, bit);
    let err = ((if bit { 4095 } else { 0 }) - pm) * MIX_LR;
    for i in 0..nc + 2 {
        x.w[i] += (input[i] * err) >> 14;
    }
    bit
}

fn tree_forced_bit(prefix: u32, i: i32, lo: i32, hi: i32) -> i32 {
    let half = 1u32 << i;
    if (prefix as i32 + half as i32 - 1) <= lo {
        1
    } else if (prefix as i32 + half as i32) >= hi {
        0
    } else {
        -1
    }
}

/// Bounded bit tree with a secondary mixer (`tree_mix` in `zc.h`).
#[allow(clippy::too_many_arguments)]
pub fn tree_mix(
    rc: &mut Rc<'_>,
    nodes: &mut [Ctr],
    c2: &mut [Ctr],
    x: &mut Mix2,
    nbits: i32,
    val: u32,
    hi: i32,
    rates: &[u16],
    bias: u32,
    rates2: &[u16],
) -> u32 {
    let mut v = 0u32;
    for i in (0..nbits).rev() {
        let mut bit = tree_forced_bit(v, i, -1, hi);
        if bit < 0 {
            let node = ((v + (1u32 << nbits)) >> (i + 1)) as usize;
            bit = i32::from(mix_code(
                rc,
                u32::from(nodes[node].p),
                c2[node].p,
                x,
                (val >> i) & 1 != 0,
            ));
            counter_update(&mut nodes[node], bit != 0, rates, bias);
            counter_update(&mut c2[node], bit != 0, rates2, ZC_BIAS2);
        }
        v |= (bit as u32) << i;
    }
    v
}
