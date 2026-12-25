// SPDX-License-Identifier: GPL-3.0-only

//! Context-mixing arithmetic coder (`src/coder/acm.c`).
#![allow(dead_code)]

use super::core;

const TBITS: i32 = 23;
const MROWS: usize = 16384;
const LTBITS: i32 = 21;
const LMROWS: usize = 4096;
const NIN: usize = 3 + 3 * NCX;
const NIN16: usize = 128;
const AROWS: usize = 1 << 16;
const LAROWS: usize = 1 << 14;
const DLIM: usize = 1023;
const SMLIM: usize = 1023;
const GATEN: i32 = 12;

pub const NCX: usize = 40;
pub const NSEL: usize = 8;
pub const NLSEL: usize = 2;
pub const NTY: usize = 16;

pub const ACM_W16: i32 = 0x100;
pub const ACM_APMS: i32 = 0x200;
pub const ACM_VORBIS: i32 = 0;
pub const ACM_OPUS: i32 = 1;
pub const ACM_VLITE: i32 = 2;
pub const ACM_OPUSG: i32 = 3;
pub const ACM_VORBISG: i32 = 4;

pub const ACM_EFULL: u8 = 0;
pub const ACM_ELITE: u8 = 1;
pub const ACM_EAPM: u8 = 2;
pub const ACM_EPRI: u8 = 3;

#[derive(Clone, Copy, Default)]
struct Slot {
    chk: u16,
    n: u16,
    p: u16,
    q: u16,
    st: u8,
}

#[derive(Clone, Copy)]
pub struct AcmDec {
    pub cx: [u64; NCX],
    pub ncx: usize,
    pub sel: [u64; NSEL],
    pub apm: [u64; 3],
    pub ty: usize,
    pub xon: i32,
    pub xin: i32,
}

impl Default for AcmDec {
    fn default() -> Self {
        Self {
            cx: [0; NCX],
            ncx: 0,
            sel: [0; NSEL],
            apm: [0; 3],
            ty: 0,
            xon: 0,
            xin: 0,
        }
    }
}

pub struct Acm {
    t: Vec<Slot>,
    sm: Vec<u16>,
    w1: Vec<i32>,
    h1: Vec<i16>,
    w1n: Vec<u32>,
    w2: Vec<i32>,
    w2l: Option<Vec<i32>>,
    wa: Option<Vec<i32>>,
    wan: Option<Vec<u32>>,
    a: [Vec<u16>; 3],
    pub eng: [u8; NTY],
    pub cap: [u8; NTY],
    pub d: AcmDec,
    lrmin: i32,
    lr2: i32,
    apw: i32,
    flim: usize,
    conf: usize,
    lite: bool,
    w16: bool,
    mr: usize,
    ar: usize,
    tbits: i32,
    pub code: Vec<u16>,
    pub trace: Vec<u32>,
    pub trace_op: u64,
}

#[derive(Clone)]
pub struct AcmTables {
    pub acm_str: Vec<i16>,
    pub sq: Vec<u16>,
    pub rec: Vec<u32>,
    pub lr: Vec<i32>,
    pub nex: [[u8; 4]; 256],
    pub nexd: [i8; 256],
}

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

