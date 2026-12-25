// SPDX-License-Identifier: GPL-3.0-only

//! The MP3 walker state machine (`mw` in `src/mp3/mp3.c`).

#![allow(clippy::needless_range_loop)]

use crate::header::Header;
use crate::scan::{lay_place, Lay};
use crate::walk::tables::{tables, QTREE};
use crate::z::tables::{
    MP3_HUFF_DIMS, MP3_LSF_NR, MP3_SCFSI_BAND, MP3_SHORT_ROW, MP3_SHORT_WIDTH, MP3_SLEN1, MP3_SLEN2,
};

pub(crate) const MP_PAD: usize = 8;
pub(crate) const F_N: usize = 17;

pub(crate) const F_MDB: usize = 0;
pub(crate) const F_PRIV: usize = 1;
pub(crate) const F_SCFSI: usize = 2;
pub(crate) const F_P23: usize = 3;
pub(crate) const F_BV: usize = 4;
pub(crate) const F_GG: usize = 5;
pub(crate) const F_SC: usize = 6;
pub(crate) const F_WS: usize = 7;
pub(crate) const F_BT: usize = 8;
pub(crate) const F_MIX: usize = 9;
pub(crate) const F_TS: usize = 10;
pub(crate) const F_SBG: usize = 11;
pub(crate) const F_R0: usize = 12;
pub(crate) const F_R1: usize = 13;
pub(crate) const F_PRE: usize = 14;
pub(crate) const F_SCS: usize = 15;
pub(crate) const F_C1T: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Raw,
    Head,
    Side,
    Crc,
    Gap,
    Main,
    Tail,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ms {
    Scf,
    Hcode,
    LinX,
    SignX,
    LinY,
    SignY,
    C1Code,
    C1Sign,
    Extra,
    Pad,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SField {
    pub(crate) id: u8,
    pub(crate) gr: u8,
    pub(crate) ch: u8,
    pub(crate) sub: u8,
    pub(crate) bits: u8,
}

#[derive(Clone, Copy, Default)]
struct ScField {
    entry: u8,
    bits: u8,
}

const LONGW: [[u8; 22]; 6] = [
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36,
    ],
    [
        12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2,
    ],
];
const LONGR: [usize; 9] = [0, 1, 2, 3, 4, 3, 3, 3, 5];

pub(crate) const SIDEA: [u8; F_N] = [2, 32, 2, 2, 2, 2, 16, 2, 4, 2, 32, 8, 16, 8, 2, 2, 2];

pub(crate) struct Mw {
    pub(crate) state: State,
    pub(crate) left: i64,
    pub(crate) acc: u32,
    pub(crate) nb: i32,
    pub(crate) last4: u32,
    pub(crate) nfr: u32,
    pub(crate) fidx: u32,
    pub(crate) freeb: u32,
    pub(crate) head: [u8; 4],
    pub(crate) ph: [u8; 4],
    pub(crate) hn: usize,
    pub(crate) mainbytes: i64,
    pub(crate) hdr: Header,
    pub(crate) lay: Lay,
    pub(crate) side: [u8; 32],
    pub(crate) sn: usize,
    pub(crate) crc: u32,
    pub(crate) cbit: i32,
    pub(crate) fl: [SField; 96],
    pub(crate) nf: usize,
    pub(crate) fi: usize,
    pub(crate) fbit: i32,
    pub(crate) fval: u32,
    pub(crate) val: [[[[i16; 4]; F_N]; 2]; 2],
    pub(crate) pval: [[[[i16; 4]; F_N]; 2]; 2],
    pub(crate) ms: Ms,
    pub(crate) ngc: i32,
    pub(crate) gc: i32,
    pub(crate) gr: usize,
    pub(crate) ch: usize,
    pub(crate) gleft: i64,
    sf: [ScField; 48],
    pub(crate) nsf: usize,
    pub(crate) sfi: usize,
    pub(crate) sfbit: i32,
    pub(crate) sfval: i32,
    pub(crate) k: usize,
    pub(crate) tbl: usize,
    pub(crate) lin: i32,
    pub(crate) node: usize,
    pub(crate) depth: i32,
    pub(crate) x: i32,
    pub(crate) yv: i32,
    pub(crate) linleft: i32,
    pub(crate) linval: i32,
    pub(crate) c1tbl: i32,
    pub(crate) c1q: i32,
    pub(crate) c1idx: usize,
    pub(crate) tree_idx: usize,
    pub(crate) bigend: usize,
    pub(crate) r1: usize,
    pub(crate) r2: usize,
    pub(crate) curb: [i16; 576 + 2 * MP_PAD],
    pub(crate) lastb: [[i16; 576 + 2 * MP_PAD]; 2],
    pub(crate) scf: [[u8; 40]; 2],
    pub(crate) lscf: [[u8; 40]; 2],
    pub(crate) nent: usize,
    pub(crate) ewidth: [u8; 48],
}

