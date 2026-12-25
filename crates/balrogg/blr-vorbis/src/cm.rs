// SPDX-License-Identifier: GPL-3.0-only

//! Context-mixing bit coder (`src/coder/cm.c`, `cmmix.h`).

#![allow(clippy::needless_range_loop)]

use std::sync::OnceLock;

use blr_core::rc::{adapt_packed, adapt_prob, packed_prob, Decoder, Encoder, RC_ALIM};

/// Number of mixer stages in the Vorbis model.
pub const CM_NST: usize = 5;
/// Number of weights per mixer input.
pub const CM_NI: usize = 8;
/// APM slots.
pub const CM_APMN: usize = 33;
/// APM update shift.
pub const CM_APMR: i32 = 5;
/// Staged APM threshold.
pub const CM_APMS: u32 = 65536;
/// Learning-rate decay period.
pub const CM_LRH: u64 = 65536;

const CM_SQT: [i32; 33] = [
    1, 2, 3, 6, 10, 16, 27, 45, 73, 120, 194, 310, 488, 747, 1101, 1546, 2047, 2549, 2994, 3348,
    3607, 3785, 3901, 3975, 4022, 4050, 4068, 4079, 4085, 4089, 4092, 4093, 4094,
];

struct Tables {
    str16: [i16; 65536],
    nex: [[u8; 4]; 256],
    nexd: [i8; 256],
    squash16: [u16; 4096],
    apmid: [u16; CM_APMN],
}

fn squash(d: i32) -> i32 {
    let d = d.clamp(-2047, 2047);
    let u = (d + 2048) as u32;
    let i = (u >> 7) as usize;
    let w = (u & 127) as i32;
    ((CM_SQT[i] * 2048 + 64) + ((CM_SQT[i + 1] - CM_SQT[i]) * 16) * w) >> 7
}