pub fn build_tables() -> AcmTables {
    let mut acm_str = vec![0i16; 4096];
    let mut pi = 0usize;
    for x in -2047..=2047 {
        let v = acm_squash(x) as usize;
        for i in pi..=v.min(4095) {
            acm_str[i] = x as i16;
        }
        pi = v + 1;
    }
    for i in pi.min(4096)..4096 {
        acm_str[i] = 2047;
    }
    let mut sq = vec![0u16; 4095];
    for i in 0..4095 {
        sq[i] = acm_squash(i as i32 - 2047) as u16;
    }
    let mut rec = vec![0u32; 1025];
    for i in 0..=1024 {
        rec[i] = 131072 / (2 * i as u32 + 3);
    }
    let mut lr = vec![0i32; 4096];
    for i in 0..4096 {
        lr[i] = 983 * 200 / (200 + 16 * i as i32);
    }
    let mut nex = [[0u8; 4]; 256];
    let mut t = [[[0u8; 2]; 64]; 64];
    let mut ilogt = [0u8; 256];
    let b = [42i32, 41, 13, 6, 5];
    let mut xx: u32 = 14155776;
    for i in 2..256usize {
        xx = xx.wrapping_add(774541002u32 / (i as u32 * 2 - 1));
        ilogt[i] = (xx >> 24) as u8;
    }
    let mut st = 0u8;
    for i in 0..256i32 {
        for j in 0..=i {
            let xv = i - j;
            let lo = xv.min(j);
            let hi = xv.max(j);
            let mut n = 0i32;
            if !(hi < 0 || lo < 0 || hi >= 64 || lo >= 64 || lo >= 5 || hi >= b[lo as usize]) {
                if hi + lo <= 4 {
                    let mut r = 1i32;
                    for a in (hi + 1)..=(hi + lo) {
                        r *= a;
                    }
                    for a in 2..=lo {
                        r /= a;
                    }
                    n = r;
                } else {
                    n = 1 + i32::from(lo > 0 && hi + lo < 16);
                }
            }
            if n != 0 && xv < 64 && j < 64 {
                t[xv as usize][j as usize][0] = st;
                t[xv as usize][j as usize][1] = n as u8;
                st += n as u8;
            }
        }
    }
    let mut st = 0usize;
    for i in 0..64i32 {
        for j in 0..=i {
            let xv = i - j;
            let cnt = t[xv as usize][j as usize][1];
            for _ in 0..cnt {
                let mut x0 = xv;
                let mut y0 = j;
                let mut x1 = xv;
                let mut y1 = j;
                if st < 15 {
                    x0 += 1;
                    y1 += 1;
                    nex[st][0] = t[x0 as usize][y0 as usize][0]
                        .wrapping_add(st as u8)
                        .wrapping_sub(t[xv as usize][j as usize][0]);
                    let extra = if xv > 0 {
                        t[(xv - 1) as usize][(j + 1) as usize][1]
                    } else {
                        0
                    };
                    nex[st][1] = t[x1 as usize][y1 as usize][0]
                        .wrapping_add(st as u8)
                        .wrapping_sub(t[xv as usize][j as usize][0])
                        .wrapping_add(extra);
                } else {
                    for bb in 0..2 {
                        let (px, py) = if bb == 0 {
                            (&mut x0, &mut y0)
                        } else {
                            (&mut x1, &mut y1)
                        };
                        let mut p = *px;
                        let mut q = *py;
                        let mut sw = false;
                        if p < q {
                            std::mem::swap(&mut p, &mut q);
                            sw = true;
                        }
                        if (bb == 1) ^ sw {
                            q += 1;
                            if p > 2 {
                                p = ilogt[p as usize] as i32 / 6 - 1;
                            }
                        } else {
                            p += 1;
                            if q > 2 {
                                q = ilogt[q as usize] as i32 / 6 - 1;
                            }
                        }
                        while t[p as usize][q as usize][1] == 0 {
                            if q < 2 {
                                p -= 1;
                            } else {
                                p = (p * (q - 1) + q / 2) / q;
                                q -= 1;
                            }
                        }
                        if sw {
                            std::mem::swap(&mut p, &mut q);
                        }
                        *px = p;
                        *py = q;
                    }
                    nex[st][0] = t[x0 as usize][y0 as usize][0];
                    nex[st][1] = t[x1 as usize][y1 as usize][0]
                        .wrapping_add(u8::from(t[x1 as usize][y1 as usize][1] > 1));
                }
                nex[st][2] = xv as u8;
                nex[st][3] = j as u8;
                st += 1;
            }
        }
    }
    let mut nexd = [0i8; 256];
    for i in 0..256 {
        nexd[i] = i8::from(nex[i][3] == 0) - i8::from(nex[i][2] == 0);
    }
    AcmTables {
        acm_str,
        sq,
        rec,
        lr,
        nex,
        nexd,
    }
}

impl Acm {
    fn row_dot(w: &[i32], x: &[i32], n: usize) -> i64 {
        let mut a = 0i64;
        for i in 0..n {
            a += w[i] as i64 * x[i] as i64;
        }
        a
    }

    fn row_train(w: &mut [i32], x: &[i32], n: usize, e: i32) {
        for i in 0..n {
            w[i] += ((x[i] as i64 * e as i64) >> 20) as i32;
        }
    }

    fn row_dot16(w: &[i16], x: &[i16], n: usize) -> i64 {
        let mut a = 0i64;
        for i in 0..n {
            a += w[i] as i64 * x[i] as i64;
        }
        a
    }

