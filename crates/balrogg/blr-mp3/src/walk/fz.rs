// SPDX-License-Identifier: GPL-3.0-only

//! Symbolic walker coder (`fz` in `src/mp3/mp3.c`).

#![allow(clippy::needless_range_loop)]

use crate::header::Header;
use crate::scan::{lay_place, side_sum, FrameRun, Lay};
use crate::walk::mw::{Mw, F_C1T, F_MDB, F_N, F_P23, F_TS};
use crate::walk::tables::{tables, MP3_NTREE, QTREE, TPEEK};
use crate::z::tables::MP3_HUFF_DIMS;

const ZPAIR: usize = 0;
const ZQUAD: usize = ZPAIR + MP3_NTREE * 81;
const ZFLAG: usize = ZQUAD + 8;
const ZSCF: usize = ZFLAG + 1;
const ZSIDE: usize = ZSCF + 32;
const ZSMAL: usize = ZSIDE + F_N;
const ZHDR: usize = ZSMAL + F_N * 16;
const ZGAP: usize = ZHDR + 38;
const ZRAW: usize = ZGAP + 1;
const ZSGN: usize = ZRAW + 1;
const ZN: usize = ZSGN + 36;
const ZEOB: u32 = 16;
const RSB: u32 = 15;
const RST: u32 = 1 << RSB;
const RSL: u32 = 1 << 16;
const NLANE: usize = 4;
const ZEND: [usize; 3] = [32, 160, 576];
const RS_PRIOR: u32 = 15;
const RS_UNIT: u32 = 8;

fn be64(buf: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    for (i, slot) in b.iter_mut().enumerate() {
        if let Some(&v) = buf.get(at + i) {
            *slot = v;
        }
    }
    u64::from_be_bytes(b)
}

fn st64be(buf: &mut Vec<u8>, at: usize, v: u64) {
    if buf.len() < at + 8 {
        buf.resize(at + 8, 0);
    }
    buf[at..at + 8].copy_from_slice(&v.to_be_bytes());
}

fn bits_at(buf: &[u8], p: u64, n: u32) -> u32 {
    if n == 0 {
        0
    } else {
        let at = (p >> 3) as usize;
        let w = be64(buf, at) << (p & 7);
        (w >> (64 - n)) as u32
    }
}

fn put_bits(buf: &mut Vec<u8>, pos: &mut u64, n: u32, v: u64) {
    if n == 0 {
        return;
    }
    let at = (*pos >> 3) as usize;
    let cur = be64(buf, at);
    let shift = 64 - (*pos & 7) - n as u64;
    let mask = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    st64be(buf, at, cur | ((v & mask) << shift));
    *pos += n as u64;
}

fn put_side(buf: &mut Vec<u8>, p: u64, n: u32, v: u32) {
    if n == 0 {
        return;
    }
    let at = (p >> 3) as usize;
    let cur = be64(buf, at);
    let shift = 64 - (p & 7) - n as u64;
    let mask = (1u64 << n) - 1;
    st64be(buf, at, cur | ((u64::from(v) & mask) << shift));
}

fn read16(buf: &[u8], p: usize) -> u16 {
    let a = *buf.get(p).unwrap_or(&0);
    let b = *buf.get(p + 1).unwrap_or(&0);
    u16::from_le_bytes([a, b])
}

#[derive(Default)]
struct Rsx {
    cnt: Vec<u32>,
    c: Vec<u16>,
    lut: Vec<u8>,
    seen: u32,
    next: u32,
    tot: u32,
    sb: u32,
    n: u16,
    sh: u8,
    due: bool,
}

fn rs_ev(x: &Rsx, s: usize, l: u32) -> u32 {
    u32::from(x.c[s]) | (u32::from(x.c[s + 1] - x.c[s]) << 15) | (l << 30)
}

fn rs_count(x: &mut Rsx, s: usize, rbk: u32) -> bool {
    x.cnt[s] = x.cnt[s].wrapping_add(1 << RS_UNIT);
    x.seen += 1;
    if x.seen == x.next {
        x.next = if x.seen < rbk {
            x.seen * 2
        } else {
            x.seen + rbk
        };
        if !x.due {
            x.due = true;
            return true;
        }
    }
    false
}

pub(crate) struct Fz {
    mode: bool,
    sgn: bool,
    zmul: u32,
    rbk: u32,
    hv: u32,
    cx: Vec<Option<Rsx>>,
    ev: Vec<u32>,
    due: Vec<usize>,
    x: [u32; NLANE],
    rr: u32,
    cdata: Vec<u8>,
    p: usize,
    pe: usize,
    rb: Vec<u8>,
    rpos: u64,
    rbits: u64,
    out: Vec<u8>,
    outpos: u64,
    lines: [Vec<u8>; 3],
    signs: [Vec<u8>; 3],
    csg: usize,
    psg: [usize; 2],
    cb: usize,
    pmb: [usize; 2],
    src: Vec<u8>,
    pos: u64,
    gend: u64,
    sg: [u16; 580],
    sgs: [u8; 580],
    sgp: [u8; 512 + 144],
    itk: [u16; 580],
    itc: [u16; 580],
    itt: [u8; 580],
    itr: [u8; 580],
    its: [u8; 580],
    sv: [u8; 48],
    bad: bool,
    pub(crate) w: Mw,
}

impl Fz {
    pub(crate) fn new(dec: bool, n: u64, sgn: bool) -> Self {
        const TIER: [[u64; 3]; 5] = [
            [16384, 32, 13],
            [65536, 64, 13],
            [262144, 128, 13],
            [1048576, 512, 14],
            [0, 1024, 14],
        ];
        let mut t = 0usize;
        while t < 4 && n >= TIER[t][0] {
            t += 1;
        }
        Self {
            mode: dec,
            sgn,
            zmul: if n < 65536 { 0 } else { 27 },
            rbk: TIER[t][1] as u32,
            hv: TIER[t][2] as u32,
            cx: (0..ZN).map(|_| None).collect(),
            ev: Vec::new(),
            due: Vec::new(),
            x: [RSL; NLANE],
            rr: 0,
            cdata: Vec::new(),
            p: 0,
            pe: 0,
            rb: Vec::new(),
            rpos: 0,
            rbits: 0,
            out: Vec::new(),
            outpos: 0,
            lines: [vec![0; 584], vec![0; 584], vec![0; 584]],
            signs: [vec![0; 580], vec![0; 580], vec![0; 580]],
            csg: 0,
            psg: [1, 2],
            cb: 0,
            pmb: [1, 2],
            src: Vec::new(),
            pos: 0,
            gend: 0,
            sg: [0; 580],
            sgs: [0; 580],
            sgp: [0; 512 + 144],
            itk: [0; 580],
            itc: [0; 580],
            itt: [0; 580],
            itr: [0; 580],
            its: [0; 580],
            sv: [0; 48],
            bad: false,
            w: Mw::new(),
        }
    }

    /// Reset the per-chunk range-event and residual buffers.
    pub(crate) fn reset_chunk(&mut self) {
        self.ev.clear();
        self.rr = 0;
        self.rb.clear();
        self.rpos = 0;
        self.rbits = 0;
        self.x = [RSL; NLANE];
        self.cdata.clear();
        self.p = 0;
        self.pe = 0;
    }

