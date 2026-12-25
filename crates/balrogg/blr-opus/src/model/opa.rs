// SPDX-License-Identifier: GPL-3.0-only

//! Opus feature model on top of the ACM coder (`src/opus/acm.c`).
#![allow(dead_code)]

use super::acm::{ph2, ph3, Acm, AcmTables, ACM_ELITE, ACM_OPUSG, ACM_VLITE, ACM_W16};
use super::cwrs::CW_N;
use super::{Balrogg, Blx};
use crate::trace::{site, Op, OpKind};

const PB: usize = 21;
const PBIN: usize = 800;
const EQ: i32 = 10;
const VN: usize = 260;
const VK: usize = 132;

const D_GEN: usize = 0;
const D_COARSE: usize = 1;
const D_FINE: usize = 2;
const D_FINAL: usize = 3;
const D_THST: usize = 4;
const D_THMONO: usize = 5;
const D_SPLIT: usize = 6;
const D_SIGN: usize = 7;

const SP_ALL: u32 = 0x1FF_FFFF;
const SP_FS: u32 = 0xB1_BF57;

pub const OPA_XIN: i32 = 2;
pub const OPA_PRI: i32 = 4;
pub const OPA_LITE: i32 = 8;
pub const OPA_CAP: i32 = 32;
pub const OPA_FS: i32 = 256;

const EB: [i32; PB + 1] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100,
];