    fn row_train16(w: &mut [i16], x: &[i16], n: usize, e: i32) {
        for i in 0..n {
            let v = w[i] as i32 + (((x[i] as i32 * e) + 16384) >> 15);
            w[i] = v.clamp(-32768, 32767) as i16;
        }
    }

    fn w2new(mr: usize, ns: usize) -> Vec<i32> {
        let mut w = vec![0i32; mr * (NSEL + 2)];
        for i in 0..mr {
            for j in 0..NSEL + 2 {
                w[i * (NSEL + 2) + j] = if j < ns { 65536 / ns as i32 } else { 0 };
            }
        }
        w
    }

    pub fn new(prof0: i32, _tables: &AcmTables) -> Self {
        let mut prof = prof0;
        let w16 = prof & ACM_W16 != 0;
        let apms = prof & ACM_APMS != 0;
        prof &= !(ACM_W16 | ACM_APMS);
        let (lrmin, lr2, apw, flim, conf) = if prof == ACM_OPUS || prof == ACM_OPUSG {
            let mut apw = 20;
            let mut conf = 0;
            if prof == ACM_OPUSG {
                apw = 50;
                conf = GATEN;
            }
            (262, 131, apw, 40, conf)
        } else {
            let mut lrmin = 66;
            let mut lr2 = 52;
            let mut apw = 45;
            let mut conf = 3;
            if prof == ACM_VORBISG {
                lrmin = 132;
                lr2 = 104;
                apw = 75;
                conf = GATEN;
            }
            if prof == ACM_VLITE {
                lrmin = 264;
                lr2 = 208;
                apw = 100;
            }
            (lrmin, lr2, apw, 20, conf)
        };
        let lite = prof == ACM_VLITE;
        let tbits = if lite { LTBITS } else { TBITS };
        let mr = if lite { LMROWS } else { MROWS };
        let ar = if lite { LAROWS } else { AROWS };
        let tb = 1usize << tbits;
        let smn = NTY * NCX * 256 * 16;
        let mut sm = vec![0u16; 2 * smn];
        for i in 0..smn {
            sm[2 * i] = (acm_squash(((i & 15) as i32 - 8) * 256 + 128) << 4) as u16;
        }
        let (w1, h1) = if w16 {
            let mut h = vec![0i16; NSEL * mr * NIN16];
            for i in 0..NSEL * mr {
                h[i * NIN16] = 16384;
            }
            (Vec::new(), h)
        } else {
            let mut w = vec![0i32; (NSEL * mr * NIN) + 8];
            for i in 0..NSEL * mr {
                w[i * NIN] = 65536;
            }
            (w, Vec::new())
        };
        let w1n = vec![0u32; NSEL * mr];
        let ns = if lite { NLSEL } else { NSEL };
        let w2 = Self::w2new(mr, ns);
        let mut a = [Vec::new(), Vec::new(), Vec::new()];
        let mut row = [0u16; 33];
        for (i, v) in row.iter_mut().enumerate() {
            *v = (acm_squash((i as i32 - 16) * 128) * 16) as u16;
        }
        for j in 0..3 {
            let mut arr = vec![0u16; ar * 33];
            for i in 0..ar {
                arr[i * 33..i * 33 + 33].copy_from_slice(&row);
            }
            a[j] = arr;
        }
        let _ = apms;
        Self {
            t: vec![Slot::default(); tb],
            sm,
            w1,
            h1,
            w1n,
            w2,
            w2l: None,
            wa: None,
            wan: None,
            a,
            eng: [0; NTY],
            cap: [0; NTY],
            d: AcmDec::default(),
            lrmin,
            lr2,
            apw,
            flim,
            conf: conf as usize,
            lite,
            w16,
            mr,
            ar,
            tbits,
            code: Vec::new(),
            trace: Vec::new(),
            trace_op: 0,
        }
    }

    pub fn class(&mut self, ty: usize, e: u8, ncap: u8) {
        self.eng[ty] = e;
        self.cap[ty] = ncap;
        if e == ACM_ELITE && !self.lite && self.w2l.is_none() {
            self.w2l = Some(Self::w2new(self.mr, NLSEL));
        }
        if e == ACM_EAPM && self.wa.is_none() {
            self.wa = Some(vec![0i32; self.mr * 4]);
            self.wan = Some(vec![0u32; self.mr]);
            let wa = self.wa.as_mut().unwrap();
            for i in 0..self.mr {
                wa[i * 4] = 65536;
            }
        }
    }