fn build() -> Tables {
    let mut t = Tables {
        str16: [0; 65536],
        nex: [[0; 4]; 256],
        nexd: [0; 256],
        squash16: [0; 4096],
        apmid: [0; CM_APMN],
    };
    for x in -2048..2048 {
        t.squash16[(x + 2048) as usize] = squash(x) as u16;
    }
    let mut pi = 0usize;
    for x in -2047..=2047 {
        let i = squash(x) as usize;
        for slot in &mut t.str16[pi..=i.min(65535)] {
            *slot = x as i16;
        }
        pi = i + 1;
    }
    for slot in &mut t.str16[pi.min(65536)..] {
        *slot = 2047;
    }
    for i in 0..CM_APMN {
        t.apmid[i] = squash((i as i32 * 128 - 2048).min(2047)) as u16;
    }

    let mut ilogt = [0u8; 256];
    let mut xx: u32 = 14_155_776;
    for i in 2..256u32 {
        xx = xx.wrapping_add(774_541_002 / (i * 2 - 1));
        ilogt[i as usize] = (xx >> 24) as u8;
    }
    let b = [42i32, 41, 13, 6, 5];
    let mut tab = [[[0u8; 2]; 65]; 65];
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
                    for a in hi + 1..=hi + lo {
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
                tab[xv as usize][j as usize][0] = st;
                tab[xv as usize][j as usize][1] = n as u8;
                st += n as u8;
            }
        }
    }
    st = 0;
    for i in 0..64i32 {
        for j in 0..=i {
            let xv = i - j;
            for _ in 0..tab[xv as usize][j as usize][1] {
                let (mut x0, mut y0, mut x1, mut y1) = (xv, j, xv, j);
                if st < 15 {
                    x0 += 1;
                    y1 += 1;
                    t.nex[st as usize][0] =
                        tab[x0 as usize][y0 as usize][0] + st - tab[xv as usize][j as usize][0];
                    t.nex[st as usize][1] = tab[x1 as usize][y1 as usize][0] + st
                        - tab[xv as usize][j as usize][0]
                        + if xv > 0 {
                            tab[(xv - 1) as usize][(j + 1) as usize][1]
                        } else {
                            0
                        };
                } else {
                    for bb in 0..2 {
                        let (mut p, mut q) = if bb == 0 { (x0, y0) } else { (x1, y1) };
                        let mut sw = false;
                        if p < q {
                            std::mem::swap(&mut p, &mut q);
                            sw = true;
                        }
                        if (bb != 0) ^ sw {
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
                        while tab[p as usize][q as usize][1] == 0 {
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
                        if bb == 0 {
                            x0 = p;
                            y0 = q;
                        } else {
                            x1 = p;
                            y1 = q;
                        }
                    }
                    t.nex[st as usize][0] = tab[x0 as usize][y0 as usize][0];
                    t.nex[st as usize][1] = tab[x1 as usize][y1 as usize][0]
                        + u8::from(tab[x1 as usize][y1 as usize][1] > 1);
                }
                t.nex[st as usize][2] = xv as u8;
                t.nex[st as usize][3] = j as u8;
                st += 1;
            }
        }
    }
    assert_eq!(st, 253, "bit-history state count");
    for i in 0..256 {
        t.nexd[i] = i8::from(t.nex[i][3] == 0) - i8::from(t.nex[i][2] == 0);
    }
    t
}

#[inline]
fn stretch(prob: u32) -> i16 {
    if prob == 0 {
        // The C array is followed by `cm_nex[0][0..2]`, i.e. a short 0x0100.
        256
    } else {
        tables().str16[(65536 - prob) as usize]
    }
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(build)
}

#[derive(Clone)]
struct Stage {
    hist: Vec<u8>,
    sm: [u64; 256],
    hist2: Option<Vec<u8>>,
    sm2: Option<[u64; 256]>,
    w: Vec<i16>,
}

#[derive(Clone, Copy)]
struct MixIn {
    v: [i16; CM_NI],
}

#[inline]
fn mix_in6(a: i32, bd: u32, e: i32, f: i32) -> MixIn {
    MixIn {
        v: [
            a as i16,
            bd as i16,
            256,
            (bd >> 16) as i16,
            e as i16,
            f as i16,
            0,
            0,
        ],
    }
}

#[inline]
fn mix_dot(t: &MixIn, w: &[i16], plain: bool) -> i32 {
    let n = if plain { 4 } else { CM_NI };
    let mut s = 0i32;
    let mut i = 0;
    while i < n {
        s += (i32::from(t.v[i]) * i32::from(w[i]) + i32::from(t.v[i + 1]) * i32::from(w[i + 1]))
            >> 8;
        i += 2;
    }
    s
}

#[inline]
fn mix_train(t: &MixIn, w: &mut [i16], e: i32, plain: bool) {
    let n = if plain { 4 } else { CM_NI };
    for i in 0..n {
        let v = i32::from(w[i]) + ((((i32::from(t.v[i]) * e * 2) >> 16) + 1) >> 1);
        w[i] = v.clamp(-32768, 32767) as i16;
    }
}

#[inline]
fn sm_state(p: u32, count: u32, state: usize, tb: &Tables) -> u64 {
    let b = tb.str16[p as usize] as i32;
    let bd = (b as u16 as u32) | (((b * i32::from(tb.nexd[state])) as u16 as u32) << 16);
    ((bd as u64) << 32) | ((p as u64) << 16) | u64::from(count)
}

#[inline]
fn rate(count: u32) -> u32 {
    65535 / (count + 3)
}

/// Context-mixing coder state.
pub struct Cm {
    st: Vec<Stage>,
    nst: usize,
    nsel: usize,
    lr: i32,
    hmask: u32,
    lrt: i32,
    lr0: i32,
    nmix: u32,
    dlim: i32,
    apm: Option<Vec<u16>>,
    apmn: u32,
    apmu: u32,
    apms: bool,
    actx: [u32; 2],
    w2: Option<Vec<i16>>,
    nsel2: u32,
    sel2: u32,
    xt: bool,
    h2on: bool,
    /// Secondary-history base hash.
    pub h2b: u32,
    /// Secondary-history extra hash.
    pub h2x: u32,
}

impl Cm {
    /// Create a mixer with `nst` stages, a `bits`-bit history mask and
    /// `nsel` weight selectors.
    pub fn new(nst: usize, bits: u32, nsel: usize, lr: i32) -> Self {
        assert!((1..=31).contains(&lr), "mixer learning rate out of range");
        let tb = tables();
        let hmask = (1u32 << bits) - 1;
        let mut st = Vec::with_capacity(nst);
        for _ in 0..nst {
            let mut sm = [0u64; 256];
            for k in 0..256 {
                let (n0, n1) = (u32::from(tb.nex[k][2]), u32::from(tb.nex[k][3]));
                let (n0, n1) = if n0 == 0 {
                    (n0, n1 * 64)
                } else if n1 == 0 {
                    (n0 * 64, n1)
                } else {
                    (n0, n1)
                };
                let p = (65535 * (n1 + 1) / (n0 + n1 + 2)).clamp(1, 65534);
                sm[k] = sm_state(p, 0, k, tb);
            }
            let mut w = vec![0i16; nsel * CM_NI];
            for k in 0..nsel {
                w[k * CM_NI] = 32767;
            }
            st.push(Stage {
                hist: vec![0; (hmask + 1) as usize],
                sm,
                hist2: None,
                sm2: None,
                w,
            });
        }
        Self {
            st,
            nst,
            nsel,
            lr,
            hmask,
            lrt: lr,
            lr0: lr,
            nmix: 0,
            dlim: 0,
            apm: None,
            apmn: 0,
            apmu: 0,
            apms: false,
            actx: [0; 2],
            w2: None,
            nsel2: 0,
            sel2: 0,
            xt: false,
            h2on: false,
            h2b: 0,
            h2x: 0,
        }
    }

    /// Install the initial weight vectors.
    pub fn prior(&mut self, w: &[[i16; 4]], lr0: i32) {
        for (s, ws) in self.st.iter_mut().zip(w.iter()) {
            for k in 0..self.nsel {
                s.w[k * CM_NI..k * CM_NI + 4].copy_from_slice(&ws[..]);
            }
        }
        self.lrt = lr0;
        self.lr0 = lr0;
        self.xt = true;
    }

    /// Create the second weight bank.
    pub fn second(&mut self, nsel2: u32) {
        self.nsel2 = nsel2;
        self.xt = true;
        let mut w2 = vec![0i16; self.nst * nsel2 as usize * CM_NI];
        for i in 0..self.nst {
            for k in 0..nsel2 as usize {
                w2[(i * nsel2 as usize + k) * CM_NI..][..CM_NI]
                    .copy_from_slice(&self.st[i].w[k * CM_NI..][..CM_NI]);
            }
        }
        self.w2 = Some(w2);
    }

    /// Enable the secondary history bank.
    pub fn hist2(&mut self) {
        self.h2on = true;
        self.xt = true;
        for s in &mut self.st {
            s.hist2 = Some(vec![0; (self.hmask + 1) as usize]);
            s.sm2 = Some(s.sm);
        }
    }

    /// Enable secondary estimation.
    pub fn apm(&mut self, n0: u32, n1: u32, staged: bool) {
        self.apmn = n0;
        self.apmu = 0;
        self.apms = staged;
        self.xt = true;
        self.apm = Some(vec![0; self.nst * (n0 + n1) as usize * CM_APMN]);
    }

    /// Set the escape probability slot count for `dq` adaptation.
    pub fn set_dlim(&mut self, dlim: i32) {
        self.dlim = dlim;
    }

    /// Set the secondary weight selector.
    pub fn set_sel2(&mut self, sel2: u32) {
        self.sel2 = sel2;
    }

    /// Set the APM contexts.
    pub fn set_actx(&mut self, a0: u32, a1: u32) {
        self.actx = [a0, a1];
    }

    /// Number of stages.
    pub fn stages(&self) -> usize {
        self.nst
    }

    #[allow(clippy::too_many_arguments)]
    fn mix(
        &mut self,
        st: usize,
        sel: usize,
        h: u32,
        p: &mut u32,
        bit_in: i32,
        plain: bool,
        lean: bool,
        h2: i32,
        apm: i32,
        mut enc: Option<&mut Encoder>,
        mut dec: Option<&mut Decoder<'_>>,
        dq: Option<&mut u32>,
    ) -> i32 {
        if let Some(d) = dec.as_mut() {
            (*d).normalize();
        }
        if lean && plain && !self.xt {
            return self.mix0(
                st,
                sel,
                h,
                p,
                bit_in,
                plain,
                enc.as_deref_mut(),
                dec.as_deref_mut(),
            );
        }
        let tb = tables();
        let stage = &mut self.st[st];
        let sp = (h & self.hmask) as usize;
        let state = stage.hist[sp] as usize;
        let w = &mut stage.w[sel * CM_NI..sel * CM_NI + CM_NI];
        let pst = *p;
        let prob = packed_prob(pst);
        let smv = stage.sm[state];
        let x = smv as u32;
        let ps = x >> 16;
        let bd = (smv >> 32) as u32;
        let mut input = mix_in6(stretch(prob) as i32, bd, 0, 0);
        if !plain {
            if let Some(q) = dq.as_deref() {
                input.v[6] = stretch(packed_prob(*q));
            }
            if h2 > 0 || (h2 != 0 && self.h2on) {
                let hh = cm_hst(self.h2b, self.h2x, st as u32);
                let sp2 = (hh & self.hmask) as usize;
                let st2 = stage.hist2.as_ref().unwrap()[sp2] as usize;
                let sm2 = stage.sm2.as_ref().unwrap()[st2];
                input.v[7] = (sm2 >> 32) as i16;
            }
        }
        let w2 = self
            .w2
            .as_ref()
            .map(|w2| &w2[(st * self.nsel2 as usize + self.sel2 as usize) * CM_NI..][..CM_NI]);
        let mut dot = mix_dot(&input, w, plain) >> 7;
        if let Some(w2) = w2 {
            dot = (dot + (mix_dot(&input, w2, plain) >> 7)) >> 1;
        }
        let base_pr = tb.squash16[(dot.clamp(-2047, 2047) + 2048) as usize];
        let mut pr = base_pr;
        let mut a = None;
        if apm > 0 || (apm != 0 && self.apm.is_some()) {
            let u = (dot.clamp(-2047, 2047) + 2048) as u32;
            let ak = (u >> 7) as usize;
            let aw = u & 127;
            let n0 = self.apmn as usize;
            let a0 = ((st * n0 + self.actx[0] as usize) * CM_APMN + ak) as usize;
            let a1 =
                ((self.nst * n0 + (self.actx[1] as usize) * self.nst + st) * CM_APMN + ak) as usize;
            let arr = self.apm.as_ref().unwrap();
            let pf = (cm_apm_at(arr, a0, ak, aw) + cm_apm_at(arr, a1, ak, aw) + 1) >> 1;
            pr = pf.clamp(16, 65504) as u16;
            a = Some((a0, a1, ak, aw));
        }
        let bit = if let Some(d) = dec {
            i32::from(d.decode_bit_ready(65536u32 - u32::from(pr)))
        } else {
            let b = bit_in;
            enc.unwrap()
                .encode_bit_raw(65536u32 - u32::from(pr), b != 0);
            b
        };
        if let Some((a0, a1, ak, aw)) = a {
            let r = if self.apms && self.apmu >= CM_APMS {
                CM_APMR + 1
            } else {
                CM_APMR
            };
            self.apmu += 1;
            let arr = self.apm.as_mut().unwrap();
            cm_apm_up(arr, a0, ak, aw, bit, r);
            cm_apm_up(arr, a1, ak, aw, bit, r);
        }
        stage.hist[sp] = tb.nex[state][bit as usize];
        let nv = adapt_prob(ps, rate(x & 0xffff), bit == 0);
        stage.sm[state] = sm_state(
            u32::from(nv),
            (x & 0xffff) + u32::from((x & 0xffff) < u32::from(RC_ALIM)),
            state,
            tb,
        );
        if (h2 > 0 || (h2 != 0 && self.h2on)) && !plain {
            let hh = cm_hst(self.h2b, self.h2x, st as u32);
            let sp2 = (hh & self.hmask) as usize;
            let sm2 = stage.sm2.as_ref().unwrap()[stage.hist2.as_ref().unwrap()[sp2] as usize];
            let x2 = sm2 as u32;
            let st2 = stage.hist2.as_ref().unwrap()[sp2] as usize;
            stage.hist2.as_mut().unwrap()[sp2] = tb.nex[st2][bit as usize];
            let nv2 = adapt_prob(x2 >> 16, rate(x2 & 0xffff), bit == 0);
            stage.sm2.as_mut().unwrap()[st2] = sm_state(
                u32::from(nv2),
                (x2 & 0xffff) + u32::from((x2 & 0xffff) < u32::from(RC_ALIM)),
                st2,
                tb,
            );
        }
        if self.lr0 != self.lr {
            self.nmix = self.nmix.wrapping_add(1);
            if self.nmix & 1023 == 0 {
                self.lrt = self.lr
                    + (((self.lr0 - self.lr) as i64 * CM_LRH as i64)
                        / (CM_LRH as i64 + self.nmix as i64)) as i32;
                if self.lrt == self.lr {
                    self.lr0 = self.lr;
                }
            }
        }
        let e = ((bit << 12) - i32::from(base_pr >> 4)) * self.lrt;
        mix_train(&input, w, e, plain);
        if let Some(w2) = self.w2.as_mut() {
            let off = (st * self.nsel2 as usize + self.sel2 as usize) * CM_NI;
            mix_train(&input, &mut w2[off..off + CM_NI], e, plain);
        }
        *p = adapt_packed(pst, i32::from(RC_ALIM), bit != 0);
        if !plain {
            if let Some(q) = dq {
                *q = adapt_packed(*q, self.dlim, bit != 0);
            }
        }
        bit
    }

    #[allow(clippy::too_many_arguments)]
    fn mix0(
        &mut self,
        st: usize,
        sel: usize,
        h: u32,
        p: &mut u32,
        bit_in: i32,
        plain: bool,
        enc: Option<&mut Encoder>,
        dec: Option<&mut Decoder<'_>>,
    ) -> i32 {
        let tb = tables();
        let stage = &mut self.st[st];
        let sp = (h & self.hmask) as usize;
        let state = stage.hist[sp] as usize;
        let w = &mut stage.w[sel * CM_NI..sel * CM_NI + CM_NI];
        let pst = *p;
        let prob = packed_prob(pst);
        let smv = stage.sm[state];
        let x = smv as u32;
        let ps = x >> 16;
        let bd = (smv >> 32) as u32;
        let input = mix_in6(stretch(prob) as i32, bd, 0, 0);
        let dot = mix_dot(&input, w, plain) >> 7;
        let pr = tb.squash16[(dot.clamp(-2047, 2047) + 2048) as usize];
        let bit = if let Some(d) = dec {
            i32::from(d.decode_bit_ready(65536u32 - u32::from(pr)))
        } else {
            let b = bit_in;
            enc.unwrap()
                .encode_bit_raw(65536u32 - u32::from(pr), b != 0);
            b
        };
        stage.hist[sp] = tb.nex[state][bit as usize];
        let nv = adapt_prob(ps, rate(x & 0xffff), bit == 0);
        stage.sm[state] = sm_state(
            u32::from(nv),
            (x & 0xffff) + u32::from((x & 0xffff) < u32::from(RC_ALIM)),
            state,
            tb,
        );
        mix_train(
            &input,
            w,
            ((bit << 12) - i32::from(pr >> 4)) * self.lr,
            plain,
        );
        *p = adapt_packed(pst, i32::from(RC_ALIM), bit != 0);
        bit
    }

    /// Code one bit with the standard eight-input mixer.
    #[allow(clippy::too_many_arguments)]
    pub fn bit(
        &mut self,
        st: usize,
        sel: usize,
        h: u32,
        p: &mut u32,
        bit: i32,
        enc: Option<&mut Encoder>,
        dec: Option<&mut Decoder<'_>>,
        dq: Option<&mut u32>,
    ) -> i32 {
        self.mix(st, sel, h, p, bit, false, false, -1, -1, enc, dec, dq)
    }

    /// Code one bit with the plain four-input mixer.
    #[allow(clippy::too_many_arguments)]
    pub fn plain(
        &mut self,
        st: usize,
        sel: usize,
        h: u32,
        p: &mut u32,
        bit: i32,
        enc: Option<&mut Encoder>,
        dec: Option<&mut Decoder<'_>>,
    ) -> i32 {
        self.mix(st, sel, h, p, bit, true, true, 0, -1, enc, dec, None)
    }
}

#[inline]
fn cm_hst(base: u32, xr: u32, e: u32) -> u32 {
    let h = base.wrapping_add(e.wrapping_mul(110_002_499));
    h ^ (h >> 9) ^ xr ^ (e >> 6)
}

#[inline]
fn cm_apm_at(a: &[u16], at: usize, k: usize, w: u32) -> u32 {
    let tb = tables();
    let a0 = u32::from(a[at] ^ tb.apmid[k]);
    let a1 = u32::from(a[at + 1] ^ tb.apmid[k + 1]);
    (a0 * (128 - w) + a1 * w) >> 7
}

#[inline]
fn cm_apm_up(a: &mut [u16], at: usize, k: usize, w: u32, bit: i32, r: i32) {
    let tb = tables();
    let t = if bit != 0 { 65535 } else { 0 };
    let a0 = i32::from(a[at] ^ tb.apmid[k]);
    let a1 = i32::from(a[at + 1] ^ tb.apmid[k + 1]);
    let a0 = a0 + (((t - a0) * (128 - w as i32)) >> (r + 7));
    let a1 = a1 + (((t - a1) * w as i32) >> (r + 7));
    a[at] = (a0 as u16) ^ tb.apmid[k];
    a[at + 1] = (a1 as u16) ^ tb.apmid[k + 1];
}