    pub(crate) fn is_bad(&self) -> bool {
        self.bad
    }

    fn settle(&mut self) {
        let hv = self.hv;
        let dec = self.mode;
        while let Some(k) = self.due.pop() {
            let Some(x) = self.cx[k].as_mut() else {
                continue;
            };
            if !x.due {
                continue;
            }
            x.tot = x.tot.wrapping_add((x.seen - x.sb).wrapping_shl(RS_UNIT));
            x.sb = x.seen;
            if x.tot > (1u32 << (hv + RS_UNIT)) {
                x.tot = 0;
                for c in x.cnt.iter_mut() {
                    *c = (*c).div_ceil(2);
                    x.tot = x.tot.wrapping_add(*c);
                }
            }
            rs_build(x, dec);
            x.due = false;
        }
    }

    fn rs_setup(&mut self, k: usize) {
        let tb = tables();
        let n = if k < ZQUAD {
            let tr = (k - ZPAIR) / 81;
            let dim = std::cmp::max(
                MP3_HUFF_DIMS[crate::walk::tables::pair_table(tr)][0] as i32,
                1,
            );
            (dim * dim) as usize
        } else if k < ZFLAG {
            17
        } else if k == ZFLAG {
            2
        } else if k < ZSIDE {
            1usize << ((k - ZSCF) / 4 + 1)
        } else if k < ZSMAL {
            256
        } else if k < ZHDR {
            crate::walk::mw::SIDEA[(k - ZSMAL) / 16] as usize
        } else if k < ZSGN {
            256
        } else {
            2
        };
        let n = n.max(2);
        let mut lb = 2u32;
        if self.mode {
            while lb < 11 && (1usize << lb) < 4 * n {
                lb += 1;
            }
        }
        let sh = (RSB - lb) as u8;
        let mut x = Rsx {
            cnt: vec![0; n],
            c: vec![0; n + 1],
            lut: vec![0; 1usize << lb],
            seen: 0,
            next: 8,
            tot: 0,
            sb: 0,
            n: n as u16,
            sh,
            due: false,
        };
        rs_prior(&mut x, k, tb);
        rs_build(&mut x, self.mode);
        self.cx[k] = Some(x);
    }

    fn rs_put(&mut self, k: usize, s: u32, l: u32) {
        if self.cx[k].is_none() {
            self.rs_setup(k);
        }
        let ev = {
            let x = self.cx[k].as_ref().unwrap();
            rs_ev(x, s as usize, l)
        };
        self.ev.push(ev);
        let rbk = self.rbk;
        let due = {
            let x = self.cx[k].as_mut().unwrap();
            rs_count(x, s as usize, rbk)
        };
        if due {
            self.cx[k].as_mut().unwrap().due = true;
            self.due.push(k);
        }
    }

    fn rs_get(&mut self, k: usize) -> u32 {
        if self.cx[k].is_none() {
            self.rs_setup(k);
        }
        let lane = (self.rr & (NLANE as u32 - 1)) as usize;
        self.rr += 1;
        let x = self.cx[k].as_mut().unwrap();
        let mut st = self.x[lane];
        let s = rs_dec(x, &mut st, &self.cdata, &mut self.p, self.pe);
        self.x[lane] = st;
        let rbk = self.rbk;
        let due = rs_count(x, s as usize, rbk);
        if due {
            x.due = true;
            self.due.push(k);
        }
        s
    }

    fn sym(&mut self, k: usize, s: i32) -> i32 {
        let v = if self.mode {
            self.rs_get(k) as i32
        } else {
            let lane = self.rr & (NLANE as u32 - 1);
            self.rr += 1;
            self.rs_put(k, s as u32, lane);
            s
        };
        if !self.due.is_empty() {
            self.settle();
        }
        v
    }

    fn mput(&mut self, n: u32, v: u64) {
        put_bits(&mut self.out, &mut self.outpos, n, v);
    }

    fn rput(&mut self, n: u32, v: u32) {
        put_bits(&mut self.rb, &mut self.rpos, n, u64::from(v));
        self.rbits += u64::from(n);
    }

    fn rget(&mut self, n: u32) -> u32 {
        let v = bits_at(&self.rb, self.rpos, n);
        self.rpos += u64::from(n);
        self.rbits += u64::from(n);
        v
    }

    fn raw_enc(&mut self, n: u32) {
        if self.pos + u64::from(n) > self.gend {
            return;
        }
        let v = bits_at(&self.src, self.pos, n);
        self.rput(n, v);
        self.pos += u64::from(n);
    }

    fn raw_dec(&mut self, n: u32) {
        if self.pos + u64::from(n) > self.gend {
            return;
        }
        let v = self.rget(n);
        self.mput(n, u64::from(v));
        self.pos += u64::from(n);
    }

    fn raw_rest_enc(&mut self) {
        while self.pos < self.gend {
            let n = std::cmp::min(32, self.gend - self.pos) as u32;
            self.raw_enc(n);
        }
    }

    fn raw_rest_dec(&mut self) {
        while self.pos < self.gend {
            let n = std::cmp::min(32, self.gend - self.pos) as u32;
            self.raw_dec(n);
        }
    }

    fn bytes_enc(&mut self, data: &[u8], k: usize) {
        for (i, &b) in data.iter().enumerate() {
            self.sym(k, i32::from(b));
            if (i & 255) == 255 {
                self.settle();
            }
        }
        self.settle();
    }

    fn bytes_dec(&mut self, out: &mut [u8], k: usize) {
        for i in 0..out.len() {
            out[i] = self.sym(k, 0) as u8;
            if (i & 255) == 255 {
                self.settle();
            }
        }
        self.settle();
    }

    fn byte_enc(&mut self, v: u8, k: usize, prev: &mut u8) {
        self.sym(k, i32::from(v ^ *prev));
        *prev = v;
    }

    fn byte_dec(&mut self, k: usize, prev: &mut u8) -> u8 {
        let v = self.sym(k, 0) as u8 ^ *prev;
        *prev = v;
        v
    }
}

fn rs_prior(x: &mut Rsx, k: usize, tb: &crate::walk::tables::WalkTables) {
    let mut len: Option<&[u8]> = None;
    let mut ql = [0u8; 17];
    let mut s0 = 0usize;
    let mut c0 = 1u32;
    if k < ZQUAD {
        let tr = (k - ZPAIR) / 81;
        if crate::z::hufftab::HUFF_CODE[crate::walk::tables::pair_table(tr)].is_some() {
            len = Some(&tb.hlen[tr][..x.n as usize]);
        }
    } else if k < ZFLAG {
        if k - ZQUAD < 4 {
            for i in 0..16 {
                ql[i] = (tb.qkt[0][i] & 255) as u8;
            }
            ql[16] = 9;
            len = Some(&ql);
        }
    } else if k == ZFLAG {
        c0 = 16;
    } else if (ZSIDE..ZSMAL).contains(&k) {
        s0 = 128;
        c0 = 64;
    } else if (ZHDR..ZSGN).contains(&k) {
        c0 = if k < ZGAP { 64 } else { 8 };
    }
    x.tot = 0;
    for i in 0..x.n as usize {
        let c = if let Some(l) = len {
            if l[i] < RS_PRIOR as u8 {
                (1u32 << RS_PRIOR) >> l[i]
            } else {
                1
            }
        } else {
            (if i == s0 { c0 } else { 1 }) << RS_UNIT
        };
        x.cnt[i] = c;
        x.tot = x.tot.wrapping_add(c);
    }
}