impl Default for Mw {
    fn default() -> Self {
        Self::new()
    }
}

impl Mw {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Raw,
            left: 1 << 62,
            acc: 0,
            nb: 0,
            last4: 0,
            nfr: 0,
            fidx: 0,
            freeb: 0,
            head: [0; 4],
            ph: [0; 4],
            hn: 0,
            mainbytes: 0,
            hdr: Header::parse(0xfffb_90c4, 0).unwrap_or(Header {
                lsf: false,
                m25: false,
                crc: false,
                bri: 0,
                sri: 0,
                pad: 0,
                mode: 0,
                mext: 0,
                nch: 2,
                sbytes: 32,
                hbytes: 36,
                fbytes: 1441,
            }),
            lay: Lay { pay: 0, end: 0 },
            side: [0; 32],
            sn: 0,
            crc: 0,
            cbit: 0,
            fl: [SField::default(); 96],
            nf: 0,
            fi: 0,
            fbit: 0,
            fval: 0,
            val: [[[[0; 4]; F_N]; 2]; 2],
            pval: [[[[0; 4]; F_N]; 2]; 2],
            ms: Ms::Pad,
            ngc: 0,
            gc: 0,
            gr: 0,
            ch: 0,
            gleft: 0,
            sf: [ScField::default(); 48],
            nsf: 0,
            sfi: 0,
            sfbit: 0,
            sfval: 0,
            k: 0,
            tbl: 0,
            lin: 0,
            node: 0,
            depth: 0,
            x: 0,
            yv: 0,
            linleft: 0,
            linval: 0,
            c1tbl: 0,
            c1q: 0,
            c1idx: 0,
            tree_idx: 0,
            bigend: 0,
            r1: 0,
            r2: 0,
            curb: [0; 576 + 2 * MP_PAD],
            lastb: [[0; 576 + 2 * MP_PAD]; 2],
            scf: [[0; 40]; 2],
            lscf: [[0; 40]; 2],
            nent: 0,
            ewidth: [0; 48],
        }
    }

    #[inline]
    pub(crate) fn cur_mut(&mut self) -> &mut [i16] {
        &mut self.curb[MP_PAD..]
    }

    #[inline]
    pub(crate) fn sf_entry(&self, i: usize) -> u8 {
        self.sf[i].entry
    }

    #[inline]
    pub(crate) fn sf_bits(&self, i: usize) -> u8 {
        self.sf[i].bits
    }

    #[inline]
    pub(crate) fn cur_at(&self, i: isize) -> i16 {
        self.curb[(MP_PAD as isize + i) as usize]
    }

    #[inline]
    pub(crate) fn last_at(&self, ch: usize, i: isize) -> i16 {
        self.lastb[ch][(MP_PAD as isize + i) as usize]
    }

    #[inline]
    pub(crate) fn v(&self, f: usize) -> i32 {
        i32::from(self.val[self.gr][self.ch][f][0])
    }

    pub(crate) fn push(&mut self, id: usize, g: usize, c: usize, sub: usize, bits: usize) {
        let f = &mut self.fl[self.nf];
        f.id = id as u8;
        f.gr = g as u8;
        f.ch = c as u8;
        f.sub = sub as u8;
        f.bits = bits as u8;
        self.nf += 1;
    }

    pub(crate) fn start_side(&mut self) {
        let nch = self.hdr.nch as usize;
        let lsf = self.hdr.lsf;
        let _ = tables();
        self.nf = 0;
        self.push(F_MDB, 0, 0, 0, if lsf { 8 } else { 9 });
        self.push(
            F_PRIV,
            0,
            0,
            0,
            if lsf {
                nch
            } else if nch == 1 {
                5
            } else {
                3
            },
        );
        if !lsf {
            for i in 0..nch {
                for j in 0..4 {
                    self.push(F_SCFSI, 0, i, j, 1);
                }
            }
        }
        for i in 0..if lsf { 1 } else { 2 } {
            for j in 0..nch {
                self.push(F_P23, i, j, 0, 12);
                self.push(F_BV, i, j, 0, 9);
                self.push(F_GG, i, j, 0, 8);
                self.push(F_SC, i, j, 0, if lsf { 9 } else { 4 });
                self.push(F_WS, i, j, 0, 1);
                if !lsf {
                    self.push(F_PRE, i, j, 0, 1);
                }
                self.push(F_SCS, i, j, 0, 1);
                self.push(F_C1T, i, j, 0, 1);
            }
        }
        self.val = [[[[0; 4]; F_N]; 2]; 2];
        self.fi = 0;
        self.fbit = 0;
        self.fval = 0;
        self.sn = 0;
    }

    pub(crate) fn side_bit(&mut self, bit: i32) {
        if self.fi >= self.nf {
            return;
        }
        self.fval = (self.fval << 1) | bit as u32;
        self.fbit += 1;
        if self.fbit < i32::from(self.fl[self.fi].bits) {
            return;
        }
        let f = self.fl[self.fi];
        self.val[f.gr as usize][f.ch as usize][f.id as usize][f.sub as usize] = self.fval as i16;
        if f.id as usize == F_WS {
            let mut br: [SField; 8] = [SField::default(); 8];
            let mut n = 0usize;
            let mut add = |id, sub, bits| {
                br[n] = SField {
                    id,
                    gr: f.gr,
                    ch: f.ch,
                    sub,
                    bits,
                };
                n += 1;
            };
            if self.fval != 0 {
                add(F_BT as u8, 0, 2);
                add(F_MIX as u8, 0, 1);
                add(F_TS as u8, 0, 5);
                add(F_TS as u8, 1, 5);
                add(F_SBG as u8, 0, 3);
                add(F_SBG as u8, 1, 3);
                add(F_SBG as u8, 2, 3);
            } else {
                add(F_TS as u8, 0, 5);
                add(F_TS as u8, 1, 5);
                add(F_TS as u8, 2, 5);
                add(F_R0 as u8, 0, 4);
                add(F_R1 as u8, 0, 3);
            }
            self.fl.copy_within(self.fi + 1..self.nf, self.fi + 1 + n);
            self.fl[self.fi + 1..self.fi + 1 + n].copy_from_slice(&br[..n]);
            self.nf += n;
        }
        self.fi += 1;
        self.fbit = 0;
        self.fval = 0;
    }

    pub(crate) fn build_entries(&mut self) {
        let ri = self.hdr.rate_class() as usize;
        let ws = self.v(F_WS) != 0;
        let sh = ws && self.v(F_BT) == 2;
        let mixed = sh && self.v(F_MIX) != 0;
        self.nent = 0;
        if !sh {
            for i in 0..22 {
                self.ewidth[self.nent] = LONGW[LONGR[ri]][i];
                self.nent += 1;
            }
        } else {
            let mut first = 0;
            if mixed {
                let nl = if self.hdr.lsf { 6 } else { 8 };
                for i in 0..nl {
                    self.ewidth[self.nent] = LONGW[LONGR[ri]][i];
                    self.nent += 1;
                }
                first = 3;
            }
            for i in first..13 {
                for _ in 0..3 {
                    self.ewidth[self.nent] = MP3_SHORT_WIDTH[MP3_SHORT_ROW[ri] as usize][i];
                    self.nent += 1;
                }
            }
        }
        self.bigend = std::cmp::min(self.v(F_BV) as usize * 2, 576);
        let sumf = |w: &Mw, n: usize| -> usize {
            let mut s = 0usize;
            for q in 0..n.min(w.nent) {
                s += w.ewidth[q] as usize;
            }
            s.min(576)
        };
        if ws {
            self.r1 = sumf(self, if sh && !mixed { 9 } else { 8 });
            self.r2 = 576;
        } else {
            self.r1 = sumf(self, self.v(F_R0) as usize + 1);
            self.r2 = sumf(self, (self.v(F_R0) + self.v(F_R1) + 2) as usize);
        }
    }

    pub(crate) fn build_scf(&mut self) {
        let sc = self.v(F_SC) as usize;
        let sh = self.v(F_WS) != 0 && self.v(F_BT) == 2;
        let mixed = sh && self.v(F_MIX) != 0;
        let ch = self.ch;
        self.nsf = 0;
        self.scf[ch] = [0; 40];
        let mut e = 0usize;
        let add = |sf: &mut [ScField; 48], nsf: &mut usize, entry: usize, bits: usize| {
            sf[*nsf].entry = entry as u8;
            sf[*nsf].bits = bits as u8;
            *nsf += 1;
        };
        if !self.hdr.lsf {
            let s1 = MP3_SLEN1[sc] as usize;
            let s2 = MP3_SLEN2[sc] as usize;
            if sh {
                if mixed {
                    for _ in 0..8 {
                        add(&mut self.sf, &mut self.nsf, e, s1);
                        e += 1;
                    }
                    for i in 3..12 {
                        for _ in 0..3 {
                            add(&mut self.sf, &mut self.nsf, e, if i < 6 { s1 } else { s2 });
                            e += 1;
                        }
                    }
                } else {
                    for i in 0..12 {
                        for _ in 0..3 {
                            add(&mut self.sf, &mut self.nsf, e, if i < 6 { s1 } else { s2 });
                            e += 1;
                        }
                    }
                }
            } else {
                for j in 0..4usize {
                    let copy = self.gr == 1 && self.val[0][ch][F_SCFSI][j] != 0;
                    for b in MP3_SCFSI_BAND[j] as usize..MP3_SCFSI_BAND[j + 1] as usize {
                        if copy {
                            self.scf[ch][b] = self.lscf[ch][b];
                        } else {
                            add(&mut self.sf, &mut self.nsf, b, if j < 2 { s1 } else { s2 });
                        }
                    }
                }
            }
        } else {
            let mut sl = [0i32; 4];
            let bi = if sh {
                if mixed {
                    2
                } else {
                    1
                }
            } else {
                0
            };
            let is = self.hdr.mode == 1 && (self.hdr.mext & 1) != 0 && ch == 1;
            let t;
            if !is {
                if sc < 400 {
                    sl[0] = ((sc >> 4) / 5) as i32;
                    sl[1] = ((sc >> 4) % 5) as i32;
                    sl[2] = ((sc & 15) >> 2) as i32;
                    sl[3] = (sc & 3) as i32;
                    t = 0;
                } else if sc < 500 {
                    let s = sc - 400;
                    sl[0] = ((s >> 2) / 5) as i32;
                    sl[1] = ((s >> 2) % 5) as i32;
                    sl[2] = (s & 3) as i32;
                    t = 1;
                } else {
                    let s = sc - 500;
                    sl[0] = (s / 3) as i32;
                    sl[1] = (s % 3) as i32;
                    t = 2;
                }
            } else {
                let s0 = sc >> 1;
                if s0 < 180 {
                    sl[0] = (s0 / 36) as i32;
                    sl[1] = ((s0 % 36) / 6) as i32;
                    sl[2] = ((s0 % 36) % 6) as i32;
                    t = 3;
                } else if s0 < 244 {
                    let s = s0 - 180;
                    sl[0] = ((s & 63) >> 4) as i32;
                    sl[1] = ((s & 15) >> 2) as i32;
                    sl[2] = (s & 3) as i32;
                    t = 4;
                } else {
                    let s = s0 - 244;
                    sl[0] = (s / 3) as i32;
                    sl[1] = (s % 3) as i32;
                    t = 5;
                }
            }
            for i in 0..4 {
                let n = MP3_LSF_NR[bi * 24 + t * 4 + i] as usize;
                for _ in 0..n {
                    if e < 40 {
                        add(&mut self.sf, &mut self.nsf, e, sl[i] as usize);
                        e += 1;
                    }
                }
            }
        }
        self.sfi = 0;
    }

    pub(crate) fn finish_vals(&mut self) {
        self.lastb[self.ch] = self.curb;
        self.lscf[self.ch] = self.scf[self.ch];
    }

    pub(crate) fn enter_c1(&mut self) {
        if self.k >= 576 {
            self.ms = Ms::Extra;
            return;
        }
        self.c1tbl = self.v(F_C1T);
        self.node = 0;
        self.depth = 0;
        self.c1q = 0;
        self.ms = Ms::C1Code;
    }

    pub(crate) fn enter_big(&mut self) {
        while self.k < self.bigend {
            let t = self.val[self.gr][self.ch][F_TS][if self.k < self.r1 {
                0
            } else if self.k < self.r2 {
                1
            } else {
                2
            }] as usize;
            let tr = tables().tree_of[t];
            if tr < 0 {
                let k = self.k;
                let cur = self.cur_mut();
                cur[k] = 0;
                cur[k + 1] = 0;
                self.k += 2;
                continue;
            }
            self.tbl = t;
            self.tree_idx = tr as usize;
            self.lin = MP3_HUFF_DIMS[t][2] as i32;
            self.node = 0;
            self.depth = 0;
            self.ms = Ms::Hcode;
            return;
        }
        self.enter_c1();
    }

    fn next_scf(&mut self) {
        while self.sfi < self.nsf && self.sf[self.sfi].bits == 0 {
            let entry = self.sf[self.sfi].entry as usize;
            self.scf[self.ch][entry] = 0;
            self.sfi += 1;
        }
        if self.sfi < self.nsf {
            self.ms = Ms::Scf;
            self.sfbit = 0;
            self.sfval = 0;
            return;
        }
        self.k = 0;
        self.enter_big();
    }

    pub(crate) fn start_gc(&mut self) {
        while self.gc < self.ngc {
            self.gr = self.gc as usize / self.hdr.nch as usize;
            self.ch = self.gc as usize % self.hdr.nch as usize;
            self.gleft = self.v(F_P23) as i64;
            self.curb = [0; 576 + 2 * MP_PAD];
            self.build_entries();
            self.build_scf();
            if self.gleft > 0 {
                self.next_scf();
                return;
            }
            self.finish_vals();
            self.gc += 1;
        }
        self.ms = Ms::Pad;
    }

    fn after_y(&mut self) {
        if self.yv != 0 {
            self.ms = Ms::SignY;
        } else {
            self.pair_done();
        }
    }

    fn start_y(&mut self) {
        if self.lin != 0 && self.yv == 15 {
            self.ms = Ms::LinY;
            self.linleft = self.lin;
            self.linval = 0;
        } else {
            self.after_y();
        }
    }

    fn after_x(&mut self) {
        if self.x != 0 {
            self.ms = Ms::SignX;
        } else {
            self.start_y();
        }
    }

    fn pair_done(&mut self) {
        let x = self.x as i16;
        let y = self.yv as i16;
        let k = self.k;
        self.cur_mut()[k] = x;
        self.cur_mut()[k + 1] = y;
        self.k += 2;
        self.enter_big();
    }

    fn next_c1sign(&mut self) {
        while self.c1idx < 4 && (self.c1q >> (3 - self.c1idx)) & 1 == 0 {
            self.c1idx += 1;
        }
        if self.c1idx < 4 && self.k + self.c1idx < 576 {
            self.ms = Ms::C1Sign;
            return;
        }
        self.k += 4;
        self.enter_c1();
    }

    pub(crate) fn main_bit(&mut self, bit: i32) {
        if self.ms == Ms::Pad {
            return;
        }
        self.gleft -= 1;
        match self.ms {
            Ms::Scf => {
                self.sfval = (self.sfval << 1) | bit;
                self.sfbit += 1;
                if self.sfbit == i32::from(self.sf[self.sfi].bits) {
                    let entry = self.sf[self.sfi].entry as usize;
                    self.scf[self.ch][entry] = self.sfval as u8;
                    self.sfi += 1;
                    self.next_scf();
                }
            }
            Ms::Hcode => {
                let nx = tables().tree[self.tree_idx][2 * self.node + bit as usize];
                self.depth += 1;
                if nx > 0 {
                    self.node = nx as usize;
                } else if nx < 0 {
                    let sym = -nx as i32 - 1;
                    self.x = sym >> 4;
                    self.yv = sym & 15;
                    if self.lin != 0 && self.x == 15 {
                        self.ms = Ms::LinX;
                        self.linleft = self.lin;
                        self.linval = 0;
                    } else {
                        self.after_x();
                    }
                } else {
                    self.ms = Ms::Extra;
                }
            }
            Ms::LinX => {
                self.linval = (self.linval << 1) | bit;
                self.linleft -= 1;
                if self.linleft == 0 {
                    self.x += self.linval;
                    self.after_x();
                }
            }
            Ms::SignX => {
                if bit != 0 {
                    self.x = -self.x;
                }
                self.start_y();
            }
            Ms::LinY => {
                self.linval = (self.linval << 1) | bit;
                self.linleft -= 1;
                if self.linleft == 0 {
                    self.yv += self.linval;
                    self.after_y();
                }
            }
            Ms::SignY => {
                if bit != 0 {
                    self.yv = -self.yv;
                }
                self.pair_done();
            }
            Ms::C1Code => {
                self.depth += 1;
                if self.c1tbl == 0 {
                    let nx = tables().tree[QTREE][2 * self.node + bit as usize];
                    if nx > 0 {
                        self.node = nx as usize;
                    } else {
                        self.c1q = if nx < 0 { -nx as i32 - 1 } else { 0 };
                        let k = self.k;
                        for i in 0..4 {
                            if k + i < 576 {
                                self.cur_mut()[k + i] = ((self.c1q >> (3 - i)) & 1) as i16;
                            }
                        }
                        self.c1idx = 0;
                        self.next_c1sign();
                    }
                } else {
                    self.c1q = (self.c1q << 1) | bit;
                    if self.depth >= 4 {
                        self.c1q = !self.c1q & 15;
                        let k = self.k;
                        for i in 0..4 {
                            if k + i < 576 {
                                self.cur_mut()[k + i] = ((self.c1q >> (3 - i)) & 1) as i16;
                            }
                        }
                        self.c1idx = 0;
                        self.next_c1sign();
                    }
                }
            }
            Ms::C1Sign => {
                if bit != 0 {
                    let k = self.k;
                    let idx = self.c1idx;
                    self.cur_mut()[k + idx] = -self.cur_mut()[k + idx];
                }
                self.c1idx += 1;
                self.next_c1sign();
            }
            _ => {}
        }
        if self.gleft <= 0 && self.ms != Ms::Pad {
            self.finish_vals();
            self.gc += 1;
            self.start_gc();
        }
    }

    fn end_frame(&mut self) {
        self.pval = self.val;
        self.ph = self.head;
        self.fidx += 1;
        if self.fidx < self.nfr {
            self.enter(State::Head, 32);
        } else {
            self.enter(State::Tail, 1 << 62);
        }
    }

    fn start_main(&mut self) {
        if self.mainbytes == 0 {
            self.end_frame();
            return;
        }
        self.enter(State::Main, 8 * self.mainbytes);
        self.gc = 0;
        self.start_gc();
    }

    fn crc16(&self) -> u32 {
        let mut c = crate::z::zreader::mp3_crc8(0xffff, u32::from(self.head[2]));
        c = crate::z::zreader::mp3_crc8(c, u32::from(self.head[3]));
        for i in 0..self.hdr.sbytes as usize {
            c = crate::z::zreader::mp3_crc8(c, u32::from(self.side[i]));
        }
        c
    }

    fn next_state(&mut self) {
        match self.state {
            State::Head => self.enter(State::Side, 8 * self.hdr.sbytes as i64),
            State::Side | State::Crc => {
                if self.state == State::Side && self.hdr.crc {
                    self.crc = self.crc16();
                    self.cbit = 0;
                    self.enter(State::Crc, 16);
                    return;
                }
                let mut bits = 0i32;
                for i in 0..if self.hdr.lsf { 1 } else { 2 } {
                    for j in 0..self.hdr.nch as usize {
                        bits += i32::from(self.val[i][j][F_P23][0]);
                    }
                }
                let prev = self.lay.end;
                let (s, l, _) = lay_place(
                    &mut self.lay,
                    &self.hdr,
                    self.val[0][0][F_MDB][0] as i32,
                    bits,
                );
                self.ngc = if self.hdr.lsf { 1 } else { 2 } * self.hdr.nch as i32;
                self.mainbytes = l;
                if s > prev {
                    self.enter(State::Gap, 8 * (s - prev));
                } else {
                    self.start_main();
                }
            }
            State::Gap => self.start_main(),
            State::Main => self.end_frame(),
            _ => self.left = 1 << 62,
        }
    }

    pub(crate) fn enter(&mut self, s: State, bits: i64) {
        self.state = s;
        self.left = bits;
        if s == State::Head {
            self.hn = 0;
        }
        if s == State::Side {
            self.start_side();
        }
    }

    pub(crate) fn segment(&mut self, sg: &crate::scan::FrameRun) {
        self.acc = 0;
        self.nb = 0;
        self.lay = Lay { pay: 0, end: 0 };
        self.nfr = sg.nfr;
        self.fidx = 0;
        self.freeb = sg.freeb;
        if sg.run != 0 && sg.nfr != 0 {
            self.enter(State::Head, 32);
        } else {
            self.enter(State::Raw, 1 << 62);
        }
    }

    fn byte(&mut self, c: u8) {
        self.last4 = (self.last4 << 8) | u32::from(c);
        if self.state == State::Head {
            self.head[self.hn] = c;
            self.hn += 1;
            if self.hn == 4 {
                match Header::parse(self.last4, self.freeb) {
                    Some(h) => {
                        self.hdr = h;
                    }
                    None => self.enter(State::Tail, 1 << 62),
                }
            }
        } else if self.state == State::Side && self.sn < 32 {
            self.side[self.sn] = c;
            self.sn += 1;
        }
    }

    fn slow(&mut self, bit: i32) {
        match self.state {
            State::Side => self.side_bit(bit),
            State::Main => self.main_bit(bit),
            State::Crc => self.cbit += 1,
            _ => {}
        }
    }

    pub(crate) fn consume(&mut self, bit: i32) {
        let mut fast = false;
        if self.state == State::Main && self.ms == Ms::Hcode && self.gleft > 1 {
            let nx = tables().tree[self.tree_idx][2 * self.node + bit as usize];
            if nx > 0 {
                self.node = nx as usize;
                self.depth += 1;
                self.gleft -= 1;
                fast = true;
            }
        }
        if !fast {
            self.slow(bit);
        }
        self.acc = (self.acc << 1) | bit as u32;
        self.left -= 1;
        self.nb += 1;
        if self.nb == 8 {
            let b = self.acc as u8;
            self.byte(b);
            self.acc = 0;
            self.nb = 0;
        }
        while self.left == 0 {
            self.next_state();
        }
    }
}