    fn bucket(&self, h: u64) -> usize {
        (h as usize & ((1usize << self.tbits) - 1)) & !3
    }

    fn find(&mut self, h: u64, p0: u16) -> usize {
        let chk = ((h >> 48) as u16) | 1;
        let mut best = 0usize;
        let mut bn = u16::MAX;
        let base = self.bucket(h);
        for j in 0..4 {
            let s = &self.t[base + j];
            if s.chk == chk {
                return base + j;
            }
            if s.n < bn {
                bn = s.n;
                best = j;
            }
        }
        let idx = base + best;
        self.t[idx] = Slot {
            chk,
            n: 0,
            p: p0,
            q: p0,
            st: 0,
        };
        idx
    }

    fn clamp(v: i64) -> i32 {
        v.clamp(-2047, 2047) as i32
    }

    fn apm(&self, t: &[u16], s: i32, lo: &mut usize, w: &mut i32) -> i32 {
        let x = s + 2048;
        *lo = (x >> 7) as usize;
        *w = x & 127;
        ((t[*lo] as i32 * (128 - *w) + t[*lo + 1] as i32 * *w) >> 11) as i32
    }

    fn apm_upd(t: &mut [u16], lo: usize, w: i32, bit: bool) {
        let g = if bit { 65535 } else { 0 };
        t[lo] = (t[lo] as i32 + (((g - t[lo] as i32) * (128 - w)) >> 12)) as u16;
        t[lo + 1] = (t[lo + 1] as i32 + (((g - t[lo + 1] as i32) * w) >> 12)) as u16;
    }

    fn adapt(p: u16, bit: bool, r: u32) -> u16 {
        let g = if bit { 65535i64 } else { 0 };
        let v = p as i32 + (((g - p as i64) * r as i64) >> 16) as i32;
        v.clamp(16, 65519) as u16
    }