fn rs_build(x: &mut Rsx, dec: bool) {
    let n = x.n as usize;
    let mut best = 0usize;
    let mut sum = 0u32;
    let mut bc = 0u32;
    let t = if x.tot != 0 { x.tot } else { 1 };
    let r = ((u64::from(RST - n as u32)) << 32) / u64::from(t);
    for i in 0..n {
        let f = 1 + ((u64::from(x.cnt[i]) * r) >> 32) as u32;
        x.c[i + 1] = f as u16;
        sum = sum.wrapping_add(f);
        if x.cnt[i] > bc {
            bc = x.cnt[i];
            best = i;
        }
    }
    x.c[best + 1] = x.c[best + 1].wrapping_add((RST.wrapping_sub(sum)) as u16);
    x.c[0] = 0;
    for i in 0..n {
        x.c[i + 1] = x.c[i + 1].wrapping_add(x.c[i]);
    }
    if dec {
        let mut b0 = 0usize;
        for i in 0..n {
            let b1 = ((u32::from(x.c[i + 1]) + (1u32 << x.sh) - 1) >> x.sh) as usize;
            while b0 < b1 {
                x.lut[b0] = i as u8;
                b0 += 1;
            }
        }
    }
}

fn rs_dec(x: &Rsx, st: &mut u32, data: &[u8], p: &mut usize, pe: usize) -> u32 {
    let y = *st;
    let v = y & (RST - 1);
    let mut s = x.lut[(v >> x.sh) as usize] as usize;
    while u32::from(x.c[s + 1]) <= v {
        s += 1;
    }
    let c = u32::from(x.c[s]);
    let mut yy = (u32::from(x.c[s + 1]) - c)
        .wrapping_mul(y >> RSB)
        .wrapping_add(v - c);
    if yy < RSL {
        let w = u32::from(read16(data, *p));
        yy = yy.wrapping_shl(16) | w;
        *p += 2;
        if *p > pe {
            *p = pe;
        }
    }
    *st = yy;
    s as u32
}

impl Fz {
    fn sgctx(&self, ch: usize, k: usize, big: u32) -> u16 {
        (ZSGN
            + ch * 18
            + big as usize * 9
            + self.signs[self.psg[ch]][k] as usize * 3
            + if ch != 0 {
                self.signs[self.psg[0]][k] as usize
            } else {
                0
            }) as u16
    }

    fn items(&mut self) -> (usize, usize) {
        let tb = tables();
        let (gr, ch, r1, r2, bigend) = (self.w.gr, self.w.ch, self.w.r1, self.w.r2, self.w.bigend);
        let ts = [
            self.w.val[gr][ch][F_TS][0] as usize,
            self.w.val[gr][ch][F_TS][1] as usize,
            self.w.val[gr][ch][F_TS][2] as usize,
        ];
        let (mut k, mut n) = (0usize, 0usize);
        for i in 0..3 {
            let end = std::cmp::min(
                if i == 0 {
                    r1
                } else if i == 1 {
                    r2
                } else {
                    576
                },
                bigend,
            );
            if k >= end {
                continue;
            }
            let t = ts[i];
            let tr = tb.tree_of[t];
            if tr < 0 {
                self.lines[self.cb][4 + k..4 + end].fill(0);
                k = end;
                continue;
            }
            for j in 0..3 {
                let lim = std::cmp::min(end, ZEND[j]);
                let c = (ZPAIR + tr as usize * 81 + j * self.zmul as usize) as u16;
                while k < lim {
                    self.itk[n] = k as u16;
                    self.itc[n] = c;
                    self.itt[n] = t as u8;
                    self.itr[n] = tr as u8;
                    n += 1;
                    k += 2;
                }
            }
        }
        (n, k)
    }

    fn lanes(&mut self, n: usize, pm: usize, dec: bool) {
        let nl = if n >= 16 {
            NLANE
        } else if n >= 8 {
            2
        } else {
            1
        };
        let mut ls = [0usize; NLANE + 1];
        for j in 0..=nl {
            ls[j] = j * n / nl;
        }
        {
            let mut copies = [(0usize, false); NLANE];
            for j in 1..nl {
                let k = self.itk[ls[j]] as usize;
                copies[j] = (k, self.itk[ls[j] - 1] as usize == k.wrapping_sub(2));
            }
            for j in 1..nl {
                let (k, copy) = copies[j];
                if copy {
                    self.lines[self.cb][4 + k - 1] = self.lines[pm][4 + k - 1];
                }
            }
        }
        if nl == NLANE {
            let mut s0 = self.x[0];
            let mut s1 = self.x[1];
            let mut s2 = self.x[2];
            let mut s3 = self.x[3];
            let a0 = ls[0];
            let a1 = ls[1];
            let a2 = ls[2];
            let a3 = ls[3];
            let full = n / NLANE;
            let mut st = 0;
            while st < full {
                self.item(a0 + st, 0, &mut s0, pm, dec);
                self.item(a1 + st, 1, &mut s1, pm, dec);
                self.item(a2 + st, 2, &mut s2, pm, dec);
                self.item(a3 + st, 3, &mut s3, pm, dec);
                if !self.due.is_empty() {
                    self.settle();
                }
                st += 1;
            }
            if a1 - a0 > full {
                self.item(a0 + full, 0, &mut s0, pm, dec);
            }
            if a2 - a1 > full {
                self.item(a1 + full, 1, &mut s1, pm, dec);
            }
            if a3 - a2 > full {
                self.item(a2 + full, 2, &mut s2, pm, dec);
            }
            if n - a3 > full {
                self.item(a3 + full, 3, &mut s3, pm, dec);
            }
            if !self.due.is_empty() {
                self.settle();
            }
            self.x[0] = s0;
            self.x[1] = s1;
            self.x[2] = s2;
            self.x[3] = s3;
        } else {
            let steps = n.div_ceil(nl);
            for st in 0..steps {
                for j in 0..nl {
                    let i = ls[j] + st;
                    if i < ls[j + 1] {
                        let mut sv = self.x[j];
                        self.item(i, j, &mut sv, pm, dec);
                        self.x[j] = sv;
                    }
                }
                if !self.due.is_empty() {
                    self.settle();
                }
            }
        }
    }

    fn item(&mut self, i: usize, j: usize, sv: &mut u32, pm: usize, dec: bool) {
        let tb = tables();
        let k = self.itk[i] as usize;
        let c = self.itc[i] as usize
            + self.lines[self.cb][4 + k - 1] as usize * 9
            + self.lines[pm][4 + k] as usize * 3
            + self.lines[pm][4 + k + 1] as usize;
        let s = self.code(c, i, j, sv, dec);
        let tr = self.itr[i] as usize;
        let xy = tb.hxc[tr][s as usize];
        let cb = &mut self.lines[self.cb];
        cb[4 + k] = xy >> 4;
        cb[4 + k + 1] = xy & 15;
    }