#[derive(Clone, Copy)]
pub enum Pdf<'a> {
    U8(&'a [u8]),
    U16(&'a [u16]),
    None,
}

#[derive(Clone, Copy, Default)]
struct Opt {
    eng: [u8; 8],
    cap: [u8; 8],
    spm: u32,
}

fn opt_table() -> [Opt; 5] {
    let mut o = [Opt::default(); 5];
    o[3].spm = 0xA0_3214;
    o[4].eng[D_GEN] = ACM_ELITE;
    o[4].eng[D_COARSE] = ACM_ELITE;
    o[4].cap = [0, 0, 8, 0, 8, 8, 0, 0];
    o[4].spm = 0xB1_3214;
    o
}

#[derive(Clone, Copy)]
struct FState {
    lm: i32,
    trans: i32,
    intra: i32,
    spread: i32,
    trim: i32,
    c: i32,
    flen: i32,
    cb: i32,
    inten: i32,
    dual: i32,
    silence: i32,
    pf: i32,
    pfo: i32,
    pfp: i32,
    pfg: i32,
    pft: i32,
    tfsel: i32,
    nskip: i32,
    qi: [[i32; PB]; 2],
    fv: [[i32; PB]; 2],
    fn_: [[i32; PB]; 2],
    fz: [[i32; PB]; 2],
    e: [[i32; PB]; 2],
    eo: [[i32; PB]; 2],
    tfb: [i32; PB],
    tf: [i32; PB],
    dyn_: [i32; PB],
    dest: [u8; PB],
    dynfs: i32,
    th: [[[i16; 64]; 5]; PB],
    y: [[i8; PBIN]; 4],
    hy: [[bool; PB]; 4],
    kband: [[i32; PB]; 4],
}

impl Default for FState {
    fn default() -> Self {
        Self {
            lm: 0,
            trans: 0,
            intra: 0,
            spread: 0,
            trim: 0,
            c: 0,
            flen: 0,
            cb: 0,
            inten: 0,
            dual: 0,
            silence: 0,
            pf: 0,
            pfo: 0,
            pfp: 0,
            pfg: 0,
            pft: 0,
            tfsel: 0,
            nskip: 0,
            qi: [[0; PB]; 2],
            fv: [[0; PB]; 2],
            fn_: [[0; PB]; 2],
            fz: [[0; PB]; 2],
            e: [[0; PB]; 2],
            eo: [[0; PB]; 2],
            tfb: [0; PB],
            tf: [0; PB],
            dyn_: [0; PB],
            dest: [0; PB],
            dynfs: 0,
            th: [[[0; 64]; 5]; PB],
            y: [[0; PBIN]; 4],
            hy: [[false; PB]; 4],
            kband: [[0; PB]; 4],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Pvs {
    b: i32,
    role: i32,
    w: i32,
    base: i32,
    n: i32,
    k: i32,
    bb: i32,
    lm: i32,
    prole: i32,
    pavail: bool,
    tilt: i32,
    bpb: i32,
    de: i32,
    eq: i32,
    nsp: i32,
    sh: [i32; 16],
    conc: i32,
}

pub struct OpaPri {
    pub kind: i32,
    pub p1: u32,
    pub cum: Vec<u32>,
    pub n: usize,
    pub split: bool,
}

pub struct Opa {
    q: Acm,
    tables: AcmTables,
    f: [FState; 4],
    fi: usize,
    lastfs: i32,
    tfcur: i32,
    lastsite: [i32; 128],
    sitehist: [i32; 128],
    prev: [i32; 2],
    eold: [[i32; PB]; 2],
    lastsg: i32,
    lastsgd: i32,
    hist: [i32; 8],
    lv: Vec<i32>,
    x2: [u32; 256],
    pub xin: bool,
    pub pri: bool,
    ncmax: usize,
    spm: u32,
    ap_blx: Option<Blx>,
    pub opno: u64,
}

#[derive(Clone, Copy, Default)]
struct Sfl {
    m: u64,
    e: i32,
}

fn fdiv(a: i64, b: i64) -> i64 {
    if a >= 0 {
        a / b
    } else {
        -((-a + b - 1) / b)
    }
}

fn ilog(x: u32) -> i32 {
    32 - x.leading_zeros() as i32
}

fn lbkt(v: i32) -> i32 {
    if v > 1 {
        ilog(v as u32) - 1
    } else {
        0
    }
}

fn qb(v: i32, lim: i32) -> i32 {
    v.clamp(-lim, lim)
}

fn fq(x: i64, step: i64, lim: i32) -> i32 {
    qb(fdiv(2 * x + step, 2 * step) as i32, lim)
}

fn med3(x: [i32; 3]) -> i32 {
    let (a, b, c) = (x[0], x[1], x[2]);
    if a > b {
        if b > c {
            b
        } else if a > c {
            c
        } else {
            a
        }
    } else if a > c {
        a
    } else if b > c {
        c
    } else {
        b
    }
}

fn med5(x: [i32; 5]) -> i32 {
    let mut a = x[0];
    let mut b = x[1];
    let mut c = x[2];
    let mut d = x[3];
    let mut e = x[4];
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if d > e {
        std::mem::swap(&mut d, &mut e);
    }
    if a > d {
        std::mem::swap(&mut a, &mut d);
        std::mem::swap(&mut b, &mut e);
    }
    if b > c {
        std::mem::swap(&mut b, &mut c);
    }
    if b > d {
        std::mem::swap(&mut b, &mut d);
        std::mem::swap(&mut c, &mut e);
    }
    c.min(d)
}

pub fn dynest(
    l0: &[i32; PB],
    l1: &[i32; PB],
    ch: usize,
    start: i32,
    end0: i32,
    lm: i32,
    est: &mut [u8; PB],
) {
    const NF: [i32; PB] = [
        -5321, -5255, -5107, -4971, -4880, -4786, -4673, -4604, -4564, -4474, -4396, -4314, -4246,
        -4127, -3988, -3894, -3797, -3745, -3626, -3391, -3105,
    ];
    let mut f = [[0i32; PB]; 2];
    let l = [l0, if ch == 2 { l1 } else { l0 }];
    est.fill(0);
    let end = end0.min(PB as i32);
    if start < 0 || end - start < 1 {
        return;
    }
    for j in 0..ch {
        let e = l[j];
        let mut last = start;
        f[j][start as usize] = e[start as usize];
        for i in start + 1..end {
            if e[i as usize] > e[(i - 1) as usize] + 128 {
                last = i;
            }
            f[j][i as usize] = (f[j][(i - 1) as usize] + 384).min(e[i as usize]);
        }
        for i in (start..last).rev() {
            f[j][i as usize] = f[j][i as usize]
                .min(f[j][(i + 1) as usize] + 512)
                .min(e[i as usize]);
        }
        if end - start >= 5 {
            for i in start + 2..end - 2 {
                let mut m = [0i32; 5];
                for (k, slot) in m.iter_mut().enumerate() {
                    *slot = e[(i - 2 + k as i32) as usize];
                }
                f[j][i as usize] = f[j][i as usize].max(med5(m) - 256);
            }
            let mut m = [0i32; 3];
            for (k, slot) in m.iter_mut().enumerate() {
                *slot = e[(start + k as i32) as usize];
            }
            let t = med3(m) - 256;
            f[j][start as usize] = f[j][start as usize].max(t);
            f[j][(start + 1) as usize] = f[j][(start + 1) as usize].max(t);
            let mut m = [0i32; 3];
            for (k, slot) in m.iter_mut().enumerate() {
                *slot = e[(end - 3 + k as i32) as usize];
            }
            let t = med3(m) - 256;
            f[j][(end - 2) as usize] = f[j][(end - 2) as usize].max(t);
            f[j][(end - 1) as usize] = f[j][(end - 1) as usize].max(t);
        }
        for i in start..end {
            f[j][i as usize] = f[j][i as usize].max(NF[i as usize]);
        }
    }
    for i in start..end {
        let w = (ch as i32 * (EB[i as usize + 1] - EB[i as usize])) << lm;
        let mut x = if ch == 2 {
            let a = f[1][i as usize].max(f[0][i as usize] - 1024);
            let b = f[0][i as usize].max(f[1][i as usize] - 1024);
            ((l0[i as usize] - b).max(0) + (l1[i as usize] - a).max(0)) / 2
        } else {
            (l0[i as usize] - f[0][i as usize]).max(0)
        };
        if i < 8 {
            x *= 2;
        }
        if i >= 12 {
            x /= 2;
        }
        x = x.min(1024);
        x = if w < 6 {
            x
        } else if w > 48 {
            x * 8
        } else {
            x * w / 6
        } >> 7;
        est[i as usize] = x.min(31) as u8;
    }
}

fn ilog2q(v: u64) -> i32 {
    if v == 0 {
        return 0;
    }
    let e = (if v >> 32 != 0 {
        32 + ilog((v >> 32) as u32)
    } else {
        ilog(v as u32)
    }) - 1;
    let mut x = if e >= 31 {
        v >> (e - 31)
    } else {
        v << (31 - e)
    };
    let mut r = e << 16;
    for i in (0..16).rev() {
        x = x.wrapping_mul(x) >> 31;
        if x >= (1u64 << 32) {
            x >>= 1;
            r |= 1 << i;
        }
    }
    r
}

fn sadd(a: Sfl, b: Sfl) -> Sfl {
    if a.m == 0 {
        return b;
    }
    if b.m == 0 {
        return a;
    }
    let (a, b) = if a.e < b.e { (b, a) } else { (a, b) };
    let mut r = Sfl { m: a.m, e: a.e };
    r.m = if a.e - b.e >= 63 {
        a.m
    } else {
        a.m + (b.m >> (a.e - b.e))
    };
    if r.m >> 62 != 0 {
        r.m >>= 1;
        r.e += 1;
    }
    r
}

impl Opa {
    pub fn new(flags: i32, x2: [u32; 256]) -> Self {
        let pt = ((flags >> 9) & 31) as usize;
        let opt = opt_table();
        assert!(pt < opt.len() && (pt == 0 || opt[pt].spm != 0));
        let tables = super::acm::build_tables();
        let q = Acm::new(
            if flags & OPA_LITE != 0 {
                ACM_VLITE
            } else {
                ACM_OPUSG | ACM_W16
            },
            &tables,
        );
        let mut m = Self {
            q,
            tables,
            f: [FState::default(); 4],
            fi: 0,
            lastfs: -1,
            tfcur: 0,
            lastsite: [0; 128],
            sitehist: [0; 128],
            prev: [0; 2],
            eold: [[0; PB]; 2],
            lastsg: 0,
            lastsgd: 0,
            hist: [0; 8],
            lv: vec![0; VN * VK],
            x2,
            xin: flags & OPA_XIN != 0,
            pri: flags & OPA_PRI != 0,
            ncmax: if flags & OPA_CAP != 0 { 12 } else { 0 },
            spm: if opt[pt].spm != 0 {
                opt[pt].spm
            } else if flags & OPA_FS != 0 {
                SP_FS
            } else {
                SP_ALL
            },
            ap_blx: None,
            opno: 0,
        };
        for k in 0..8 {
            if m.opt_eng()[pt][k] != 0 || m.opt_cap()[pt][k] != 0 {
                let (e, c) = (m.opt_eng()[pt][k], m.opt_cap()[pt][k]);
                m.q.class(k, e, c);
            }
        }
        m.build_tables();
        m
    }

    fn opt_eng(&self) -> [[u8; 8]; 5] {
        let o = opt_table();
        let mut e = [[0u8; 8]; 5];
        for i in 0..5 {
            e[i] = o[i].eng;
        }
        e
    }

    fn opt_cap(&self) -> [[u8; 8]; 5] {
        let o = opt_table();
        let mut c = [[0u8; 8]; 5];
        for i in 0..5 {
            c[i] = o[i].cap;
        }
        c
    }

    fn build_tables(&mut self) {
        let mut v = vec![Sfl::default(); VN * VK];
        for i in 0..VN {
            for k in 0..VK {
                let s = if i == 0 && k != 0 {
                    Sfl { m: 0, e: 0 }
                } else if k == 0 {
                    Sfl {
                        m: 1u64 << 61,
                        e: 0,
                    }
                } else {
                    sadd(
                        sadd(v[(i - 1) * VK + k], v[i * VK + k - 1]),
                        v[(i - 1) * VK + k - 1],
                    )
                };
                v[i * VK + k] = s;
                self.lv[i * VK + k] = if s.m != 0 {
                    ilog2q(s.m) - (61 << 16) + (s.e << 16)
                } else {
                    i32::MIN / 2
                };
            }
        }
    }

    fn lv(&self, n: i32, k: i32) -> i32 {
        if n < 0 || k < 0 || n >= VN as i32 || k >= VK as i32 {
            i32::MIN / 2
        } else {
            self.lv[n as usize * VK + k as usize]
        }
    }

    fn xmass(&self, d: i32) -> u64 {
        if d >= 40 << 16 {
            return 1;
        }
        let sh = (40 - (d >> 16)).clamp(0, 40) as u32;
        let v = (1u64 << sh).wrapping_mul(self.x2[((d >> 8) & 255) as usize] as u64) >> 30;
        v.max(1)
    }

    fn cur(&self) -> usize {
        self.fi & 3
    }

    fn prv(&self, k: usize) -> usize {
        (self.fi.wrapping_sub(k)) & 3
    }

    fn frame_sync(&mut self, fstart: i32, ch: i32, flen: i32) {
        if fstart == self.lastfs {
            return;
        }
        self.lastfs = fstart;
        self.fi = self.fi.wrapping_add(1);
        let idx = self.cur();
        self.f[idx] = FState::default();
        let prev = self.prv(1);
        self.f[idx].c = ch;
        self.f[idx].flen = flen;
        self.f[idx].lm = self.f[prev].lm;
        self.f[idx].eo = self.eold;
        self.f[idx].e = self.eold;
        self.prev = [0; 2];
        self.tfcur = 0;
    }

    fn band_n(f: &FState, b: usize) -> i32 {
        (EB[b + 1] - EB[b]) << f.lm
    }

    fn mass(f: &FState, role: i32, b: usize, lo: i32, hi: i32, den: i32) -> i32 {
        let n = (EB[b + 1] - EB[b]) << f.lm;
        if !f.hy[role as usize][b] {
            return -1;
        }
        let mut lo = (2 * lo * n + den) / (2 * den);
        let mut hi = (2 * hi * n + den) / (2 * den);
        if hi <= lo {
            hi = lo + 1;
        }
        if hi > n {
            hi = n;
        }
        let base = EB[b] << f.lm;
        let mut s = 0;
        for i in lo..hi {
            s += (f.y[role as usize][(base + i) as usize] as i32).abs();
        }
        let _ = &mut lo;
        s
    }

    fn cpred(eold: &[[i32; PB]; 2], f: &FState, prev: i32, b: usize, c: usize, lm: i32) -> i32 {
        const PC: [i32; 4] = [29440, 26112, 21248, 16384];
        let coef = if f.intra != 0 {
            0
        } else {
            PC[(lm & 3) as usize]
        };
        let o = (-9 * (1 << EQ)).max(eold[c][b]);
        ((coef as i64 * o as i64) >> 15) as i32 + prev
    }

    fn coarse_upd(
        eold: &mut [[i32; PB]; 2],
        cur: &mut FState,
        prev: &mut i32,
        b: usize,
        c: usize,
        qi: i32,
        lm: i32,
    ) {
        const BC: [i32; 4] = [30147, 22282, 12124, 6554];
        let beta = if cur.intra != 0 {
            4915
        } else {
            BC[(lm & 3) as usize]
        };
        let e = Self::cpred(eold, cur, *prev, b, c, lm) + qi * (1 << EQ);
        cur.qi[c][b] = qi;
        cur.e[c][b] = e;
        *prev += qi * (1 << EQ) - (((beta as i64) * qi as i64 * (1 << EQ) as i64) >> 15) as i32;
        eold[c][b] = e;
        if cur.c == 1 {
            cur.e[1][b] = e;
            eold[1][b] = e;
        }
    }

    fn sel_set(d: &mut super::acm::AcmDec, a: u64, b: u64, c: u64, e: u64, g: u64) {
        d.sel[0] = a;
        d.sel[1] = b;
        d.sel[2] = c;
        d.sel[3] = e;
        d.sel[4] = g;
        d.sel[5] = 0;
        d.sel[6] = 0;
        d.sel[7] = 0;
        d.xon = 0;
        d.apm[2] = if d.ncx > 1 { d.cx[1] } else { 0 };
    }

    fn ratio16(a: u64, b: u64) -> u32 {
        let mut sh = 0u32;
        while (b >> sh) >= (1u64 << 40) {
            sh += 1;
        }
        let d = (b >> sh).max(1);
        (((a >> sh) * 65536) / d) as u32
    }

    fn p16(a: u64, t: u64) -> u32 {
        Self::ratio16(a, t).clamp(32, 65504)
    }

    fn cum_p1(c: &[u32], lo: u32, s: u32, hi: u32) -> u32 {
        Self::p16(
            (c[hi as usize + 1] - c[s as usize + 1]) as u64,
            (c[hi as usize + 1] - c[lo as usize]) as u64,
        )
    }

    fn apcum<'a>(&self, ap: Option<&'a OpaPri>, n: u32) -> Option<&'a [u32]> {
        match ap {
            Some(a) if a.kind == 2 && a.n == n as usize => Some(&a.cum),
            _ => None,
        }
    }

    fn apbit(&self, ap: Option<&OpaPri>) -> u32 {
        if let Some(c) = self.apcum(ap, 2) {
            return Self::cum_p1(c, 0, 0, 1);
        }
        match ap {
            Some(a) if a.kind == 1 => Self::p16(a.p1 as u64, 65536),
            _ => 0,
        }
    }

    fn xbit0(&mut self, s: &mut Balrogg, bit: bool, p1: u32, node: u64, xi: u32) -> bool {
        if self.ncmax != 0 && self.q.d.ncx > self.ncmax {
            self.q.d.ncx = self.ncmax;
        }
        self.q.d.xon = i32::from(xi != 0);
        if xi != 0 {
            self.q.d.xin = self.tables.acm_str[(xi >> 4) as usize] as i32;
        }
        self.q.bit(bit, p1, node, &self.tables, &mut s.core)
    }

    fn xbit(&mut self, s: &mut Balrogg, bit: bool, ps: u32, node: u64, a1: u32) -> bool {
        if a1 != 0 && self.pri {
            return self.xbit0(s, bit, a1, node, 0);
        }
        let xi = if self.xin { a1 } else { 0 };
        self.xbit0(s, bit, ps, node, xi)
    }

    fn xqtree(
        &mut self,
        s: &mut Balrogg,
        v: u32,
        pmf: &[u64],
        n: usize,
        base: u64,
        dsel: i32,
        mid: bool,
        ap: Option<&OpaPri>,
    ) -> u32 {
        let ac = self.apcum(ap, n as u32);
        let ac = if !self.xin && !self.pri { None } else { ac };
        if ac.is_none() && self.ncmax == 0 {
            return self
                .q
                .qtree(v, pmf, n, base, dsel, mid, &self.tables, &mut s.core);
        }
        let mut pu = vec![0u64; n];
        let mut pq = pmf;
        if let (Some(c), true) = (ac, self.pri && n <= 260) {
            for i in 0..n {
                pu[i] = if pmf[i] != 0 {
                    let d = c[i + 1] - c[i];
                    (if d != 0 { d } else { 1 }) as u64
                } else {
                    0
                };
            }
            pq = &pu;
        }
        let mut lo = 0usize;
        let mut hi = n - 1;
        let mut dep = 0u32;
        let mut path = 1u64;
        while lo < hi && pq[lo] == 0 {
            lo += 1;
        }
        while hi > lo && pq[hi] == 0 {
            hi -= 1;
        }
        while lo < hi {
            let mut tot = 0u64;
            let mut acc = 0u64;
            let mut left = 0u64;
            let mut best = u64::MAX;
            let mut ss = lo;
            for i in lo..=hi {
                tot += pq[i];
            }
            if mid {
                ss = lo + (hi - lo) / 2;
                for i in lo..=ss {
                    left += pq[i];
                }
            } else {
                for i in lo..hi {
                    acc += pq[i];
                    let dd = (acc * 2).abs_diff(tot);
                    if dd < best {
                        best = dd;
                        ss = i;
                        left = acc;
                    }
                }
            }
            let p1 = Self::ratio16(tot - left, tot);
            let xi = if self.xin {
                ac.map(|c| Self::cum_p1(c, lo as u32, ss as u32, hi as u32))
                    .unwrap_or(0)
            } else {
                0
            };
            if dsel >= 0 {
                self.q.d.sel[dsel as usize] = ph2(base, dep.min(7) as u64);
            }
            self.q.d.apm[0] = ph2(base, path);
            let bit = self.xbit0(s, v as usize > ss, p1, ph2(base, path), xi);
            if bit {
                lo = ss + 1;
            } else {
                hi = ss;
            }
            while lo < hi && pq[lo] == 0 {
                lo += 1;
            }
            while hi > lo && pq[hi] == 0 {
                hi -= 1;
            }
            path = ph2(path, u64::from(bit));
            dep += 1;
        }
        lo as u32
    }

    fn xutree(&mut self, s: &mut Balrogg, v: u32, n: u32, base: u64, ap: Option<&OpaPri>) -> u32 {
        let ac = self.apcum(ap, n);
        let ac = if !self.xin && !self.pri { None } else { ac };
        if ac.is_none() && self.ncmax == 0 {
            return self.q.utree(v, n, base, &self.tables, &mut s.core);
        }
        let mut lo = 0u32;
        let mut hi = n;
        let mut path = 1u64;
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            self.q.d.apm[0] = ph2(base, path);
            let p1 = ((hi - mid) as u64 * 65536 / (hi - lo) as u64) as u32;
            let a1 = ac
                .map(|c| Self::cum_p1(c, lo, mid - 1, hi - 1))
                .unwrap_or(0);
            let bit = self.xbit(s, v >= mid, p1, ph2(base, path), a1);
            if bit {
                lo = mid;
            } else {
                hi = mid;
            }
            path = ph2(path, u64::from(bit));
        }
        lo
    }
}

impl Opa {
    fn cx(&mut self, h: u64) {
        let n = self.q.d.ncx;
        if n < super::acm::NCX {
            self.q.d.cx[n] = h;
            self.q.d.ncx = n + 1;
        }
    }

    fn cxp(&mut self, k: usize, h: u64) {
        if (self.spm >> (k - 1)) & 1 != 0 {
            self.cx(h);
        }
    }

    fn lap_pmf(fs0: u32, decay: i32, pm: &mut [u64; 41]) {
        pm[0] = fs0 as u64;
        let mut fs = (((32768 - 2 * 16 - fs0 as i32) as u32 * (16384 - decay) as u32) >> 15) + 1;
        for k in 1..=40 {
            pm[k] = fs as u64;
            if fs > 1 {
                fs = (((2 * fs - 2) * decay as u32) >> 15) + 1;
            }
        }
    }

    fn dyn_est(&mut self, s: &Balrogg, cur: &mut FState, b: usize) -> i32 {
        if cur.dynfs != s.ctx.fstart {
            let mut l = [[0i32; PB]; 2];
            for j in 0..2 {
                for i in 0..PB {
                    l[j][i] = fdiv(cur.e[j][i] as i64, (1 << (EQ - 8)) as i64) as i32;
                }
            }
            dynest(
                &l[0],
                &l[1],
                if cur.c == 2 { 2 } else { 1 },
                s.ctx.bstart,
                s.ctx.bend,
                s.ctx.lm,
                &mut cur.dest,
            );
            cur.dynfs = s.ctx.fstart;
        }
        cur.dest[b] as i32
    }

    fn code_coarse(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        p2: &FState,
        op: &mut Op,
        b: usize,
        c: usize,
        dec: bool,
        ap: Option<&OpaPri>,
    ) -> i32 {
        let v = if dec { 0 } else { op.v };
        let lm = s.ctx.lm;
        let pred = Self::cpred(&self.eold, cur, self.prev[c], b, c, lm);
        let r0 = fq((cur.eo[c][b] - pred) as i64, 1 << EQ, 6);
        let r1 = if b != 0 {
            fq(
                cur.e[c][b - 1] as i64 - cur.eo[c][b - 1] as i64 + cur.eo[c][b] as i64
                    - pred as i64,
                1 << EQ,
                6,
            )
        } else {
            9
        };
        let pq0 = qb(prev.qi[c][b], 4);
        let pb1 = if b != 0 { qb(cur.qi[c][b - 1], 4) } else { 9 };
        let pb2 = if b > 1 { qb(cur.qi[c][b - 2], 4) } else { 9 };
        let oc = if c != 0 { qb(cur.qi[0][b], 4) } else { 9 };
        let eo = fq(cur.eo[c][b] as i64, 2 << EQ, 10);
        let lr = if c != 0 {
            fq(cur.e[0][b] as i64 - cur.eo[1][b] as i64, 1 << EQ, 6)
        } else {
            9
        };
        self.q.d.ty = D_COARSE;
        if op.kind != OpKind::Laplace {
            const SP: [u64; 3] = [2, 1, 1];
            self.q.d.ncx = 0;
            self.cx(ph3(op.site as u64, b as u64, 1));
            self.cx(ph4(op.site as u64, r0 as u64, cur.intra as u64, 2));
            self.cx(ph4(op.site as u64, b as u64, pq0 as u64, 3));
            self.cx(ph4(op.site as u64, oc as u64, r0 as u64, 4));
            Self::sel_set(
                &mut self.q.d,
                ph2(op.site as u64, 1),
                ph2(op.site as u64, r0 as u64),
                ph2(op.site as u64, b as u64),
                ph2(op.site as u64, oc as u64),
                1,
            );
            self.q.d.apm[1] = ph3(op.site as u64, r0 as u64, b as u64);
            if op.kind == OpKind::Logp {
                return i32::from(self.xbit(s, v != 0, 32768, 0x51, self.apbit(ap)));
            }
            return self.xqtree(s, v as u32, &SP, 3, 0x52, 5, false, ap) as i32;
        }
        let mut pm = [0u64; 41];
        Self::lap_pmf(op.aux, op.ftb as i32, &mut pm);
        let mut ac: Option<&[u32]> = None;
        let mut an = 0usize;
        if let Some(a) = ap {
            if a.kind == 2 && a.n >= 4 && a.n % 2 == 0 {
                ac = Some(&a.cum);
                an = a.n;
            }
        }
        self.q.d.ncx = 0;
        self.cx(ph5(b as u64, c as u64, cur.intra as u64, lm as u64, 1));
        self.cx(ph6(
            b as u64,
            c as u64,
            cur.intra as u64,
            lm as u64,
            r0 as u64,
            2,
        ));
        self.cx(ph4(r0 as u64, r1 as u64, cur.intra as u64, 3));
        self.cx(ph5(b as u64, pq0 as u64, pb1 as u64, c as u64, 4));
        self.cx(ph5(c as u64, oc as u64, r0 as u64, lr as u64, 5));
        self.cx(ph5(
            r0 as u64,
            eo as u64,
            cur.intra as u64,
            u64::from(b > 10),
            6,
        ));
        let q3 = if b > 2 { qb(cur.qi[c][b - 3], 4) } else { 9 };
        self.cx(ph5(pb1 as u64, pb2 as u64, q3 as u64, c as u64, 7));
        self.cx(ph6(
            b as u64,
            r0 as u64,
            pq0 as u64,
            oc as u64,
            cur.intra as u64,
            8,
        ));
        self.cx(ph5(
            lbkt(cur.flen) as u64,
            cur.trans as u64,
            lm as u64,
            (b >> 2) as u64,
            9,
        ));
        self.cx(ph5(
            b as u64,
            pq0 as u64,
            qb(p2.qi[c][b], 4) as u64,
            r0 as u64,
            10,
        ));
        let oc2 = if c != 0 {
            qb(prev.qi[1][b] - prev.qi[0][b], 3)
        } else {
            9
        };
        self.cx(ph5(b as u64, oc as u64, oc2 as u64, r0 as u64, 11));
        self.cx(ph4(r0 as u64, r1 as u64, pb1 as u64, 12));
        self.cx(ph5(
            b as u64,
            fq(cur.eo[c][b] as i64 - prev.eo[c][b] as i64, 1 << EQ, 5) as u64,
            r0 as u64,
            cur.intra as u64,
            13,
        ));
        let nb = if b < PB - 1 {
            fq(cur.eo[c][b + 1] as i64 - cur.eo[c][b] as i64, 1 << EQ, 5)
        } else {
            9
        };
        self.cx(ph6(
            b as u64, c as u64, nb as u64, r0 as u64, pb1 as u64, 14,
        ));
        Self::sel_set(
            &mut self.q.d,
            ph3(b as u64, c as u64, cur.intra as u64),
            ph2(r0 as u64, r1 as u64),
            ph3(pb1 as u64, oc as u64, cur.intra as u64),
            ph2(pq0 as u64, b as u64),
            ph2(lr as u64, r0 as u64),
        );
        self.q.d.apm[1] = ph4(b as u64, r0 as u64, cur.intra as u64, oc as u64);
        let mut tot = pm[0];
        for j in 1..=40 {
            tot += 2 * pm[j];
        }
        let nz = ac.map(|c| Self::lap_nz(c, an)).unwrap_or(0);
        let bit = self.xbit(s, v != 0, Self::ratio16(tot - pm[0], tot), 0x100, nz);
        if !bit {
            return 0;
        }
        let negp = ac.map(|c| Self::lap_neg(c, an)).unwrap_or(0);
        let sg = self.xbit(s, v < 0, 32768, 0x101, negp);
        let mut mag = 1;
        let mut tot2 = (tot - pm[0]) / 2;
        let mut jj = if dec { 0 } else { v.abs() };
        loop {
            if mag >= 24 {
                break;
            }
            let gt = ac.map(|c| Self::lap_gt(c, an, mag)).unwrap_or(0);
            let bit = self.xbit(
                s,
                if dec { false } else { jj > mag },
                Self::ratio16(tot2 - pm[mag as usize], tot2),
                (0x110 + mag) as u64,
                gt,
            );
            if !bit {
                break;
            }
            tot2 -= pm[mag as usize];
            mag += 1;
        }
        let _ = jj;
        if mag >= 24 {
            mag = 24
                + self.xutree(
                    s,
                    if dec { 0 } else { (jj - 24) as u32 },
                    1 << 12,
                    0x1F0,
                    None,
                ) as i32;
        }
        let _ = &mut jj;
        if sg {
            -mag
        } else {
            mag
        }
    }

    fn lap_nz(c: &[u32], n: usize) -> u32 {
        let w = (n - 2) / 2;
        Self::p16((c[n] - (c[w + 1] - c[w])) as u64, c[n] as u64)
    }

    fn lap_neg(c: &[u32], n: usize) -> u32 {
        let w = (n - 2) / 2;
        let e = (c[n] - c[n - 1]) / 2;
        let ng = c[w] as u64 + e as u64;
        Self::p16(ng, ng + (c[2 * w + 1] - c[w + 1]) as u64 + e as u64)
    }

    fn lap_gt(c: &[u32], n: usize, g: i32) -> u32 {
        let w = ((n - 2) / 2) as i32;
        if g > w {
            return 0;
        }
        let rem = c[n] as u64 - (c[(w + g) as usize] - c[(w - g + 1) as usize]) as u64;
        let at = (c[(w + g + 1) as usize] - c[(w + g) as usize]) as u64
            + (c[(w - g + 1) as usize] - c[(w - g) as usize]) as u64;
        Self::p16(rem - at, rem)
    }

    fn code_fine(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        op: &mut Op,
        b: usize,
        c: usize,
        dec: bool,
        ap: Option<&OpaPri>,
    ) -> i32 {
        let nb = op.ftb as i32;
        let v = if dec { 0 } else { op.v };
        let frac = (cur.eo[c][b] - cur.e[c][b] + (1 << (EQ - 1))) as i64;
        let mut imp = fdiv(frac * (1 << nb), (1 << EQ) as i64) as i32;
        let dlt = fq(cur.eo[c][b] as i64 - cur.e[c][b] as i64, 1 << (EQ - 2), 6);
        let pfv = if prev.fn_[c][b] == nb {
            prev.fv[c][b]
        } else {
            -1
        };
        let ofv = if c != 0 && cur.fn_[0][b] == nb {
            cur.fv[0][b]
        } else {
            -1
        };
        let bfv = if b != 0 && cur.fn_[c][b - 1] != 0 {
            cur.fv[c][b - 1] * 8 / (1 << cur.fn_[c][b - 1])
        } else {
            -1
        };
        let sub = fq(
            frac * (1 << nb) - (imp as i64) * (1 << EQ) - (1 << (EQ - 1)),
            1 << (EQ - 2),
            2,
        );
        imp = qb(imp, 1 << nb);
        self.q.d.ty = D_FINE;
        self.q.d.ncx = 0;
        self.cx(ph4(b as u64, c as u64, nb as u64, 1));
        self.cx(ph4(nb as u64, imp as u64, dlt as u64, 2));
        self.cx(ph5(b as u64, nb as u64, imp as u64, c as u64, 3));
        self.cx(ph4(nb as u64, pfv as u64, imp as u64, 4));
        self.cx(ph5(nb as u64, ofv as u64, imp as u64, c as u64, 5));
        self.cx(ph5(nb as u64, qb(cur.qi[c][b], 3) as u64, imp as u64, 0, 6));
        self.cx(ph5(nb as u64, bfv as u64, imp as u64, 0, 7));
        let lr = if c != 0 {
            fq(cur.e[0][b] as i64 - cur.e[1][b] as i64, 1 << (EQ - 1), 8)
        } else {
            99
        };
        self.cx(ph5(nb as u64, ofv as u64, lr as u64, 0, 8));
        self.cx(ph5(nb as u64, imp as u64, sub as u64, dlt as u64, 9));
        self.cx(ph6(
            b as u64, nb as u64, pfv as u64, ofv as u64, imp as u64, 10,
        ));
        Self::sel_set(
            &mut self.q.d,
            ph2(nb as u64, imp as u64),
            ph3(b as u64, nb as u64, c as u64),
            ph3(nb as u64, ofv as u64, 1),
            ph3(nb as u64, pfv as u64, 2),
            ph3(nb as u64, dlt as u64, 3),
        );
        self.q.d.apm[1] = ph4(nb as u64, imp as u64, ofv as u64, dlt as u64);
        self.xutree(s, v as u32, 1u32 << nb, ph2(0xF1, nb as u64), ap) as i32
    }

    fn code_final(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        op: &mut Op,
        b: usize,
        c: usize,
        dec: bool,
        ap: Option<&OpaPri>,
    ) -> i32 {
        let v = if dec { 0 } else { op.v };
        let fqb = s.ctx.fq[b];
        let dq = fq(
            (cur.eo[c][b] - cur.e[c][b]) as i64 * (2 << fqb),
            1 << (EQ - 2),
            8,
        );
        let ov = if c != 0 { cur.fz[0][b] } else { 9 };
        self.q.d.ty = D_FINAL;
        self.q.d.ncx = 0;
        self.cx(ph3(b as u64, c as u64, 1));
        self.cx(ph3(dq as u64, fqb as u64, 2));
        self.cx(ph4(b as u64, dq as u64, c as u64, 3));
        self.cx(ph4(ov as u64, dq as u64, fqb as u64, 4));
        self.cx(ph4(prev.fz[c][b] as u64, dq as u64, b as u64, 5));
        self.cx(ph4(s.ctx.fpri[b] as u64, fqb as u64, dq as u64, 6));
        self.cx(ph4(
            cur.fn_[c][b] as u64,
            if cur.fn_[c][b] != 0 {
                (cur.fv[c][b] & 7) as u64
            } else {
                0
            },
            fqb as u64,
            7,
        ));
        self.cx(ph5(
            b as u64,
            cur.fn_[c][b] as u64,
            if cur.fn_[c][b] != 0 {
                (cur.fv[c][b] & 7) as u64
            } else {
                0
            },
            c as u64,
            8,
        ));
        self.cx(ph5(
            dq as u64,
            cur.fn_[c][b] as u64,
            if cur.fn_[c][b] != 0 {
                (cur.fv[c][b] & 3) as u64
            } else {
                0
            },
            ov as u64,
            9,
        ));
        Self::sel_set(
            &mut self.q.d,
            ph2(dq as u64, fqb as u64),
            ph2(b as u64, c as u64),
            ph2(ov as u64, dq as u64),
            ph2(s.ctx.fpri[b] as u64, fqb as u64),
            7,
        );
        self.q.d.apm[1] = ph3(dq as u64, ov as u64, fqb as u64);
        i32::from(self.xbit(s, v != 0, 32768, 0xF7, self.apbit(ap)))
    }

    fn heap(dep: i32, off: i32, w: i32) -> i32 {
        let ww = w >> dep;
        if dep > 5 || ww <= 0 {
            63
        } else {
            (1 << dep) + off / ww
        }
    }

    fn code_theta(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        p2: &FState,
        op: &mut Op,
        b: usize,
        dec: bool,
        ap: Option<&OpaPri>,
    ) -> i32 {
        let mut qn = op.nsym as i32 - 1;
        let mode = op.ftb as i32;
        let n = op.aux as i32;
        let v = if dec { 0 } else { op.v };
        let st = i32::from(op.stereo);
        let role = if st != 0 { 4 } else { s.ctx.pvqrole & 3 };
        let w = Self::band_n(cur, b);
        let hp = if st != 0 {
            0
        } else {
            Self::heap(s.ctx.pdep, s.ctx.pvqoff, w)
        };
        let pth = prev.th[b][role as usize][hp as usize] as i32 - 1;
        let pth2 = p2.th[b][role as usize][hp as usize] as i32 - 1;
        let nth = if b != 0 {
            cur.th[b - 1][role as usize][if st != 0 { 0 } else { 1 }] as i32 - 1
        } else {
            -1
        };
        let part = if st == 0 && role < 4 {
            cur.th[b][(role ^ 1) as usize][hp as usize] as i32 - 1
        } else {
            -1
        };
        let pq_ = if pth < 0 {
            -1
        } else {
            (pth * qn + 8192) / 16384
        };
        let pq2 = if pth2 < 0 {
            -1
        } else {
            (pth2 * qn + 8192) / 16384
        };
        let nq = if nth < 0 {
            -1
        } else {
            (nth * qn + 8192) / 16384
        };
        let acm_ = if part < 0 {
            -1
        } else {
            (part * qn + 8192) / 16384
        };
        let tilt = if b > 0 && b < PB - 1 {
            fq(
                cur.e[0][b + 1] as i64 - cur.e[0][b - 1] as i64,
                1 << (EQ - 1),
                6,
            )
        } else {
            9
        };
        let lrd = if cur.c == 2 {
            fq(cur.e[0][b] as i64 - cur.e[1][b] as i64, 1 << (EQ - 1), 8)
        } else {
            99
        };
        let bpb = lbkt(s.ctx.pb / if n > 0 { n } else { 1 });
        let de = fq(cur.e[0][b] as i64 - cur.eo[0][b] as i64, 1 << (EQ - 1), 6);
        qn = qn.clamp(0, 258);
        let mut pmf = [0u64; 260];
        for i in 0..=qn {
            pmf[i as usize] = if mode == 0 {
                if i <= qn / 2 {
                    3
                } else {
                    1
                }
            } else if mode == 2 {
                if i <= qn / 2 {
                    i as u64 + 1
                } else {
                    (qn + 1 - i) as u64
                }
            } else {
                1
            };
        }
        self.q.d.ty = if st != 0 { D_THST } else { D_THMONO };
        self.q.d.ncx = 0;
        self.cx(ph4(st as u64, mode as u64, qn as u64, 1));
        self.cx(ph5(st as u64, qn as u64, b as u64, s.ctx.pdep as u64, 2));
        self.cx(ph4(qn as u64, pq_ as u64, st as u64, 3));
        self.cx(ph5(qn as u64, pq_ as u64, pq2 as u64, st as u64, 4));
        self.cx(ph4(qn as u64, nq as u64, st as u64, 5));
        self.cx(ph5(qn as u64, acm_ as u64, role as u64, st as u64, 6));
        self.cx(ph5(
            qn as u64,
            tilt as u64,
            s.ctx.p_b as u64,
            cur.trans as u64,
            7,
        ));
        self.cx(ph5(qn as u64, lrd as u64, st as u64, b as u64, 8));
        self.cx(ph5(qn as u64, bpb as u64, n as u64, st as u64, 9));
        self.cx(ph6(
            qn as u64,
            pq_ as u64,
            b as u64,
            st as u64,
            s.ctx.pdep as u64,
            10,
        ));
        self.cx(ph5(qn as u64, de as u64, pq_ as u64, st as u64, 11));
        self.cx(ph5(
            qn as u64,
            s.ctx.tfc as u64,
            s.ctx.p_b as u64,
            s.ctx.pdep as u64,
            12,
        ));
        self.cx(ph6(
            qn as u64, nq as u64, pq_ as u64, lrd as u64, st as u64, 13,
        ));
        self.cx(ph5(qn as u64, hp as u64, role as u64, b as u64, 14));
        let (ps, os) = if st != 0 {
            (
                Self::shareb(
                    Self::mass(prev, 1, b, 0, 1, 1),
                    Self::mass(prev, 0, b, 0, 1, 1),
                ),
                Self::shareb(Self::mass(p2, 1, b, 0, 1, 1), Self::mass(p2, 0, b, 0, 1, 1)),
            )
        } else {
            let r0 = s.ctx.pvqoff;
            let r1 = s.ctx.pvqoff + n;
            let r2 = s.ctx.pvqoff + 2 * n;
            let ps = Self::shareb(
                Self::mass(prev, role, b, r0, r1, w),
                Self::mass(prev, role, b, r1, r2, w),
            ) + i32::from(prev.lm != cur.lm) * 16;
            let os = if cur.hy[(role ^ 1) as usize][b] {
                Self::shareb(
                    Self::mass(cur, role ^ 1, b, r0, r1, w),
                    Self::mass(cur, role ^ 1, b, r1, r2, w),
                )
            } else {
                15
            };
            (ps, os)
        };
        self.cx(ph5(qn as u64, ps as u64, st as u64, s.ctx.pdep as u64, 15));
        self.cx(ph5(qn as u64, os as u64, st as u64, ps as u64, 16));
        self.cx(ph6(
            qn as u64,
            ps as u64,
            pq_ as u64,
            st as u64,
            cur.trans as u64,
            17,
        ));
        if st == 0 {
            let r0 = s.ctx.pvqoff;
            let r1 = s.ctx.pvqoff + n;
            let r2 = s.ctx.pvqoff + 2 * n;
            let a = Self::mass(prev, role, b, r0, r1, w);
            let c2 = Self::mass(p2, role, b, r0, r1, w);
            let e = Self::mass(prev, role, b, r1, r2, w);
            let e2 = Self::mass(p2, role, b, r1, r2, w);
            self.cx(ph5(
                qn as u64,
                Self::shareb(a.max(0) + c2.max(0), e.max(0) + e2.max(0)) as u64,
                s.ctx.pdep as u64,
                s.ctx.p_b as u64,
                18,
            ));
        }
        Self::sel_set(
            &mut self.q.d,
            ph3(st as u64, qn as u64, s.ctx.pdep as u64),
            ph3(qn as u64, pq_ as u64, 1),
            ph3(qn as u64, nq as u64, 2),
            ph3(b as u64, st as u64, 3),
            ph3(qn as u64, lrd as u64, tilt as u64),
        );
        self.q.d.apm[1] = ph5(qn as u64, pq_ as u64, ps as u64, st as u64, 0x33);
        self.q.d.sel[6] = ph3(qn as u64, st as u64, mode as u64);
        if std::env::var_os("OADBG").is_some() {
            let d = &self.q.d;
            let mut line = format!("TC op={} ty={} ncx={}", self.q.trace_op, d.ty, d.ncx);
            for i in 0..d.ncx {
                line.push_str(&format!(" {:x}", d.cx[i]));
            }
            line.push_str(" sel");
            for i in 0..7 {
                line.push_str(&format!(" {:x}", d.sel[i]));
            }
            line.push_str(&format!(
                " apm {:x} {:x} {:x}",
                d.apm[0], d.apm[1], d.apm[2]
            ));
            eprintln!("{line}");
        }
        let out = self.xqtree(
            s,
            v as u32,
            &pmf,
            qn as usize + 1,
            ph3(0x7E, st as u64, qn as u64),
            5,
            st == 0,
            ap,
        );
        cur.th[b][role as usize][hp as usize] =
            (1 + out as i32 * 16384 / if qn > 0 { qn } else { 1 }) as i16;
        out as i32
    }

    fn shareb(l: i32, r: i32) -> i32 {
        if l < 0 || r < 0 {
            return 15;
        }
        if l + r <= 0 {
            return 14;
        }
        (16 * l + (l + r)) / (2 * (l + r))
    }

    fn kb(k: i32) -> i32 {
        if k < 8 {
            k
        } else {
            8 + lbkt(k)
        }
    }
}

fn ph4(a: u64, b: u64, c: u64, d: u64) -> u64 {
    ph2(ph3(a, b, c), d)
}

fn ph5(a: u64, b: u64, c: u64, d: u64, e: u64) -> u64 {
    ph2(ph4(a, b, c, d), e)
}

fn ph6(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> u64 {
    ph2(ph5(a, b, c, d, e), f)
}

impl Opa {
    fn ysg(f: &FState, role: i32, b: usize, j: i32) -> i32 {
        if !f.hy[role as usize][b] || j < 0 || j >= Self::band_n(f, b) {
            return 3;
        }
        let v = f.y[role as usize][((EB[b] << f.lm) + j) as usize];
        if v > 0 {
            1
        } else if v < 0 {
            2
        } else {
            0
        }
    }

    fn code_sign(
        &mut self,
        s: &mut Balrogg,
        cur: &FState,
        prev: &FState,
        g: &Pvs,
        pos: i32,
        mg: i32,
        mut neg: bool,
    ) -> bool {
        let pps = if prev.lm == g.lm {
            Self::ysg(prev, g.role, g.b as usize, pos)
        } else {
            3
        };
        let ops = if g.pavail {
            Self::ysg(cur, g.prole, g.b as usize, pos)
        } else {
            3
        };
        let dist = lbkt(pos - self.lastsgd);
        let ob = if g.bb > 1 { pos % g.bb } else { 0 };
        self.q.d.ty = D_SIGN;
        self.q.d.ncx = 0;
        self.cx(ph2(0x5A, 1));
        self.cx(ph4(self.lastsg as u64, dist as u64, mg.min(2) as u64, 2));
        self.cx(ph4(pps as u64, u64::from(mg > 1), self.lastsg as u64, 3));
        self.cx(ph4(ops as u64, g.role as u64, u64::from(mg > 1), 4));
        self.cx(ph5(g.b as u64, (pos & 1) as u64, ob as u64, g.bb as u64, 5));
        self.cx(ph5(
            pps as u64,
            ops as u64,
            self.lastsg as u64,
            g.role as u64,
            6,
        ));
        self.cx(ph5(
            self.lastsg as u64,
            dist as u64,
            g.bb as u64,
            Self::kb(g.k) as u64,
            7,
        ));
        Self::sel_set(
            &mut self.q.d,
            ph2(self.lastsg as u64, dist as u64),
            ph2(pps as u64, ops as u64),
            ph2(g.b as u64, g.role as u64),
            ph2(g.bb as u64, u64::from(mg > 1)),
            9,
        );
        self.q.d.apm[1] = ph3(pps as u64, ops as u64, self.lastsg as u64);
        self.q.d.apm[0] = 0x5A;
        self.cx(ph6(
            mg.min(3) as u64,
            self.lastsg as u64,
            ((pos - g.base) * 4 / g.n) as u64,
            g.bb as u64,
            s.ctx.spread as u64,
            8,
        ));
        let nb = if prev.lm == g.lm {
            Self::ysg(prev, g.role, g.b as usize, pos - 1) * 4
                + Self::ysg(prev, g.role, g.b as usize, pos + 1)
        } else {
            99
        };
        self.cx(ph6(pps as u64, nb as u64, self.lastsg as u64, 0, 0, 9));
        if std::env::var_os("OADBG").is_some() {
            let d = &self.q.d;
            let mut line = format!(
                "TS op={} pos={} mg={} ty={} ncx={}",
                self.q.trace_op, pos, mg, d.ty, d.ncx
            );
            for i in 0..d.ncx {
                line.push_str(&format!(" {:x}", d.cx[i]));
            }
            line.push_str(" sel");
            for i in 0..7 {
                line.push_str(&format!(" {:x}", d.sel[i]));
            }
            line.push_str(&format!(
                " apm {:x} {:x} {:x}",
                d.apm[0], d.apm[1], d.apm[2]
            ));
            eprintln!("{line}");
        }
        neg = self.xbit(s, neg, 32768, 0x5A, 0);
        self.lastsg = if neg { 2 } else { 1 };
        self.lastsgd = pos;
        neg
    }

    #[allow(clippy::too_many_arguments)]
    fn pv_tree(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        p2: &FState,
        g: &mut Pvs,
        off: i32,
        n: i32,
        k: i32,
        dep: i32,
        par: i32,
        sk: i32,
        bp: i32,
        y: &mut [i32],
        dec: bool,
        ap: Option<&OpaPri>,
    ) {
        if k == 0 {
            for i in 0..n {
                y[(off + i) as usize] = 0;
            }
            return;
        }
        if n == 1 {
            let neg = self.code_sign(
                s,
                cur,
                prev,
                g,
                g.base + off,
                k,
                if dec { false } else { y[off as usize] < 0 },
            );
            y[off as usize] = if neg { -k } else { k };
            return;
        }
        let n1 = n >> 1;
        let n2 = n - n1;
        assert!(k < VK as i32 && n < VN as i32);
        let mut lg = [0i32; VK + 1];
        let mut mx = i32::MIN;
        for i in 0..=k {
            lg[i as usize] = self.lv(n1, i) + self.lv(n2, k - i);
            mx = mx.max(lg[i as usize]);
        }
        let mut pmf = [0u64; VK + 1];
        for i in 0..=k {
            pmf[i as usize] = self.xmass(mx - lg[i as usize]);
        }
        if std::env::var_os("OADBG").is_some() {
            let mut line = format!("PM op={} dep={} n={} k={}", self.q.trace_op, dep, n, k);
            for i in 0..=k {
                line.push_str(&format!(" {}:{}", pmf[i as usize], lg[i as usize]));
            }
            line.push_str(" lv");
            for i in 0..=k {
                line.push_str(&format!(" {}+{}", self.lv(n1, i), self.lv(n2, k - i)));
            }
            eprintln!("{line}");
        }
        let mut k1 = 0;
        if !dec {
            for i in 0..n1 {
                k1 += y[(off + i) as usize].abs();
            }
        }
        let lo = g.base + off;
        let md = lo + n1;
        let hi = lo + n;
        let w = g.w;
        let ps = Self::shareb(
            Self::mass(prev, g.role, g.b as usize, lo, md, w),
            Self::mass(prev, g.role, g.b as usize, md, hi, w),
        ) + if prev.lm == g.lm { 0 } else { 16 };
        let ps2 = Self::shareb(
            Self::mass(p2, g.role, g.b as usize, lo, md, w),
            Self::mass(p2, g.role, g.b as usize, md, hi, w),
        );
        let os = if g.pavail {
            Self::shareb(
                Self::mass(cur, g.prole, g.b as usize, lo, md, w),
                Self::mass(cur, g.prole, g.b as usize, md, hi, w),
            )
        } else {
            15
        };
        let kbk = Self::kb(k);
        let nb = lbkt(n);
        let rp = lo * 8 / w;
        let dp = dep.min(6);
        let pk = if par < 0 { 15 } else { par };
        let lh = self.hist[dp as usize];
        self.q.d.ty = D_SPLIT;
        self.q.d.ncx = 0;
        self.cxp(1, ph4(n1 as u64, n2 as u64, k as u64, 1));
        self.cxp(
            2,
            ph6(n1 as u64, n2 as u64, k as u64, g.b as u64, g.lm as u64, 2),
        );
        self.cxp(
            3,
            ph6(nb as u64, kbk as u64, dp as u64, rp as u64, g.bb as u64, 3),
        );
        self.cxp(4, ph5(n1 as u64, n2 as u64, k as u64, ps as u64, 4));
        self.cxp(5, ph5(n1 as u64, n2 as u64, k as u64, os as u64, 5));
        self.cxp(6, ph5(nb as u64, kbk as u64, ps as u64, os as u64, 6));
        self.cxp(
            7,
            ph5(
                n1 as u64,
                n2 as u64,
                k as u64,
                if g.bb > 1 { 99 } else { g.tilt } as u64,
                7,
            ),
        );
        self.cxp(8, ph5(n1 as u64, n2 as u64, k as u64, pk as u64, 8));
        self.cxp(9, ph5(nb as u64, kbk as u64, lh as u64, dp as u64, 9));
        self.cxp(
            10,
            ph6(
                nb as u64,
                kbk as u64,
                ps as u64,
                ps2 as u64,
                g.role as u64,
                10,
            ),
        );
        self.cxp(
            11,
            ph6(
                n1 as u64,
                n2 as u64,
                k as u64,
                g.bpb as u64,
                s.ctx.tfc as u64,
                11,
            ),
        );
        self.cxp(
            12,
            ph6(
                nb as u64,
                kbk as u64,
                g.de as u64,
                g.eq as u64,
                dp as u64,
                12,
            ),
        );
        self.cxp(
            13,
            ph6(
                n1 as u64,
                n2 as u64,
                k as u64,
                g.b as u64,
                g.role as u64,
                13,
            ),
        );
        self.cxp(
            14,
            ph6(nb as u64, kbk as u64, rp as u64, g.b as u64, ps as u64, 14),
        );
        self.cxp(
            15,
            ph6(n1 as u64, n2 as u64, k as u64, os as u64, ps as u64, 15),
        );
        self.cxp(
            16,
            ph5(nb as u64, kbk as u64, s.ctx.spread as u64, g.bb as u64, 16),
        );
        let mut vh = 0u64;
        if prev.lm == g.lm && prev.hy[g.role as usize][g.b as usize] {
            let base = (EB[g.b as usize] << g.lm) + lo;
            vh = 1u64;
            for i in 0..n.min(PBIN as i32 - base) {
                vh = ph2(vh, prev.y[g.role as usize][(base + i) as usize] as u64);
            }
        }
        self.cxp(17, ph5(n1 as u64, n2 as u64, k as u64, vh, 17));
        self.cxp(
            18,
            ph5(
                n1 as u64,
                n2 as u64,
                k as u64,
                if sk < 0 { 99 } else { sk.min(15) } as u64,
                18,
            ),
        );
        self.cxp(
            19,
            ph6(
                nb as u64,
                kbk as u64,
                (k * 8 / g.k) as u64,
                dp as u64,
                ps as u64,
                19,
            ),
        );
        self.cxp(
            20,
            ph6(
                nb as u64,
                kbk as u64,
                qb(g.k - prev.kband[g.role as usize][g.b as usize], 4) as u64,
                ps as u64,
                u64::from(prev.hy[g.role as usize][g.b as usize]),
                20,
            ),
        );
        self.cxp(
            21,
            ph6(
                n1 as u64,
                n2 as u64,
                k as u64,
                pk as u64,
                if sk < 0 { 99 } else { sk.min(7) } as u64,
                21,
            ),
        );
        let gp = if (2..16).contains(&dep) {
            g.sh[(dep - 2) as usize]
        } else {
            15
        };
        let cc = if g.nsp != 0 {
            (8 * g.conc / g.nsp) >> 12
        } else {
            9
        };
        let a = Self::mass(prev, g.role, g.b as usize, lo, md, w);
        let a2 = Self::mass(p2, g.role, g.b as usize, lo, md, w);
        let e = Self::mass(prev, g.role, g.b as usize, md, hi, w);
        let e2 = Self::mass(p2, g.role, g.b as usize, md, hi, w);
        let p12 = Self::shareb(
            if a < 0 { a } else { a + a2.max(0) },
            if e < 0 { e } else { e + e2.max(0) },
        );
        self.cxp(
            22,
            ph6(nb as u64, kbk as u64, pk as u64, gp as u64, dp as u64, 22),
        );
        self.cxp(
            23,
            ph6(nb as u64, kbk as u64, cc as u64, pk as u64, dp as u64, 23),
        );
        self.cxp(24, ph5(n1 as u64, n2 as u64, k as u64, p12 as u64, 24));
        self.cxp(
            25,
            ph6(n1 as u64, n2 as u64, k as u64, cc as u64, pk as u64, 25),
        );
        Self::sel_set(
            &mut self.q.d,
            ph3(dp as u64, kbk as u64, nb as u64),
            ph3(ps as u64, kbk as u64, 1),
            ph3(os as u64, kbk as u64, 2),
            ph3(g.b as u64, dp as u64, 3),
            ph3(pk as u64, lh as u64, 4),
        );
        self.q.d.apm[1] = ph5(n1 as u64, n2 as u64, k as u64, ps as u64, os as u64);
        self.q.d.sel[6] = ph3(n1 as u64, n2 as u64, k as u64);
        if std::env::var_os("OADBG").is_some() {
            let d = &self.q.d;
            let mut line = format!(
                "TP op={} dep={} n={} k={} ty={} ncx={} plm={} glm={} phy={}",
                self.q.trace_op,
                dep,
                n,
                k,
                d.ty,
                d.ncx,
                prev.lm,
                g.lm,
                i32::from(prev.hy[g.role as usize][g.b as usize])
            );
            for i in 0..d.ncx {
                line.push_str(&format!(" {:x}", d.cx[i]));
            }
            line.push_str(" sel");
            for i in 0..7 {
                line.push_str(&format!(" {:x}", d.sel[i]));
            }
            line.push_str(&format!(
                " apm {:x} {:x} {:x}",
                d.apm[0], d.apm[1], d.apm[2]
            ));
            eprintln!("{line}");
        }
        let mut acp = None;
        if let Some(a) = ap {
            if a.split {
                let mut bx = Blx {
                    o: [usize::MAX; 3],
                    r: [0; 3],
                    nt: 0,
                    ix: [0; 3],
                    row: 0,
                    ws: 0,
                    f: [Vec::new(), Vec::new(), Vec::new()],
                    cum: [0; super::cwrs::CW_N + 3],
                };
                let _ = s.bl_cum(dep, n, k, s.pvq_off + off, n1, bp, &mut bx);
                let cum = bx.cum[..k as usize + 2].to_vec();
                self.ap_blx = Some(bx);
                acp = Some(OpaPri {
                    kind: 2,
                    p1: 0,
                    cum,
                    n: k as usize + 1,
                    split: false,
                });
            }
        }
        if std::env::var_os("OADBG").is_some() && n == 2 && k == 7 {
            let mut line = format!("AC dep={} n={} k={}", dep, n, k);
            if let Some(a) = acp.as_ref() {
                for i in 0..=k as usize + 1 {
                    line.push_str(&format!(" {}", a.cum[i]));
                }
            }
            eprintln!("{line}");
        }
        let apx = acp.as_ref().or(ap);
        k1 = self.xqtree(
            s,
            k1 as u32,
            &pmf,
            k as usize + 1,
            ph4(0xB1, n1 as u64, n2 as u64, k as u64),
            5,
            false,
            apx,
        ) as i32;
        if ap.map(|a| a.split).unwrap_or(false) {
            if let Some(bx) = self.ap_blx.take() {
                s.bl_learn(&bx, k1);
            }
        }
        let sb = (16 * k1 + k) / (2 * k);
        let pr = if k1 * 4 * n > k * n1 * 5 {
            2
        } else if k1 * 5 * n < k * n1 * 4 {
            0
        } else {
            1
        };
        if k >= 2 {
            g.conc += ((k1 * n - n1 * k).abs() as i64 * 4096 / (k * n) as i64) as i32;
            g.nsp += 1;
        }
        if dep < 16 {
            g.sh[dep as usize] = sb;
        }
        self.hist[dp as usize] = sb;
        self.pv_tree(
            s,
            cur,
            prev,
            p2,
            g,
            off,
            n1,
            k1,
            dep + 1,
            sb,
            -1,
            1 + pr,
            y,
            dec,
            ap,
        );
        self.pv_tree(
            s,
            cur,
            prev,
            p2,
            g,
            off + n1,
            n2,
            k - k1,
            dep + 1,
            sb,
            k1,
            3 - pr,
            y,
            dec,
            ap,
        );
    }

    #[allow(clippy::field_reassign_with_default)]
    fn code_pvq(
        &mut self,
        s: &mut Balrogg,
        cur: &mut FState,
        prev: &FState,
        p2: &FState,
        op: &mut Op,
        b: usize,
        dec: bool,
        ap: Option<&OpaPri>,
    ) {
        let mut y = [0i32; CW_N + 8];
        let n = s.ctx.pvq_n;
        let k = s.ctx.pvq_k;
        assert!(n >= 1 && n <= CW_N as i32 && k >= 1 && k <= CW_N as i32);
        assert_eq!(op.nsym, s.cw.v(n, k));
        let mut g = Pvs::default();
        g.b = b as i32;
        g.role = s.ctx.pvqrole & 3;
        g.lm = s.ctx.lm;
        cur.lm = s.ctx.lm;
        g.w = Self::band_n(cur, b);
        g.base = s.ctx.pvqoff;
        g.n = n;
        g.k = k;
        g.bb = s.ctx.p_b;
        g.prole = g.role ^ 1;
        g.pavail = cur.hy[g.prole as usize][b];
        g.tilt = if b > 0 && b < PB - 1 {
            fq(
                cur.e[0][b + 1] as i64 - cur.e[0][b - 1] as i64,
                1 << (EQ - 1),
                6,
            )
        } else {
            9
        };
        g.bpb = lbkt(s.ctx.pb / n);
        g.de = fq(
            cur.e[(g.role & 1) as usize][b] as i64 - cur.eo[(g.role & 1) as usize][b] as i64,
            1 << (EQ - 1),
            6,
        );
        g.eq = fq(cur.e[(g.role & 1) as usize][b] as i64, 2 << EQ, 10);
        if !dec {
            s.cw.dec(n, k, op.v as u32, &mut y);
        }
        self.lastsg = 0;
        self.lastsgd = g.base;
        self.pv_tree(
            s, cur, prev, p2, &mut g, 0, n, k, 0, -1, -1, 0, &mut y, dec, ap,
        );
        if dec {
            op.v = s.cw.enc(n, k, &y) as i32;
        }
        let mut i = 0;
        while i < n && g.base + i < g.w && (EB[b] << g.lm) + g.base + i < PBIN as i32 {
            let v = y[i as usize].clamp(-127, 127) as i8;
            cur.y[g.role as usize][((EB[b] << g.lm) + g.base + i) as usize] = v;
            i += 1;
        }
        cur.hy[g.role as usize][b] = true;
        cur.kband[g.role as usize][b] += k;
    }

    fn cx_generic(
        &mut self,
        s: &Balrogg,
        cur: &mut FState,
        prev: &FState,
        p2: &FState,
        sitev: i32,
        b: usize,
        c: usize,
    ) {
        let pv = match sitev {
            site::OREC_S_CELT_TF => prev.tfb[b] + 2 * prev.tf[b],
            site::OREC_S_CELT_DYNALLOC => prev.dyn_[b],
            site::OREC_S_CELT_SPREAD => prev.spread,
            site::OREC_S_CELT_TRIM => prev.trim,
            site::OREC_S_CELT_TRANSIENT => prev.trans + 2 * p2.trans,
            site::OREC_S_CELT_INTRA => prev.intra,
            site::OREC_S_CELT_INTENSITY => prev.inten,
            site::OREC_S_CELT_DUAL => prev.dual,
            site::OREC_S_CELT_PF_FLAG => prev.pf,
            site::OREC_S_CELT_PF_OCTAVE => prev.pfo,
            site::OREC_S_CELT_PF_PITCH => prev.pfp,
            site::OREC_S_CELT_PF_GAIN => prev.pfg,
            site::OREC_S_CELT_PF_TAPSET => prev.pft,
            site::OREC_S_CELT_SKIP => prev.cb * 4 + i32::from(b as i32 >= prev.cb),
            _ => self.lastsite[sitev as usize & 127],
        };
        let hist = self.sitehist[sitev as usize & 127];
        self.q.d.ncx = 0;
        self.cx(ph2(sitev as u64, 1));
        self.cx(ph3(sitev as u64, b as u64, c as u64));
        self.cx(ph4(sitev as u64, b as u64, pv as u64, 2));
        self.cx(ph3(sitev as u64, (hist & 0xFF) as u64, 3));
        self.cx(ph5(
            sitev as u64,
            b as u64,
            s.ctx.lm as u64,
            cur.trans as u64,
            4,
        ));
        self.cx(ph5(
            sitev as u64,
            b as u64,
            lbkt(cur.flen) as u64,
            cur.spread as u64,
            5,
        ));
        self.cx(ph5(
            sitev as u64,
            pv as u64,
            (hist & 0xF) as u64,
            b as u64,
            6,
        ));
        let mut dyne = 0i32;
        if sitev == site::OREC_S_CELT_TF {
            self.cx(ph5(
                sitev as u64,
                b as u64,
                self.tfcur as u64,
                cur.trans as u64,
                7,
            ));
            self.cx(ph6(
                sitev as u64,
                b as u64,
                self.tfcur as u64,
                prev.tf[b] as u64,
                cur.trans as u64,
                8,
            ));
            self.cx(ph5(
                sitev as u64,
                b as u64,
                fq(cur.e[0][b] as i64 - cur.eo[0][b] as i64, 1 << EQ, 4) as u64,
                cur.trans as u64,
                9,
            ));
        } else if sitev == site::OREC_S_CELT_DYNALLOC {
            self.cx(ph5(
                sitev as u64,
                b as u64,
                cur.dyn_[b] as u64,
                prev.dyn_[b] as u64,
                7,
            ));
            let dprev = if b > 0 { cur.dyn_[b - 1] } else { 9 };
            self.cx(ph5(
                sitev as u64,
                b as u64,
                dprev as u64,
                cur.dyn_[b] as u64,
                8,
            ));
            self.cx(ph5(
                sitev as u64,
                b as u64,
                fq(
                    cur.e[0][b] as i64 - if b != 0 { cur.e[0][b - 1] as i64 } else { 0 },
                    1 << EQ,
                    4,
                ) as u64,
                cur.dyn_[b] as u64,
                9,
            ));
            self.cx(ph5(
                sitev as u64,
                b as u64,
                fq(cur.e[0][b] as i64 - cur.eo[0][b] as i64, 1 << EQ, 4) as u64,
                cur.dyn_[b] as u64,
                10,
            ));
            if cur.flen < 25 + 5 * (s.ctx.lm & 3) {
                dyne = 10;
            } else {
                let mut e = self.dyn_est(s, cur, b) - 2 * cur.dyn_[b];
                e = e.clamp(-2, 6) + 3;
                dyne = e;
            }
            self.cx(ph5(
                sitev as u64,
                dyne as u64,
                cur.trans as u64,
                s.ctx.lm as u64,
                11,
            ));
            self.cx(ph5(
                sitev as u64,
                b as u64,
                dyne as u64,
                prev.dyn_[b] as u64,
                12,
            ));
        } else if sitev == site::OREC_S_CELT_SKIP {
            self.cx(ph4(sitev as u64, b as u64, cur.nskip as u64, 7));
            self.cx(ph5(
                sitev as u64,
                b as u64,
                prev.cb as u64,
                lbkt(cur.flen) as u64,
                8,
            ));
        } else if sitev == site::OREC_S_CELT_TRIM || sitev == site::OREC_S_CELT_SPREAD {
            self.cx(ph5(
                sitev as u64,
                prev.trim as u64,
                prev.spread as u64,
                cur.trans as u64,
                7,
            ));
            self.cx(ph5(
                sitev as u64,
                fq(cur.e[0][PB - 1] as i64 - cur.e[0][5] as i64, 2 << EQ, 6) as u64,
                cur.trans as u64,
                p2.trim as u64,
                8,
            ));
        } else if sitev == site::OREC_S_CELT_INTENSITY || sitev == site::OREC_S_CELT_DUAL {
            self.cx(ph5(
                sitev as u64,
                prev.inten as u64,
                cur.cb as u64,
                prev.dual as u64,
                7,
            ));
        }
        let sel2 = if dyne != 0 {
            ph4(sitev as u64, pv as u64, dyne as u64, 2)
        } else {
            ph3(sitev as u64, pv as u64, 2)
        };
        Self::sel_set(
            &mut self.q.d,
            ph2(sitev as u64, 1),
            ph2(sitev as u64, b as u64),
            sel2,
            ph3(sitev as u64, (hist & 0xF) as u64, 3),
            ph3(sitev as u64, cur.trans as u64, 4),
        );
        self.q.d.apm[1] = ph3(sitev as u64, b as u64, pv as u64);
        if std::env::var_os("OADBG").is_some() {
            let d = &self.q.d;
            let mut line = format!(
                "GC op={} site={} ty={} ncx={} b={} c={} pv={} LM={} tr={} flen={} sp={}",
                self.q.trace_op,
                sitev,
                d.ty,
                d.ncx,
                b,
                c,
                pv,
                s.ctx.lm,
                cur.trans,
                cur.flen,
                cur.spread
            );
            for i in 0..d.ncx {
                line.push_str(&format!(" {:x}", d.cx[i]));
            }
            line.push_str(" sel");
            for i in 0..7 {
                line.push_str(&format!(" {:x}", d.sel[i]));
            }
            line.push_str(&format!(
                " apm {:x} {:x} {:x}",
                d.apm[0], d.apm[1], d.apm[2]
            ));
            eprintln!("{line}");
        }
    }

    fn site_note(&mut self, sitev: i32, v: i32) {
        let i = sitev as usize & 127;
        self.lastsite[i] = v;
        self.sitehist[i] = ((self.sitehist[i] as u32) << 4 | (v & 15) as u32) as i32;
    }
}

impl Opa {
    pub fn op(&mut self, s: &mut Balrogg, op: &mut Op, dec: bool, pdf: Pdf, ap: Option<&OpaPri>) {
        self.opno += 1;
        self.q.trace_op = self.opno;
        self.frame_sync(s.ctx.fstart, s.ctx.c, s.ctx.flen);
        let fi = self.cur();
        let pi = self.prv(1);
        let p2i = self.prv(2);
        let mut cur = self.f[fi];
        let prev = self.f[pi];
        let p2 = self.f[p2i];
        let b = s.ctx.band.clamp(0, PB as i32 - 1) as usize;
        let c = (s.ctx.ch & 1) as usize;
        let lm = s.ctx.lm;
        let v;
        self.q.d.sel = [0; 8];
        self.q.d.apm[0] = 0;
        self.q.d.xon = 0;
        match op.site {
            site::OREC_S_CELT_COARSE
            | site::OREC_S_CELT_COARSE_SMALL
            | site::OREC_S_CELT_COARSE_BIT => {
                cur.lm = lm;
                v = self.code_coarse(s, &mut cur, &prev, &p2, op, b, c, dec, ap);
                if op.kind == OpKind::Icdf || op.kind == OpKind::Icdf16 {
                    Self::coarse_upd(
                        &mut self.eold,
                        &mut cur,
                        &mut self.prev[c],
                        b,
                        c,
                        super::unzig(v),
                        lm,
                    );
                } else if op.kind == OpKind::Logp {
                    Self::coarse_upd(&mut self.eold, &mut cur, &mut self.prev[c], b, c, -v, lm);
                } else {
                    Self::coarse_upd(&mut self.eold, &mut cur, &mut self.prev[c], b, c, v, lm);
                }
            }
            site::OREC_S_CELT_FINE => {
                v = self.code_fine(s, &mut cur, &prev, op, b, c, dec, ap);
                let nb = op.ftb as i32;
                cur.e[c][b] += (((2 * v + 1) << EQ) >> (nb + 1)) - (1 << (EQ - 1));
                self.eold[c][b] = cur.e[c][b];
                if cur.c == 1 {
                    cur.e[1][b] = cur.e[0][b];
                    self.eold[1][b] = cur.e[0][b];
                }
                cur.fv[c][b] = v;
                cur.fn_[c][b] = nb;
            }
            site::OREC_S_CELT_FINALISE => {
                v = self.code_final(s, &mut cur, &prev, op, b, c, dec, ap);
                let fqb = s.ctx.fq[b];
                cur.e[c][b] +=
                    fdiv((2 * v - 1) as i64 * (1 << EQ) as i64, 1i64 << (fqb + 2)) as i32;
                self.eold[c][b] = cur.e[c][b];
                if cur.c == 1 {
                    cur.e[1][b] = cur.e[0][b];
                    self.eold[1][b] = cur.e[0][b];
                }
                cur.fz[c][b] = 1 + v;
            }
            site::OREC_S_CELT_THETA => {
                v = self.code_theta(s, &mut cur, &prev, &p2, op, b, dec, ap);
            }
            site::OREC_S_CELT_PVQ => {
                self.code_pvq(s, &mut cur, &prev, &p2, op, b, dec, ap);
                s.ctx.pvq_k = 0;
                self.f[fi] = cur;
                return;
            }
            _ => {
                self.q.d.ty = D_GEN;
                self.cx_generic(s, &mut cur, &prev, &p2, op.site, b, c);
                if op.kind == OpKind::Logp {
                    let p1 = if op.ftb < 16 { 65536u32 >> op.ftb } else { 1 };
                    v = i32::from(self.xbit(
                        s,
                        if dec { false } else { op.v != 0 },
                        p1,
                        ph2(0x10, op.site as u64),
                        self.apbit(ap),
                    ));
                } else if op.kind == OpKind::Icdf || op.kind == OpKind::Icdf16 {
                    let mut pmf = [0u64; 64];
                    let mut n = 0usize;
                    let mut prevv = 1u32 << op.ftb;
                    loop {
                        let curv = match pdf {
                            Pdf::U8(t) => t.get(n).copied().unwrap_or(0) as u32,
                            Pdf::U16(t) => t.get(n).copied().unwrap_or(0) as u32,
                            Pdf::None => 0,
                        };
                        pmf[n] = (prevv - curv) as u64;
                        prevv = curv;
                        n += 1;
                        if curv == 0 || n >= 64 {
                            break;
                        }
                    }
                    v = self.xqtree(
                        s,
                        if dec { 0 } else { op.v as u32 },
                        &pmf,
                        n,
                        ph3(0x20, op.site as u64, n as u64),
                        5,
                        false,
                        ap,
                    ) as i32;
                } else if op.kind == OpKind::Uint {
                    v = self.xutree(
                        s,
                        if dec { 0 } else { op.v as u32 },
                        op.nsym,
                        ph3(0x30, op.site as u64, op.nsym as u64),
                        ap,
                    ) as i32;
                } else if op.kind == OpKind::Bits {
                    v = if op.ftb != 0 {
                        self.xutree(
                            s,
                            if dec { 0 } else { op.v as u32 },
                            1u32 << op.ftb,
                            ph3(0x40, op.site as u64, op.ftb as u64),
                            ap,
                        ) as i32
                    } else {
                        0
                    };
                } else {
                    v = op.v;
                }
                match op.site {
                    site::OREC_S_CELT_SILENCE => cur.silence = v,
                    site::OREC_S_CELT_PF_FLAG => cur.pf = v,
                    site::OREC_S_CELT_PF_OCTAVE => cur.pfo = v,
                    site::OREC_S_CELT_PF_PITCH => cur.pfp = v,
                    site::OREC_S_CELT_PF_GAIN => cur.pfg = v,
                    site::OREC_S_CELT_PF_TAPSET => cur.pft = v,
                    site::OREC_S_CELT_TRANSIENT => cur.trans = v,
                    site::OREC_S_CELT_INTRA => {
                        cur.intra = v;
                        cur.lm = lm;
                    }
                    site::OREC_S_CELT_TF => {
                        cur.tfb[b] = v;
                        self.tfcur ^= v;
                        cur.tf[b] = self.tfcur;
                    }
                    site::OREC_S_CELT_TF_SELECT => cur.tfsel = v,
                    site::OREC_S_CELT_SPREAD => cur.spread = v,
                    site::OREC_S_CELT_DYNALLOC => {
                        if v != 0 {
                            cur.dyn_[b] += 1;
                        }
                    }
                    site::OREC_S_CELT_TRIM => cur.trim = v,
                    site::OREC_S_CELT_SKIP => {
                        cur.nskip += 1;
                        cur.cb = b as i32 + 1;
                    }
                    site::OREC_S_CELT_INTENSITY => cur.inten = v,
                    site::OREC_S_CELT_DUAL => cur.dual = v,
                    _ => {}
                }
            }
        }
        self.site_note(op.site, v);
        op.v = v;
        self.f[fi] = cur;
    }
}