    fn bit_k(
        &mut self,
        bit: bool,
        p1: u32,
        node: u64,
        nsel: usize,
        nin: usize,
        tbits: i32,
        mrows: usize,
        arows: usize,
        w16: bool,
        tables: &AcmTables,
        core: &mut core::Core,
    ) -> bool {
        let _ = tbits;
        let d = self.d;
        let ncx = if self.cap[d.ty] != 0 && d.ncx > self.cap[d.ty] as usize {
            self.cap[d.ty] as usize
        } else {
            d.ncx
        };
        let use_w2l = nsel < NSEL && !self.lite;
        let mut x = [0i32; NIN + 8];
        let mut x16 = [0i16; NIN16];
        let mut dot = [0i32; NSEL];
        let mut ps = [0i32; NSEL];
        let mut lo = [0usize; 3];
        let mut wa = [0i32; 3];
        let mut pa = [0i32; 3];
        let mut hc = [0u64; NCX];
        let mut sl = [0usize; NCX];
        let mut smp = [0usize; NCX];
        let mut xp = [0i32; NCX];
        let mut xq = [0i32; NCX];
        let mut r1 = [0usize; NSEL];
        let mut at = [0usize; 3];
        let p1 = p1.clamp(1, 65535);
        let spr = tables.acm_str[(p1 >> 4) as usize] as i32;
        let mut pb = (spr + 2048) >> 8;
        if pb > 15 {
            pb = 15;
        }
        x[0] = spr;
        x[1] = 64;
        x[2] = if d.xon != 0 { d.xin } else { 0 };
        let mut nx = 3;
        let p0 = p1 as u16;
        for i in 0..ncx {
            hc[i] = ph3(d.cx[i], node, i as u64);
        }
        for j in 0..3 {
            at[j] = (ph3(d.apm[j], d.ty as u64, node) as usize & (arows - 1)) * 33;
        }
        let r2 = (ph3(d.sel[0], d.ty as u64, 0x77) as usize) & (mrows - 1);
        let mut nfresh = 0usize;
        for i in 0..ncx {
            let s = self.find(hc[i], p0);
            sl[i] = s;
            if self.t[s].n == 0 {
                nfresh += 1;
            }
            xp[i] = tables.acm_str[(self.t[s].p >> 4) as usize] as i32;
            if nin > 2 {
                xq[i] = if (self.t[s].n as usize) < self.conf {
                    0
                } else {
                    tables.acm_str[(self.t[s].q >> 4) as usize] as i32
                };
            }
            let base = ((((d.ty * NCX + i) * 256 + self.t[s].st as usize) * 16) + pb as usize) * 2;
            smp[i] = base;
        }
        for j in 0..nsel {
            r1[j] = j * mrows
                + (ph3(
                    d.sel[j],
                    d.ty as u64,
                    (j * 7 + usize::from(nfresh * 4 > ncx * 3)) as u64,
                ) as usize
                    & (mrows - 1));
        }
        for i in 0..ncx {
            x[nx] = tables.acm_str[(self.sm[smp[i]] >> 4) as usize] as i32;
            nx += 1;
            x[nx] = xp[i];
            nx += 1;
            if nin > 2 {
                x[nx] = xq[i];
                nx += 1;
            }
        }
        if w16 {
            for i in 0..nx {
                x16[i] = x[i] as i16;
            }
            while nx & 15 != 0 {
                x16[nx] = 0;
                nx += 1;
            }
            for j in 0..nsel {
                let r = r1[j];
                dot[j] = Self::clamp(
                    Self::row_dot16(&self.h1[r * NIN16..r * NIN16 + nx], &x16, nx) >> 14,
                );
                ps[j] = tables.sq[(dot[j] + 2047) as usize] as i32;
            }
        } else {
            if nsel > 2 {
                while nx & 7 != 0 {
                    x[nx] = 0;
                    nx += 1;
                }
            }
            for j in 0..nsel {
                let r = r1[j];
                dot[j] = Self::clamp(Self::row_dot(&self.w1[r * NIN..r * NIN + nx], &x, nx) >> 16);
                ps[j] = tables.sq[(dot[j] + 2047) as usize] as i32;
            }
        }
        let w2: &[i32] = if use_w2l {
            self.w2l.as_ref().unwrap()
        } else {
            &self.w2
        };
        let mut a = 0i64;
        for j in 0..nsel {
            a += w2[r2 * (NSEL + 2) + j] as i64 * dot[j] as i64;
        }
        a += w2[r2 * (NSEL + 2) + NSEL] as i64 * spr as i64;
        a += w2[r2 * (NSEL + 2) + NSEL + 1] as i64 * 64;
        let s2 = Self::clamp(a >> 16);
        let pm = tables.sq[(s2 + 2047) as usize] as i32;
        for j in 0..3 {
            pa[j] = self.apm(&self.a[j][at[j]..at[j] + 33], s2, &mut lo[j], &mut wa[j]);
        }
        let p = (pm * (300 - 3 * self.apw) + (pa[0] + pa[1] + pa[2]) * self.apw + 150) / 300;
        let mut pp = (p as u32) * 16 + 8;
        pp = pp.clamp(8, 65528);
        self.trace.push(65536 - pp);
        let bit = core.bit_raw(65536 - pp, bit);
        if std::env::var_os("OADBG").is_some() {
            let (l, r, c, p) = if core.dec_is_some() {
                let (a, b) = core.code_range();
                (a, b, 0u32, 0usize)
            } else {
                let (a, b, c, p) = core.enc_state();
                (a, b, c, p)
            };
            eprintln!(
                "AB op={} p0={} bit={} c={} r={} p={} x={}",
                self.trace_op,
                65536 - pp,
                u8::from(bit),
                l,
                r,
                p,
                c
            );
        }
        for j in 0..3 {
            Self::apm_upd(&mut self.a[j][at[j]..at[j] + 33], lo[j], wa[j], bit);
        }
        let err = ((bit as i32) << 12) - pm;
        {
            let w2 = if use_w2l {
                self.w2l.as_mut().unwrap()
            } else {
                &mut self.w2
            };
            for j in 0..nsel {
                w2[r2 * (NSEL + 2) + j] +=
                    ((dot[j] as i64 * err as i64 * self.lr2 as i64) >> 20) as i32;
            }
            w2[r2 * (NSEL + 2) + NSEL] +=
                ((spr as i64 * err as i64 * self.lr2 as i64) >> 20) as i32;
            w2[r2 * (NSEL + 2) + NSEL + 1] += ((64i64 * err as i64 * self.lr2 as i64) >> 20) as i32;
        }
        for j in 0..nsel {
            let r = r1[j];
            let c = self.w1n[r];
            let mut ee = ((bit as i32) << 12) - ps[j];
            ee *= self.lrmin + tables.lr[(c >> 4) as usize];
            if c < 65535 {
                self.w1n[r] = c + 1;
            }
            if w16 {
                let e = (ee >> 7).clamp(-32767, 32767);
                let x16c = x16;
                Self::row_train16(&mut self.h1[r * NIN16..r * NIN16 + nx], &x16c, nx, e);
            } else {
                Self::row_train(&mut self.w1[r * NIN..r * NIN + nx], &x[..nx], nx, ee);
            }
        }
        for i in 0..ncx {
            let s = sl[i];
            let nn = smp[i] + 1;
            let rec_nn = tables.rec[self.sm[nn] as usize];
            self.sm[smp[i]] = Self::adapt(self.sm[smp[i]], bit, rec_nn);
            if (self.sm[nn] as usize) < SMLIM {
                self.sm[nn] += 1;
            }
            let rec_p = tables.rec[self.t[s].n.min(DLIM as u16) as usize];
            self.t[s].p = Self::adapt(self.t[s].p, bit, rec_p);
            let rec_q = tables.rec[(self.t[s].n as usize).min(self.flim)];
            self.t[s].q = Self::adapt(self.t[s].q, bit, rec_q);
            self.t[s].st = tables.nex[self.t[s].st as usize][usize::from(bit)];
            self.t[s].n = self.t[s].n.saturating_add(1);
        }
        bit
    }