    fn code(&mut self, c: usize, i: usize, j: usize, sv: &mut u32, dec: bool) -> u32 {
        if self.cx[c].is_none() {
            self.rs_setup(c);
        }
        let s;
        if dec {
            s = rs_dec(
                self.cx[c].as_ref().unwrap(),
                sv,
                &self.cdata,
                &mut self.p,
                self.pe,
            );
            self.its[i] = s as u8;
        } else {
            s = u32::from(self.its[i]);
            let ev = rs_ev(self.cx[c].as_ref().unwrap(), s as usize, j as u32);
            self.ev.push(ev);
        }
        let rbk = self.rbk;
        let due = rs_count(self.cx[c].as_mut().unwrap(), s as usize, rbk);
        if due {
            self.cx[c].as_mut().unwrap().due = true;
            self.due.push(c);
        }
        s
    }

    fn pair_signs(&mut self, np: usize, ch: usize, dec: bool) -> usize {
        let tb = tables();
        let mut n = 0usize;
        for i in 0..np {
            let k = self.itk[i] as usize;
            let tr = tb.tree_of[self.itt[i] as usize] as usize;
            let xy = tb.hxy[tr][self.its[i] as usize];
            let x = xy >> 4;
            let y = xy & 15;
            self.sg[n] = self.sgctx(ch, k, u32::from(x > 1));
            if !dec {
                self.sgs[n] = self.sgp[i] >> 1;
            }
            n += usize::from(x != 0);
            self.sg[n] = self.sgctx(ch, k + 1, u32::from(y > 1));
            if !dec {
                self.sgs[n] = self.sgp[i] & 1;
            }
            n += usize::from(y != 0);
        }
        n
    }

    fn quad_signs(&mut self, np: usize, nq: usize, kq: usize, ch: usize, dec: bool) -> usize {
        let mut n = 0usize;
        for i in 0..nq {
            let q = self.its[i] as u32;
            let k = kq + 4 * i;
            let q = if k + 4 > 576 { q & 0xC } else { q };
            let nb = pop4(q);
            let sg = if dec { 0 } else { self.sgp[np + i] as u32 };
            let mut ns = 0u32;
            for j in 0..4 {
                let b = (q >> (3 - j)) & 1;
                self.sg[n] = self.sgctx(ch, k + j, 0);
                if !dec {
                    self.sgs[n] = ((sg >> (nb.wrapping_sub(1).wrapping_sub(ns) & 3)) & 1) as u8;
                }
                n += usize::from(b != 0);
                ns += b;
            }
        }
        n
    }

    fn signs(&mut self, n: usize, dec: bool) {
        let mut s = [self.x[0], self.x[1], self.x[2], self.x[3]];
        let mut i = 0usize;
        while i + NLANE <= n {
            self.sign(i, 0, &mut s[0], dec);
            self.sign(i + 1, 1, &mut s[1], dec);
            self.sign(i + 2, 2, &mut s[2], dec);
            self.sign(i + 3, 3, &mut s[3], dec);
            if !self.due.is_empty() {
                self.settle();
            }
            i += NLANE;
        }
        if i < n {
            self.sign(i, 0, &mut s[0], dec);
        }
        if i + 1 < n {
            self.sign(i + 1, 1, &mut s[1], dec);
        }
        if i + 2 < n {
            self.sign(i + 2, 2, &mut s[2], dec);
        }
        if !self.due.is_empty() {
            self.settle();
        }
        self.x = s;
    }

    fn sign(&mut self, i: usize, j: usize, sv: &mut u32, dec: bool) {
        let c = self.sg[i] as usize;
        if self.cx[c].is_none() {
            self.rs_setup(c);
        }
        let s;
        if dec {
            s = rs_dec(
                self.cx[c].as_ref().unwrap(),
                sv,
                &self.cdata,
                &mut self.p,
                self.pe,
            ) as u8;
            self.sgs[i] = s;
        } else {
            s = self.sgs[i];
            let ev = rs_ev(self.cx[c].as_ref().unwrap(), s as usize, j as u32);
            self.ev.push(ev);
        }
        let rbk = self.rbk;
        let due = rs_count(self.cx[c].as_mut().unwrap(), s as usize, rbk);
        if due {
            self.cx[c].as_mut().unwrap().due = true;
            self.due.push(c);
        }
    }
}

fn pop4(q: u32) -> u32 {
    (q & 1) + ((q >> 1) & 1) + ((q >> 2) & 1) + ((q >> 3) & 1)
}

