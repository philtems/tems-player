// SPDX-License-Identifier: GPL-3.0-only

//! Direct context-mixing walker coder (`mcod` in `src/mp3/mp3.c`).

#![allow(clippy::needless_range_loop)]

use blr_core::rc::{Decoder, Encoder};

use crate::scan::FrameRun;
use crate::walk::mw::Mw;
use crate::walk::tables::abs16;

const MP_TBITS: usize = 18;
const MP_LIMIT: usize = 255;

const K1: u64 = 0x9E37_79B9_7F4A_7C15;
const K2: u64 = 0xD6E8_FEB8_6659_FD93;

#[inline]
fn hm(h: u64, v: u64) -> u64 {
    h.wrapping_add(v).wrapping_add(1).wrapping_mul(K1)
}

#[inline]
fn hx(h: u64) -> u64 {
    let h = h ^ (h >> 31);
    let h = h.wrapping_mul(K2);
    h ^ (h >> 29)
}

fn code_bit_ctx(
    t: &mut [u32],
    recip: &[i32; MP_LIMIT + 1],
    w: &mut Mw,
    ctx: u64,
    bit_in: Option<i32>,
    enc: Option<&mut Encoder>,
    dec: Option<&mut Decoder<'_>>,
) -> i32 {
    let key = (hx(ctx) >> 20 & ((1u64 << MP_TBITS) - 1)) as usize;
    let v = t[key];
    let mut p0 = 65536i32 - (v >> 16) as i32;
    p0 = p0.clamp(32, 65504);
    let bit = if let Some(d) = dec {
        i32::from(d.decode_bit_raw(p0 as u32))
    } else {
        let b = bit_in.unwrap();
        enc.unwrap().encode_bit_raw(p0 as u32, b != 0);
        b
    };
    let n = (v & 1023) as usize;
    let mut p = (v >> 10) as i64;
    let target = if bit != 0 { (1i64 << 22) - 1 } else { 0 };
    p += ((target - p) * recip[n] as i64) >> 16;
    t[key] = ((p as u32) << 10) | std::cmp::min(n + 1, MP_LIMIT) as u32;
    w.consume(bit);
    bit
}

/// Direct context-mixing walker.
pub(crate) struct Mc {
    t: Vec<u32>,
    recip: [i32; MP_LIMIT + 1],
    pub(crate) wk: Mw,
}

impl Mc {
    pub(crate) fn new() -> Self {
        let mut recip = [0i32; MP_LIMIT + 1];
        for (i, r) in recip.iter_mut().enumerate() {
            *r = 2 * 65536 / (2 * i as i32 + 3);
        }
        Self {
            t: vec![1u32 << 31; 1 << MP_TBITS],
            recip,
            wk: Mw::new(),
        }
    }

    fn cx_bytes(&self, w: &Mw) -> u64 {
        let s = hm(w.state as u64, u64::from(w.acc | (1u32 << w.nb)));
        hm(
            if w.state == crate::walk::mw::State::Head {
                hm(hm(s, w.hn as u64), u64::from(w.ph[w.hn & 3]))
            } else {
                hm(s, u64::from(w.last4 & 0xFF))
            },
            0,
        )
    }

    fn cx_side(&self, w: &Mw) -> u64 {
        let f = &w.fl[std::cmp::min(w.fi, w.nf - 1)];
        let mut cp = hm(
            hm(hm(hm(20, f.id as u64), f.sub as u64), w.fbit as u64),
            w.fval as u64,
        );
        if w.fi >= w.nf {
            cp = hm(30, 0);
        }
        hm(
            if f.id as usize == crate::walk::mw::F_MDB {
                hm(cp, (w.lay.pay - w.lay.end) as u64)
            } else {
                hm(
                    cp,
                    w.pval[f.gr as usize][f.ch as usize][f.id as usize][f.sub as usize] as u64,
                )
            },
            40,
        )
    }

    fn cx_crc(&self, w: &Mw) -> u64 {
        hm(
            hm(
                hm(90, w.cbit as u64),
                u64::from(w.crc >> (15 - (w.cbit & 15)) & 1),
            ),
            0,
        )
    }

    fn cx_fast(&self, w: &Mw) -> u64 {
        use crate::walk::mw::{Ms, State};
        match w.state {
            State::Side => return self.cx_side(w),
            State::Crc => return self.cx_crc(w),
            State::Main => {}
            _ => return self.cx_bytes(w),
        }
        if w.ms == Ms::Scf {
            let en = w.sf_entry(w.sfi) as u64;
            return hm(
                hm(
                    hm(
                        hm(hm(40, w.sf_bits(w.sfi) as u64), w.sfbit as u64),
                        w.sfval as u64,
                    ),
                    u64::from(w.lscf[w.ch][en as usize]),
                ),
                en,
            );
        }
        let mut kk = w.k;
        let cp = match w.ms {
            Ms::Hcode => hm(60, ((w.tbl as u64) << 9) | w.node as u64),
            Ms::LinX => hm(
                61,
                ((w.lin as u64) << 8) | ((w.linleft as u64) << 4) | ((w.linval & 15) as u64),
            ),
            Ms::LinY => hm(
                62,
                ((w.lin as u64) << 8) | ((w.linleft as u64) << 4) | ((w.linval & 15) as u64),
            ),
            Ms::SignX => return hm(63, 0),
            Ms::SignY => return hm(64, 0),
            Ms::C1Code => hm(
                65,
                ((w.c1tbl as u64) << 9)
                    | if w.c1tbl != 0 {
                        (w.c1q as u64) | (16 << w.depth)
                    } else {
                        w.node as u64
                    },
            ),
            Ms::C1Sign => return hm(66, 0),
            _ => return hm(67, w.ms as u64),
        };
        if matches!(w.ms, Ms::LinY) {
            kk += 1;
        }
        kk = kk.min(575);
        let a = abs16(w.last_at(w.ch, kk as isize)).min(3);
        let l1 = abs16(w.cur_at(kk as isize - 1)).min(3);
        hm(cp, ((a << 2) | l1) as u64)
    }

    /// Encode one segment. `input` is the transformed run or raw bytes.
    pub(crate) fn encode_segment(&mut self, sg: &FrameRun, input: &[u8], enc: &mut Encoder) {
        self.wk.segment(sg);
        for i in 0..sg.len {
            for b in (0..8).rev() {
                let bit = ((input[i] >> b) & 1) as i32;
                let ctx = self.cx_fast(&self.wk);
                code_bit_ctx(
                    &mut self.t,
                    &self.recip,
                    &mut self.wk,
                    ctx,
                    Some(bit),
                    Some(enc),
                    None,
                );
            }
        }
    }

    /// Decode one segment into `out`.
    pub(crate) fn decode_segment(&mut self, sg: &FrameRun, out: &mut [u8], dec: &mut Decoder) {
        self.wk.segment(sg);
        for i in 0..sg.len {
            let mut c = 0u32;
            for _ in 0..8 {
                let ctx = self.cx_fast(&self.wk);
                let bit = code_bit_ctx(
                    &mut self.t,
                    &self.recip,
                    &mut self.wk,
                    ctx,
                    None,
                    None,
                    Some(dec),
                );
                c = (c << 1) | bit as u32;
            }
            out[i] = c as u8;
            if dec.spent() {
                return;
            }
        }
    }
}