    fn apm_bit(
        &mut self,
        bit: bool,
        p1: u32,
        node: u64,
        tables: &AcmTables,
        core: &mut core::Core,
    ) -> bool {
        let d = self.d;
        let mr = self.mr;
        let ar = self.ar;
        let p1 = p1.clamp(1, 65535);
        let x = [
            tables.acm_str[(p1 >> 4) as usize] as i32,
            64,
            if d.xon != 0 { d.xin } else { 0 },
        ];
        let r = (ph3(d.sel[0], d.ty as u64, 0x55) as usize) & (mr - 1);
        let mut at = [0usize; 3];
        let mut lo = [0usize; 3];
        let mut wa = [0i32; 3];
        let mut pa = [0i32; 3];
        for j in 0..3 {
            at[j] = (ph3(d.apm[j], d.ty as u64, node) as usize & (ar - 1)) * 33;
        }
        let wa_row = self.wa.as_ref().unwrap();
        let mut pm = Self::clamp(
            ((wa_row[r * 4] as i64 * x[0] as i64
                + wa_row[r * 4 + 1] as i64 * x[1] as i64
                + wa_row[r * 4 + 2] as i64 * x[2] as i64)
                >> 16) as i64,
        );
        for j in 0..3 {
            pa[j] = self.apm(&self.a[j][at[j]..at[j] + 33], pm, &mut lo[j], &mut wa[j]);
        }
        pm = tables.sq[(pm + 2047) as usize] as i32;
        let p = (pm * (300 - 3 * self.apw) + (pa[0] + pa[1] + pa[2]) * self.apw + 150) / 300;
        let mut pp = (p as u32) * 16 + 8;
        pp = pp.clamp(8, 65528);
        self.trace.push(65536 - pp);
        let bit = core.bit_raw(65536 - pp, bit);
        if std::env::var_os("OADBG").is_some() {
            let (l, r, c, p) = if core.dec_is_some() {
                let (a, b) = core.code_range();
                (a, b, 0u32, 0usize)
            } else {
                let (a, b, c, p) = core.enc_state();
                (a, b, c, p)
            };
            eprintln!(
                "AB op={} p0={} bit={} c={} r={} p={} x={}",
                self.trace_op,
                65536 - pp,
                u8::from(bit),
                l,
                r,
                p,
                c
            );
        }
        for j in 0..3 {
            Self::apm_upd(&mut self.a[j][at[j]..at[j] + 33], lo[j], wa[j], bit);
        }
        let c = self.wan.as_ref().unwrap()[r];
        let mut ee = ((bit as i32) << 12) - pm;
        ee *= self.lrmin + tables.lr[(c >> 4) as usize];
        if c < 65535 {
            self.wan.as_mut().unwrap()[r] = c + 1;
        }
        let wa_mut = self.wa.as_mut().unwrap();
        for j in 0..3 {
            wa_mut[r * 4 + j] += ((x[j] as i64 * ee as i64) >> 20) as i32;
        }
        bit
    }