impl Fz {
    fn parse(&mut self, nqp: &mut usize, kqp: &mut usize) -> Option<usize> {
        let tb = tables();
        let mut ns = 0usize;
        for i in 0..self.w.nsf {
            let b = self.w.sf_bits(i) as u32;
            if b == 0 {
                continue;
            }
            if self.pos + u64::from(b) > self.gend {
                return None;
            }
            if b > 8 {
                let v = bits_at(&self.src, self.pos, b);
                self.rput(b, v);
                self.pos += u64::from(b);
            } else {
                self.sv[ns] = bits_at(&self.src, self.pos, b) as u8;
                ns += 1;
                self.pos += u64::from(b);
            }
        }
        let (np, kq) = self.items();
        {
            let mut pos = self.pos;
            let gend = self.gend;
            let mut ok = true;
            for i in 0..np {
                let t = self.itt[i] as usize;
                let tr = tb.tree_of[t] as usize;
                let mut b = be64(&self.src, (pos >> 3) as usize) << (pos & 7);
                let e = tb.tfull[t][(b >> (64 - TPEEK)) as usize];
                let (ix, ne);
                if e != 0 && !self.sgn {
                    ix = (e & 255) as usize;
                    ne = tb.pkt[t][ix] & 31;
                    let r = (b.wrapping_shl(tb.hlen[tr][ix] as u32) >> 32 >> (32 - ne)) as u32;
                    pos += u64::from(e >> 8);
                    if pos > gend {
                        ok = false;
                        break;
                    }
                    self.rput(ne, r);
                    self.its[i] = ix as u8;
                    continue;
                }
                if e != 0 {
                    ix = (e & 255) as usize;
                    pos += u64::from(tb.hlen[tr][ix]);
                    b = b.wrapping_shl(tb.hlen[tr][ix] as u32);
                } else {
                    let mut node = 0usize;
                    let mut nx;
                    loop {
                        nx = tb.tree[tr][2 * node + bits_at(&self.src, pos, 1) as usize];
                        pos += 1;
                        if nx <= 0 || pos > gend {
                            break;
                        }
                        node = nx as usize;
                    }
                    if nx >= 0 || pos > gend {
                        ok = false;
                        break;
                    }
                    let sym = -nx as i32 - 1;
                    let dim = MP3_HUFF_DIMS[t][0] as i32;
                    ix = (((sym >> 4) * dim + (sym & 15)) as usize).min(255);
                    b = be64(&self.src, (pos >> 3) as usize) << (pos & 7);
                }
                ne = tb.pkt[t][ix] & 31;
                let r = (b >> 32 >> (32 - ne)) as u32;
                pos += u64::from(ne);
                if pos > gend {
                    ok = false;
                    break;
                }
                self.its[i] = ix as u8;
                if self.sgn {
                    let x = (tb.hxy[tr][ix] >> 4) as i32;
                    let y = (tb.hxy[tr][ix] & 15) as i32;
                    let lin = MP3_HUFF_DIMS[t][2] as u32;
                    let mut at = ne;
                    let mut sg = 0u8;
                    let mut lb = 0u32;
                    let mut nl = 0u32;
                    if lin != 0 && x == 15 {
                        at -= lin;
                        lb = (r >> at) & ((1u32 << lin) - 1);
                        nl = lin;
                    }
                    if x != 0 {
                        at -= 1;
                        sg = (((r >> at) & 1) as u8) << 1;
                    }
                    if lin != 0 && y == 15 {
                        at -= lin;
                        lb = (lb << lin) | ((r >> at) & ((1u32 << lin) - 1));
                        nl += lin;
                    }
                    if y != 0 {
                        at -= 1;
                        sg |= ((r >> at) & 1) as u8;
                    }
                    self.sgp[i] = sg;
                    put_bits(&mut self.rb, &mut self.rpos, nl, u64::from(lb));
                    self.rbits += u64::from(nl);
                } else {
                    put_bits(&mut self.rb, &mut self.rpos, ne, u64::from(r));
                    self.rbits += u64::from(ne);
                }
            }
            self.pos = pos;
            if !ok {
                return None;
            }
        }
        let c1t = self.w.v(F_C1T) != 0;
        let mut nq = 0usize;
        while self.pos < self.gend && kq + 4 * nq < 576 {
            let p0 = self.pos;
            let q;
            if c1t {
                if self.pos + 4 > self.gend {
                    break;
                }
                q = !bits_at(&self.src, self.pos, 4) & 15;
                self.pos += 4;
            } else {
                let mut node = 0usize;
                let mut nx = 0i16;
                let e = tb.tfast[QTREE][bits_at(&self.src, self.pos, TPEEK as u32) as usize];
                if e != 0 && self.pos + u64::from(e >> 8) <= self.gend {
                    self.pos += u64::from(e >> 8);
                    nx = -((e & 255) as i16) - 1;
                } else {
                    while self.pos < self.gend {
                        nx = tb.tree[QTREE][2 * node + bits_at(&self.src, self.pos, 1) as usize];
                        self.pos += 1;
                        if nx <= 0 {
                            break;
                        }
                        node = nx as usize;
                    }
                }
                if nx >= 0 {
                    self.pos = p0;
                    break;
                }
                q = (-nx as u32) - 1;
            }
            let k = kq + 4 * nq;
            let nb = pop4(if k + 2 < 576 { q } else { q & 0xC });
            if self.pos + u64::from(nb) > self.gend {
                self.pos = p0;
                break;
            }
            if self.sgn {
                self.sgp[np + nq] = bits_at(&self.src, self.pos, nb) as u8;
            } else {
                self.rput(nb, bits_at(&self.src, self.pos, nb));
            }
            self.pos += u64::from(nb);
            self.its[np + nq] = q as u8;
            nq += 1;
        }
        *nqp = nq;
        *kqp = kq;
        Some(np)
    }

    fn gran_enc(&mut self, np: usize, nq: usize, kq: usize, p1: u64) {
        let ch = self.w.ch;
        let mut prev = 0i32;
        let mut ns = 0usize;
        for i in 0..self.w.nsf {
            let b = self.w.sf_bits(i) as u32;
            if b == 0 || b > 8 {
                continue;
            }
            let v = self.sv[ns] as i32;
            ns += 1;
            self.sym(
                ZSCF + (b as usize - 1) * 4 + std::cmp::min(prev, 3) as usize,
                v,
            );
            prev = v;
        }
        let pm = self.pmb[ch];
        self.lanes(np, pm, false);
        if self.sgn {
            let n = self.pair_signs(np, ch, false);
            self.signs(n, false);
            self.signs[self.csg].fill(0);
            let mut j = 0usize;
            let tb = tables();
            for i in 0..np {
                let xy = tb.hxy[tb.tree_of[self.itt[i] as usize] as usize][self.its[i] as usize];
                let k = self.itk[i] as usize;
                let nx = (xy >> 4) != 0;
                let ny = (xy & 15) != 0;
                let sx = self.sgs[j];
                j += usize::from(nx);
                self.signs[self.csg][k] = (1 + sx) & (0u8.wrapping_sub(nx as u8));
                let sy = self.sgs[j];
                j += usize::from(ny);
                self.signs[self.csg][k + 1] = (1 + sy) & (0u8.wrapping_sub(ny as u8));
            }
        }
        for i in 0..nq {
            self.its[i] = self.its[np + i];
        }
        let pe = self.pos;
        self.pos = p1;
        let c1t = self.w.v(F_C1T) != 0;
        self.quads(pm, kq, c1t, nq, false);
        self.pos = pe;
        if self.sgn {
            let n = self.quad_signs(np, nq, kq, ch, false);
            self.signs(n, false);
            let mut j = 0usize;
            for i in 0..nq {
                let mut q = self.its[i] as u32;
                let k = kq + 4 * i;
                if k + 4 > 576 {
                    q &= 0xC;
                }
                for l in 0..4 {
                    let b = (q >> (3 - l)) & 1;
                    let sg = self.sgs[j];
                    j += usize::from(b != 0);
                    self.signs[self.csg][k + l] = (1 + sg) & (0u8.wrapping_sub(b as u8));
                }
            }
        }
        self.gran_end(kq + 4 * nq);
    }

    fn gran_dec(&mut self) {
        let tb = tables();
        let ch = self.w.ch;
        let mut prev = 0i32;
        for i in 0..self.w.nsf {
            let b = self.w.sf_bits(i) as u32;
            if b == 0 {
                continue;
            }
            if self.pos + u64::from(b) > self.gend {
                self.mark_bad();
                return;
            }
            if b > 8 {
                prev = self.rget(b) as i32;
                self.mput(b, prev as u32 as u64);
                self.pos += u64::from(b);
                continue;
            }
            prev = self.sym(
                ZSCF + (b as usize - 1) * 4 + std::cmp::min(prev, 3) as usize,
                0,
            );
            self.mput(b, prev as u32 as u64);
            self.pos += u64::from(b);
        }
        let (np, kq) = self.items();
        let pm = self.pmb[ch];
        self.lanes(np, pm, true);
        if self.sgn {
            let ns = self.pair_signs(np, ch, true);
            self.signs(ns, true);
            self.signs[self.csg].fill(0);
            let mut j = 0usize;
            for i in 0..np {
                let t = self.itt[i] as usize;
                let tr = tb.tree_of[t] as usize;
                let s = self.its[i] as usize;
                let xy = tb.hxy[tr][s];
                let x = (xy >> 4) as usize;
                let y = (xy & 15) as usize;
                let k = self.itk[i] as usize;
                let lin = MP3_HUFF_DIMS[t][2] as u32;
                let nx = x != 0;
                let ny = y != 0;
                let nt = ((tb.pkt[t][s] >> 5) & 63) as u64;
                let sx = self.sgs[j] & nx as u8;
                j += usize::from(nx);
                let sy = self.sgs[j] & ny as u8;
                j += usize::from(ny);
                if self.pos + nt > self.gend {
                    self.mark_bad();
                    return;
                }
                self.signs[self.csg][k] = (1 + sx) & (0u8.wrapping_sub(nx as u8));
                self.signs[self.csg][k + 1] = (1 + sy) & (0u8.wrapping_sub(ny as u8));
                if lin == 0 || (x < 15 && y < 15) {
                    self.mput(
                        u32::from(tb.hlen[tr][s]) + u32::from(nx) + u32::from(ny),
                        (u64::from(tb.hcode[tr][s]) << (usize::from(nx) + usize::from(ny)))
                            | (u64::from(sx) << usize::from(ny))
                            | u64::from(sy),
                    );
                } else {
                    self.mput(u32::from(tb.hlen[tr][s]), u64::from(tb.hcode[tr][s]));
                    if x == 15 {
                        let v = self.rget(lin);
                        self.mput(lin, u64::from(v));
                    }
                    if x != 0 {
                        self.mput(1, u64::from(sx));
                    }
                    if y == 15 {
                        let v = self.rget(lin);
                        self.mput(lin, u64::from(v));
                    }
                    if y != 0 {
                        self.mput(1, u64::from(sy));
                    }
                }
                self.pos += nt;
            }
        } else {
            let mut i = 0usize;
            while i < np {
                let t = self.itt[i] as usize;
                let s = self.its[i] as usize;
                let e = tb.pkt[t][s];
                let ne = e & 31;
                let nt = (e >> 5) & 63;
                if i + 1 < np {
                    let t2 = self.itt[i + 1] as usize;
                    let s2 = self.its[i + 1] as usize;
                    let e2 = tb.pkt[t2][s2];
                    let ne2 = e2 & 31;
                    let nt2 = (e2 >> 5) & 63;
                    if nt + nt2 <= 56
                        && ne + ne2 <= 32
                        && self.pos + u64::from(nt + nt2) <= self.gend
                    {
                        let r = self.rget(ne + ne2);
                        let v = ((u64::from(e >> 11) << ne) | u64::from(r >> ne2)) << nt2
                            | (u64::from(e2 >> 11) << ne2)
                            | u64::from(r & ((1u32 << ne2) - 1));
                        self.mput(nt + nt2, v);
                        self.pos += u64::from(nt + nt2);
                        i += 2;
                        continue;
                    }
                }
                if self.pos + u64::from(nt) > self.gend {
                    self.mark_bad();
                    return;
                }
                let r = self.rget(ne);
                self.mput(nt, (u64::from(e >> 11) << ne) | u64::from(r));
                self.pos += u64::from(nt);
                i += 1;
            }
        }
        let c1t = self.w.v(F_C1T) != 0;
        let nq = self.quads(pm, kq, c1t, 0, true);
        if self.sgn {
            let ns = self.quad_signs(np, nq, kq, ch, true);
            self.signs(ns, true);
            let mut j = 0usize;
            for i in 0..nq {
                let k = kq + 4 * i;
                let q0 = self.its[i] as u32;
                let mut q = q0;
                let mut nb = 0usize;
                let mut sb = 0u32;
                let e = tb.qkt[usize::from(c1t)][q0 as usize];
                if k + 4 > 576 {
                    q &= 0xC;
                }
                for l in 0..4 {
                    let b = ((q >> (3 - l)) & 1) as u8;
                    let sg = self.sgs[j] & b;
                    sb = (sb << b) | u32::from(sg);
                    j += b as usize;
                    nb += b as usize;
                    self.signs[self.csg][k + l] = (1 + sg) & (0u8.wrapping_sub(b));
                }
                let nt = (e & 255) as u64 + nb as u64;
                if self.pos + nt > self.gend {
                    self.mark_bad();
                    return;
                }
                self.mput(nt as u32, (u64::from(e >> 8) << nb) | u64::from(sb));
                self.pos += nt;
            }
        } else {
            for i in 0..nq {
                let k = kq + 4 * i;
                let q0 = self.its[i] as u32;
                let mut q = q0;
                let e = tb.qkt[usize::from(c1t)][q0 as usize];
                if k + 4 > 576 {
                    q &= 0xC;
                }
                let nb = pop4(q);
                let nt = (e & 255) as u64 + u64::from(nb);
                if self.pos + nt > self.gend {
                    self.mark_bad();
                    return;
                }
                let r = self.rget(nb);
                self.mput(nt as u32, (u64::from(e >> 8) << nb) | u64::from(r));
                self.pos += nt;
            }
        }
        self.gran_end(kq + 4 * nq);
    }

    fn mark_bad(&mut self) {
        self.bad = true;
        self.gend = 0;
        self.pos = 1;
    }

    fn gran_end(&mut self, k: usize) {
        let ch = self.w.ch;
        self.lines[self.cb][4 + k..].fill(0);
        if self.mode {
            self.raw_rest_dec();
        } else {
            self.raw_rest_enc();
        }
        std::mem::swap(&mut self.cb, &mut self.pmb[ch]);
        if self.sgn {
            std::mem::swap(&mut self.csg, &mut self.psg[ch]);
        }
    }

    fn quads(&mut self, pm: usize, kq: usize, c1t: bool, nq: usize, dec: bool) -> usize {
        let tb = tables();
        let mut st = [self.x[0], self.x[1], self.x[2], self.x[3]];
        let mut n = 0usize;
        let mut k = kq;
        let mut pos = self.pos;
        let _ = nq;
        while pos < self.gend && k < 576 {
            let c = ZQUAD
                + usize::from(c1t) * 4
                + std::cmp::min(
                    self.lines[pm][4 + k] as usize
                        + self.lines[pm][4 + k + 1] as usize
                        + self.lines[pm][4 + k + 2] as usize
                        + self.lines[pm][4 + k + 3] as usize,
                    3,
                );
            if self.cx[c].is_none() {
                self.rs_setup(c);
            }
            let q;
            if dec {
                let lane = n & (NLANE - 1);
                let s = rs_dec(
                    self.cx[c].as_ref().unwrap(),
                    &mut st[lane],
                    &self.cdata,
                    &mut self.p,
                    self.pe,
                );
                q = s as u32;
            } else {
                q = if n < nq { self.its[n] as u32 } else { ZEOB };
                let ev = rs_ev(
                    self.cx[c].as_ref().unwrap(),
                    q as usize,
                    (n & (NLANE - 1)) as u32,
                );
                self.ev.push(ev);
            }
            let due = rs_count(self.cx[c].as_mut().unwrap(), q as usize, self.rbk);
            if due {
                self.cx[c].as_mut().unwrap().due = true;
                self.due.push(c);
            }
            if q == ZEOB {
                break;
            }
            let m = if k + 4 > 576 { q & 0xC } else { q };
            pos += u64::from((tb.qkt[usize::from(c1t)][q as usize] & 255) as u32 + pop4(m));
            self.its[n] = q as u8;
            n += 1;
            self.lines[self.cb][4 + k] = (q >> 3) as u8;
            self.lines[self.cb][4 + k + 1] = ((q >> 2) & 1) as u8;
            self.lines[self.cb][4 + k + 2] = ((q >> 1) & 1) as u8;
            self.lines[self.cb][4 + k + 3] = (q & 1) as u8;
            k += 4;
            if (n & (NLANE - 1)) == 0 && !self.due.is_empty() {
                self.settle();
            }
        }
        if !self.due.is_empty() {
            self.settle();
        }
        self.x = st;
        n
    }
}