    pub fn bit(
        &mut self,
        bit: bool,
        p1: u32,
        node: u64,
        tables: &AcmTables,
        core: &mut core::Core,
    ) -> bool {
        match self.eng[self.d.ty] {
            ACM_EPRI => {
                let p1 = p1.clamp(8, 65528);
                self.trace.push(65536 - p1);
                let out = core.bit_raw(65536 - p1, bit);
                if std::env::var_os("OADBG").is_some() {
                    eprintln!(
                        "AB op={} p0={} bit={} c=0 r=0 p=0 x=0",
                        self.trace_op,
                        65536 - p1,
                        u8::from(out)
                    );
                }
                out
            }
            ACM_EAPM => self.apm_bit(bit, p1, node, tables, core),
            ACM_ELITE if !self.lite => {
                if self.w16 {
                    self.bit_k(
                        bit, p1, node, NLSEL, 2, TBITS, MROWS, AROWS, true, tables, core,
                    )
                } else {
                    self.bit_k(
                        bit, p1, node, NLSEL, 2, TBITS, MROWS, AROWS, false, tables, core,
                    )
                }
            }
            _ => {
                if self.lite {
                    self.bit_k(
                        bit, p1, node, NLSEL, 2, LTBITS, LMROWS, LAROWS, false, tables, core,
                    )
                } else if self.w16 {
                    self.bit_k(
                        bit, p1, node, NSEL, 3, TBITS, MROWS, AROWS, true, tables, core,
                    )
                } else {
                    self.bit_k(
                        bit, p1, node, NSEL, 3, TBITS, MROWS, AROWS, false, tables, core,
                    )
                }
            }
        }
    }

    pub fn qtree(
        &mut self,
        v: u32,
        pmf: &[u64],
        n: usize,
        base: u64,
        dsel: i32,
        mid: bool,
        tables: &AcmTables,
        core: &mut core::Core,
    ) -> u32 {
        let mut lo = 0usize;
        let mut hi = n - 1;
        let mut dep = 0usize;
        let mut path = 1u64;
        while lo < hi && pmf[lo] == 0 {
            lo += 1;
        }
        while hi > lo && pmf[hi] == 0 {
            hi -= 1;
        }
        while lo < hi {
            let mut tot = 0u64;
            let mut left = 0u64;
            let mut best = u64::MAX;
            let mut s = lo;
            let mut sh = 0u32;
            for i in lo..=hi {
                tot += pmf[i];
            }
            if mid {
                s = lo + (hi - lo) / 2;
                for i in lo..=s {
                    left += pmf[i];
                }
            } else {
                let mut acc = 0u64;
                for i in lo..hi {
                    acc += pmf[i];
                    let dd = (acc * 2).abs_diff(tot);
                    if dd < best {
                        best = dd;
                        s = i;
                        left = acc;
                    }
                }
            }
            while (tot >> sh) >= (1u64 << 40) {
                sh += 1;
            }
            let den = tot >> sh;
            let p1 = (((tot - left) >> sh) * 65536 / if den != 0 { den } else { 1 }) as u32;
            if dsel >= 0 {
                self.d.sel[dsel as usize] = ph2(base, dep.min(7) as u64);
            }
            self.d.apm[0] = ph2(base, path);
            let bit = self.bit(v as usize > s, p1, ph2(base, path), tables, core);
            if bit {
                lo = s + 1;
            } else {
                hi = s;
            }
            while lo < hi && pmf[lo] == 0 {
                lo += 1;
            }
            while hi > lo && pmf[hi] == 0 {
                hi -= 1;
            }
            path = ph2(path, u64::from(bit));
            dep += 1;
        }
        lo as u32
    }

    pub fn utree(
        &mut self,
        v: u32,
        n: u32,
        base: u64,
        tables: &AcmTables,
        core: &mut core::Core,
    ) -> u32 {
        let mut lo = 0u32;
        let mut hi = n;
        let mut path = 1u64;
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            self.d.apm[0] = ph2(base, path);
            let p1 = (((hi - mid) as u64) * 65536 / (hi - lo) as u64) as u32;
            let bit = self.bit(v >= mid, p1, ph2(base, path), tables, core);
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

pub fn ph2(a: u64, b: u64) -> u64 {
    let mut x = (a ^ 0x9E37_79B9_7F4A_7C15u64).wrapping_add(b.wrapping_mul(0xD6E8_FEB8_6659_FD93));
    x ^= x >> 32;
    x = x.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    x ^= x >> 29;
    x
}

pub fn ph3(a: u64, b: u64, c: u64) -> u64 {
    ph2(ph2(a, b), c)
}