impl Fz {
    fn main_enc(&mut self, f: &Header, src: &[u8], len: usize) {
        self.src.clear();
        self.src.extend_from_slice(&src[..len]);
        self.pos = 0;
        self.gend = 8 * len as u64;
        self.out.clear();
        self.outpos = 0;
        for i in 0..if f.lsf { 1 } else { 2 } {
            for j in 0..f.nch as usize {
                let start = self.pos;
                self.w.gr = i;
                self.w.ch = j;
                self.w.build_entries();
                self.w.build_scf();
                let p23 = self.w.v(F_P23).max(0) as u64;
                self.gend = std::cmp::min(start + p23, 8 * len as u64);
                let b0 = self.rbits;
                let mut nq = 0usize;
                let mut kq = 0usize;
                let np = self.parse(&mut nq, &mut kq);
                let raw = np.is_none();
                if raw {
                    self.rbits = b0;
                    self.rpos = b0;
                    self.pos = start;
                }
                self.sym(ZFLAG, i32::from(raw));
                if !raw {
                    let np = np.unwrap();
                    let mut pp = start;
                    for k in 0..self.w.nsf {
                        pp += u64::from(self.w.sf_bits(k));
                    }
                    let tb = tables();
                    for k in 0..np {
                        pp += u64::from(
                            (tb.pkt[self.itt[k] as usize][self.its[k] as usize] >> 5) & 63,
                        );
                    }
                    self.gran_enc(np, nq, kq, pp);
                } else {
                    self.raw_rest_enc();
                    self.lines[self.pmb[j]].fill(0);
                    self.signs[self.psg[j]].fill(0);
                }
                self.settle();
                if self.bad {
                    return;
                }
            }
        }
        self.gend = 8 * len as u64;
        while self.pos < self.gend {
            let n = std::cmp::min(32, self.gend - self.pos) as u32;
            self.raw_enc(n);
        }
    }

    fn main_dec(&mut self, f: &Header, len: usize) {
        self.pos = 0;
        self.gend = 8 * len as u64;
        self.out.clear();
        self.outpos = 0;
        for i in 0..if f.lsf { 1 } else { 2 } {
            for j in 0..f.nch as usize {
                let start = self.pos;
                self.w.gr = i;
                self.w.ch = j;
                self.w.build_entries();
                self.w.build_scf();
                let p23 = self.w.v(F_P23).max(0) as u64;
                self.gend = std::cmp::min(start + p23, 8 * len as u64);
                let raw = self.sym(ZFLAG, 0) != 0;
                if !raw {
                    self.gran_dec();
                } else {
                    self.raw_rest_dec();
                    self.lines[self.pmb[j]].fill(0);
                    self.signs[self.psg[j]].fill(0);
                }
                self.settle();
                if self.bad {
                    return;
                }
            }
        }
        self.gend = 8 * len as u64;
        while self.pos < self.gend {
            let n = std::cmp::min(32, self.gend - self.pos) as u32;
            self.raw_dec(n);
        }
        if self.out.len() < len {
            self.out.resize(len, 0);
        }
    }

    fn side_enc(&mut self, f: &Header, side: &[u8], lay: &Lay) {
        self.w.hdr = *f;
        self.w.start_side();
        let mut p = 0u64;
        while self.w.fi < self.w.nf {
            let d = self.w.fl[self.w.fi];
            let pv =
                self.w.pval[d.gr as usize][d.ch as usize][d.id as usize][d.sub as usize] as i32;
            let bits = d.bits as u32;
            let v = bits_at(side, p, bits) as i32;
            if d.bits > 5 {
                let e = if d.id as usize == F_MDB {
                    (lay.pay - lay.end).clamp(0, 511) as i32
                } else {
                    pv
                };
                let y = if v - e > -128 && v - e < 128 {
                    v - e + 128
                } else {
                    0
                };
                self.sym(ZSIDE + d.id as usize, y);
                if y == 0 {
                    self.rput(bits, v as u32);
                }
            } else {
                let k = ZSMAL + d.id as usize * 16 + std::cmp::min(pv, 15) as usize;
                self.sym(k, v);
            }
            p += u64::from(bits);
            self.w.fbit = bits as i32 - 1;
            self.w.fval = (v as u32) >> 1;
            self.w.side_bit(v & 1);
        }
    }

    fn side_dec(&mut self, f: &Header, out: &mut Vec<u8>, lay: &Lay) -> usize {
        self.w.hdr = *f;
        self.w.start_side();
        out.clear();
        out.resize(40, 0);
        let mut p = 0u64;
        while self.w.fi < self.w.nf {
            let d = self.w.fl[self.w.fi];
            let pv =
                self.w.pval[d.gr as usize][d.ch as usize][d.id as usize][d.sub as usize] as i32;
            let bits = d.bits as u32;
            let v;
            if d.bits > 5 {
                let e = if d.id as usize == F_MDB {
                    (lay.pay - lay.end).clamp(0, 511) as i32
                } else {
                    pv
                };
                let y = self.sym(ZSIDE + d.id as usize, 0);
                v = if y != 0 {
                    (e + y - 128) & ((1i32 << bits) - 1)
                } else {
                    self.rget(bits) as i32
                };
                put_side(out, p, bits, v as u32);
            } else {
                let k = ZSMAL + d.id as usize * 16 + std::cmp::min(pv, 15) as usize;
                v = self.sym(k, 0) & ((1i32 << bits) - 1);
                put_side(out, p, bits, v as u32);
            }
            p += u64::from(bits);
            self.w.fbit = bits as i32 - 1;
            self.w.fval = (v as u32) >> 1;
            self.w.side_bit(v & 1);
        }
        f.sbytes as usize
    }

    pub(crate) fn segment_enc(&mut self, src: &[u8], sg: &FrameRun) -> bool {
        let tb = tables();
        if sg.run == 0 {
            self.bytes_enc(src, ZRAW);
            return true;
        }
        let mut prev = [0u8; 38];
        for l in &mut self.lines {
            l.fill(0);
        }
        for s in &mut self.signs {
            s.fill(0);
        }
        self.w.pval = [[[[0; 4]; F_N]; 2]; 2];
        let mut o = 0usize;
        let mut lay = Lay { pay: 0, end: 0 };
        for _ in 0..sg.nfr {
            if o + 4 > sg.len {
                return false;
            }
            for i in 0..4 {
                self.byte_enc(src[o + i], ZHDR + i, &mut prev[i]);
            }
            let Some(f) = Header::parse(
                u32::from_be_bytes([src[o], src[o + 1], src[o + 2], src[o + 3]]),
                sg.freeb,
            ) else {
                return false;
            };
            if o + f.hbytes as usize > sg.len {
                return false;
            }
            let side = &src[o + 4..];
            self.side_enc(&f, side, &lay);
            if f.crc {
                let mut c = crate::z::zreader::mp3_crc8(0xffff, u32::from(src[o + 2]));
                c = crate::z::zreader::mp3_crc8(c, u32::from(src[o + 3]));
                for i in 0..f.sbytes as usize {
                    c = crate::z::zreader::mp3_crc8(c, u32::from(side[i]));
                }
                let mut cb = [(c >> 8) as u8, c as u8];
                for i in 0..2 {
                    self.byte_enc(src[o + 4 + f.sbytes as usize + i], ZHDR + 4 + i, &mut cb[i]);
                }
            }
            let (mdb, bits) = side_sum(&f, side);
            let pe = lay.end;
            let (s, l, _) = lay_place(&mut lay, &f, mdb, bits);
            if s < pe || o + f.hbytes as usize + (s - pe) as usize + l as usize > sg.len {
                return false;
            }
            self.settle();
            let gap = &src[o + f.hbytes as usize..o + f.hbytes as usize + (s - pe) as usize];
            self.bytes_enc(gap, ZGAP);
            if l != 0 {
                let main = &src[o + f.hbytes as usize + (s - pe) as usize..];
                self.main_enc(&f, main, l as usize);
            }
            self.w.pval = self.w.val;
            o += f.hbytes as usize + (s + l - pe) as usize;
        }
        self.bytes_enc(&src[o..sg.len], ZGAP);
        let _ = tb;
        !self.bad
    }

    pub(crate) fn segment_dec(&mut self, out: &mut [u8], sg: &FrameRun) -> bool {
        let tb = tables();
        if sg.run == 0 {
            self.bytes_dec(out, ZRAW);
            return !self.bad;
        }
        let mut prev = [0u8; 38];
        for l in &mut self.lines {
            l.fill(0);
        }
        for s in &mut self.signs {
            s.fill(0);
        }
        self.w.pval = [[[[0; 4]; F_N]; 2]; 2];
        let mut o = 0usize;
        let mut lay = Lay { pay: 0, end: 0 };
        for _ in 0..sg.nfr {
            if o + 4 > sg.len {
                return false;
            }
            for i in 0..4 {
                out[o + i] = self.byte_dec(ZHDR + i, &mut prev[i]);
            }
            let Some(f) = Header::parse(
                u32::from_be_bytes([out[o], out[o + 1], out[o + 2], out[o + 3]]),
                sg.freeb,
            ) else {
                return false;
            };
            if o + f.hbytes as usize > sg.len {
                return false;
            }
            let mut sidebuf = Vec::new();
            let _ = self.side_dec(&f, &mut sidebuf, &lay);
            let side_len = f.sbytes as usize;
            out[o + 4..o + 4 + side_len].copy_from_slice(&sidebuf[..side_len]);
            if f.crc {
                let mut c = crate::z::zreader::mp3_crc8(0xffff, u32::from(out[o + 2]));
                c = crate::z::zreader::mp3_crc8(c, u32::from(out[o + 3]));
                for i in 0..side_len {
                    c = crate::z::zreader::mp3_crc8(c, u32::from(sidebuf[i]));
                }
                let mut cb = [(c >> 8) as u8, c as u8];
                for i in 0..2 {
                    out[o + 4 + side_len + i] = self.byte_dec(ZHDR + 4 + i, &mut cb[i]);
                }
            }
            let (mdb, bits) = side_sum(&f, &sidebuf);
            let pe = lay.end;
            let (s, l, _) = lay_place(&mut lay, &f, mdb, bits);
            if s < pe || o + f.hbytes as usize + (s - pe) as usize + l as usize > sg.len {
                return false;
            }
            self.settle();
            let gap_start = o + f.hbytes as usize;
            let gap_end = gap_start + (s - pe) as usize;
            let mut gap = vec![0u8; gap_end - gap_start];
            self.bytes_dec(&mut gap, ZGAP);
            out[gap_start..gap_end].copy_from_slice(&gap);
            if l != 0 {
                self.main_dec(&f, l as usize);
                let main_start = gap_end;
                let n = l as usize;
                if self.out.len() < n {
                    self.out.resize(n, 0);
                }
                out[main_start..main_start + n].copy_from_slice(&self.out[..n]);
            }
            self.w.pval = self.w.val;
            o += f.hbytes as usize + (s + l - pe) as usize;
        }
        let mut tail = vec![0u8; sg.len - o];
        self.bytes_dec(&mut tail, ZGAP);
        out[o..sg.len].copy_from_slice(&tail);
        let _ = tb;
        !self.bad
    }

    pub(crate) fn finish(&self) -> Vec<u8> {
        let nev = self.ev.len();
        let cap = 2 * nev + 16;
        let mut b = vec![0u8; cap];
        let mut p = cap;
        let mut x = [RSL; NLANE];
        for i in (0..nev).rev() {
            let e = self.ev[i];
            let c = e & 0x7FFF;
            let f = (e >> 15) & 0x7FFF;
            let lane = (e >> 30) as usize;
            if x[lane] >= f.wrapping_shl(17) {
                p -= 2;
                b[p..p + 2].copy_from_slice(&(x[lane] as u16).to_le_bytes());
                x[lane] >>= 16;
            }
            x[lane] = ((x[lane] / f) << RSB) + x[lane] % f + c;
        }
        for j in (0..NLANE).rev() {
            p -= 4;
            b[p..p + 4].copy_from_slice(&x[j].to_le_bytes());
        }
        b[p..].to_vec()
    }

    pub(crate) fn residual(&self) -> Vec<u8> {
        let n = ((self.rbits + 7) >> 3) as usize;
        let mut v = self.rb.clone();
        if v.len() < n {
            v.resize(n, 0);
        }
        v[..n].to_vec()
    }

    pub(crate) fn load_chunk(&mut self, cd: &[u8], cl: usize) -> bool {
        if cl < 4 * NLANE {
            return false;
        }
        self.cdata.clear();
        self.cdata.extend_from_slice(&cd[..cl]);
        self.cdata.resize(cl + 16, 0);
        self.p = 4 * NLANE;
        self.pe = cl;
        self.rr = 0;
        for i in 0..NLANE {
            let a = &cd[4 * i..4 * i + 4];
            self.x[i] = u32::from_le_bytes([a[0], a[1], a[2], a[3]]);
        }
        true
    }

    pub(crate) fn load_residual(&mut self, rb: &[u8], rl: usize) {
        self.rb.clear();
        self.rb.extend_from_slice(&rb[..rl]);
        self.rb.resize(rl + 16, 0);
        self.rpos = 0;
        self.rbits = 0;
    }
}
