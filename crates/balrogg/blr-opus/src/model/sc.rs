// SPDX-License-Identifier: GPL-3.0-only

//! Side-context model (`src/opus/side.c`).

use super::core::{om_hash, Core};

const SC_NI: usize = 8;
const SC_NW: usize = 512;
const SC_LIM: usize = 90;
const SC_LR: usize = 10;
const SC_LR2: usize = 32;

/// A side-model context descriptor (`scx`).
pub struct Scx {
    pub key: [u64; 8],
    pub pred: [i32; 8],
    pub n: i32,
    pub seed: i32,
    pub deep: i32,
}

/// Side-context model state.
pub struct Sc {
    pub(crate) scw: [[i32; SC_NI]; SC_NW],
    pub(crate) rt: [i32; SC_LIM + 1],
    pub(crate) str: [i16; 4096],
    pub(crate) lg: [i16; 1025],
    pub(crate) sct: Vec<[u32; 16]>,
    pub(crate) scb: u32,
    pub(crate) lr: i32,
    pub(crate) squash16: [u16; 4096],
}

pub(crate) fn lg_frac(m: u32, k: i32, n: i32) -> u32 {
    let mut y = (m as u64) << (30 - k);
    let mut r = 0u32;
    for _ in 0..n {
        y = (y * y) >> 30;
        r <<= 1;
        if y >= (2u64 << 30) {
            y >>= 1;
            r |= 1;
        }
    }
    r
}

fn squash(d: i32) -> i32 {
    const SQT: [i32; 33] = [
        1, 2, 3, 6, 10, 16, 27, 45, 73, 120, 194, 310, 488, 747, 1101, 1546, 2047, 2549, 2994,
        3348, 3607, 3785, 3901, 3975, 4022, 4050, 4068, 4079, 4085, 4089, 4092, 4093, 4094,
    ];
    let d = d.clamp(-2047, 2047);
    let u = (d + 2048) as u32;
    let i = (u >> 7) as usize;
    let w = u & 127;
    ((SQT[i] * 2048 + 64) + (SQT[i + 1] - SQT[i]) * 16 * w as i32) >> 7
}

impl Default for Sc {
    fn default() -> Self {
        Self::new()
    }
}

impl Sc {
    pub fn new() -> Self {
        let mut s = Self {
            scw: [[0; SC_NI]; SC_NW],
            rt: [0; SC_LIM + 1],
            str: [0; 4096],
            lg: [0; 1025],
            sct: vec![[0; 16]; 1 << 18],
            scb: 18,
            lr: SC_LR as i32,
            squash16: [0; 4096],
        };
        for (i, r) in s.rt.iter_mut().enumerate() {
            *r = 32768 * 2 / (2 * i as i32 + 3);
        }
        for w in s.scw.iter_mut() {
            w[0] = 12288;
            for x in w.iter_mut().skip(1) {
                *x = 2048;
            }
        }
        for x in -2048..=2047 {
            s.squash16[(x + 2048) as usize] = squash(x) as u16;
        }
        let mut pi = 0usize;
        for x in -2047..=2047 {
            let q = (s.squash16[(x + 2048) as usize] >> 4) as usize;
            for j in pi..=q.min(4095) {
                s.str[j] = x as i16;
            }
            pi = q + 1;
        }
        for j in pi.min(4096)..4096 {
            s.str[j] = 2047;
        }
        for i in 0..1025 {
            s.lg[i] = lg_frac(1024 + i as u32, 10, 12) as i16;
        }
        s
    }

    pub fn set_bits(&mut self, bits: u32, rate: bool) {
        self.scb = bits;
        self.lr = if rate { SC_LR2 as i32 } else { SC_LR as i32 };
        self.sct = vec![[0; 16]; 1usize << self.scb];
    }

    /// Snapshot of the generated tables, for differential tests.
    pub fn debug_tables(&self) -> (Vec<i16>, Vec<i16>, Vec<i32>, Vec<u16>) {
        let str = self.str.to_vec();
        let lg = self.lg.to_vec();
        let w = self.scw.iter().flat_map(|r| r.iter().copied()).collect();
        let sq = self.squash16.to_vec();
        (str, lg, w, sq)
    }
}

impl Sc {
    fn log(&self, x: u32) -> i32 {
        if x == 0 {
            return 0;
        }
        let e = 31 - x.leading_zeros() as i32;
        let m = if e >= 10 {
            x >> (e - 10)
        } else {
            x << (10 - e)
        };
        e * 4096 + self.lg[(m as usize).saturating_sub(1024).min(1024)] as i32
    }

    fn line(&mut self, key: u64) -> (usize, bool) {
        const K_GOLD: u64 = 0x9E37_79B9_7F4A_7C15;
        let idx = om_hash(key, 0xD6E8_FEB8_6659_FD93, self.scb) as usize;
        let chk = om_hash(key, K_GOLD, 32) | 1;
        let fresh = self.sct[idx][0] != chk;
        if fresh {
            self.sct[idx][0] = chk;
            for i in 1..16 {
                self.sct[idx][i] = 0x8000_0000;
            }
        }
        (idx, fresh)
    }

    fn seed(&mut self, line: usize, cum: &[u32], lo: i32, hi: i32) {
        for k in 1..16 {
            let (mut a, mut b) = (lo, hi);
            let d = if k >= 8 {
                3
            } else if k >= 4 {
                2
            } else if k >= 2 {
                1
            } else {
                0
            };
            for j in (0..d).rev() {
                if b - a <= 1 {
                    break;
                }
                let m = a + (b - a) / 2;
                if (k >> j) & 1 != 0 {
                    a = m;
                } else {
                    b = m;
                }
            }
            if b - a < 2 {
                continue;
            }
            let m = a + (b - a) / 2;
            let den = (cum[b as usize] - cum[a as usize]).max(1) as u64;
            let p = ((cum[b as usize] - cum[m as usize]) as u64 * 65535 / den) as u32;
            self.sct[line][k] = (p << 16) | 2;
        }
    }

    fn upd(&mut self, line: usize, slot: usize, bit: bool) {
        let s = &mut self.sct[line][slot];
        let n = (*s & 255) as usize;
        let p = (*s >> 16) as i32;
        let p = p + (((if bit { 65535 } else { 0 } - p) * self.rt[n.min(SC_LIM)]) >> 15);
        *s = (p as u32) << 16 | (if n < SC_LIM { n + 1 } else { n }) as u32;
    }

    fn st(&self, p1: u32) -> i32 {
        self.str[((p1 >> 4) as usize).min(4095)] as i32
    }

    fn code(core: &mut Core, p1: u32, bit: bool) -> bool {
        core.bit_raw((65536 - p1).clamp(16, 65520), bit)
    }

    fn mix(
        &mut self,
        core: &mut Core,
        st: &[i32],
        lines: &[Option<(usize, usize)>],
        ws: usize,
        bit: bool,
    ) -> bool {
        let n = st.len();
        let mut w = [0i32; 8];
        w[..n].copy_from_slice(&self.scw[ws][..n]);
        let mut dot = 0i32;
        for i in 0..n {
            dot += w[i] * st[i];
        }
        let d = (dot >> 14).clamp(-2047, 2047);
        let p1 = self.squash16[(d + 2048) as usize] as u32;
        let bit = Self::code(core, p1, bit);
        let err = (((bit as i32) << 12) - (p1 as i32 >> 4)) * self.lr;
        for i in 0..n {
            self.scw[ws][i] = (w[i] + ((st[i] * err + 0x20000) >> 18)).clamp(-131071, 131071);
        }
        for i in 1..n {
            if let Some((line, slot)) = lines[i] {
                self.upd(line, slot, bit);
            }
        }
        bit
    }

    /// Mix a 3-state logp context (`sc_mix` with two side lines).
    pub fn mix3(
        &mut self,
        core: &mut Core,
        p0: u32,
        key1: u64,
        key2: u64,
        ws: usize,
        bit: bool,
    ) -> bool {
        let (l1, _) = self.line(key1);
        let (l2, _) = self.line(key2);
        let st = [
            self.st(65536 - p0),
            self.st(self.sct[l1][1] >> 16),
            self.st(self.sct[l2][1] >> 16),
        ];
        self.mix(core, &st, &[None, Some((l1, 1)), Some((l2, 1))], ws, bit)
    }

    pub fn sym(
        &mut self,
        core: &mut Core,
        c: usize,
        inc: i32,
        cap: i32,
        pri: usize,
        v: &mut i32,
        x: &Scx,
        ws: usize,
    ) {
        let (n, ptot, tot0, f, blk) = core.ctx_snapshot(c);
        let (mut lo, mut hi) = (0i32, n as i32);
        let val = (*v).clamp(0, n as i32 - 1);
        let cum = if x.seed != 0 {
            core.prior_cumulative(pri)
        } else {
            Vec::new()
        };
        let mut tot = ptot + tot0;
        let mut dep = 0i32;
        let mut path = 1u32;
        let mut lines = [None; 8];
        let mut line_idx = [None; 8];
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            let mut na = 0u32;
            let mut i = lo as usize;
            while i < mid as usize && (i & 15) != 0 {
                na += f[i];
                i += 1;
            }
            while i + 16 <= mid as usize {
                na += blk[i >> 4];
                i += 16;
            }
            while i < mid as usize {
                na += f[i];
                i += 1;
            }
            let mut st = [0i32; 8];
            st[0] = (((self.log(tot - na) - self.log(na)) * 2839) >> 16).clamp(-2047, 2047);
            lines[0] = None;
            let bit;
            if dep < 4 {
                let slot = (path & ((1 << dep) - 1)) as usize | 1 << dep;
                for k in 0..x.n as usize {
                    let q = x.pred[k];
                    if q >= 0 {
                        let ps = if q < lo {
                            0
                        } else if q >= hi {
                            5
                        } else if q < mid {
                            1 + i32::from(q >= lo + (mid - lo) / 2)
                        } else {
                            3 + i32::from(q >= mid + (hi - mid) / 2)
                        };
                        if dep & 1 == 0 {
                            let (ln, fresh) = self.line(x.key[k] ^ ((dep as u64) << 32));
                            if fresh && (k as i32) < x.seed {
                                self.seed(ln, &cum, lo, hi);
                            }
                            line_idx[k] = Some(ln);
                        }
                        lines[k + 1] = Some((
                            line_idx[k].unwrap(),
                            1 + (dep & 1) as usize * 6 + ps as usize,
                        ));
                    } else {
                        if dep == 0 {
                            let (ln, fresh) = self.line(x.key[k] ^ (1u64 << 32));
                            if fresh && (k as i32) < x.seed {
                                self.seed(ln, &cum, lo, hi);
                            }
                            line_idx[k] = Some(ln);
                        }
                        lines[k + 1] = Some((line_idx[k].unwrap(), slot));
                    }
                    if let Some((ln, sl)) = lines[k + 1] {
                        st[k + 1] = self.st(self.sct[ln][sl] >> 16);
                    }
                }
                bit = self.mix(
                    core,
                    &st[..x.n as usize + 1],
                    &lines[..x.n as usize + 1],
                    ws * 16 + dep as usize,
                    val >= mid,
                );
            } else {
                let d = dep & 3;
                let slot = (path & ((1 << d) - 1)) as usize | 1 << d;
                for k in 0..x.deep as usize {
                    if dep & 3 == 0 {
                        let (ln, _fresh) =
                            self.line(x.key[x.seed as usize + k] ^ ((path as u64) << 32));
                        line_idx[k] = Some(ln);
                    }
                    lines[k + 1] = Some((line_idx[k].unwrap(), slot));
                    if let Some((ln, sl)) = lines[k + 1] {
                        st[k + 1] = self.st(self.sct[ln][sl] >> 16);
                    }
                }
                bit = self.mix(
                    core,
                    &st[..x.deep as usize + 1],
                    &lines[..x.deep as usize + 1],
                    ws * 16 + dep.min(15) as usize,
                    val >= mid,
                );
            }
            if bit {
                lo = mid;
                tot -= na;
            } else {
                hi = mid;
                tot = na;
            }
            path = path << 1 | bit as u32;
            dep += 1;
        }
        *v = lo;
        core.ctx_update_pub(c, lo as usize, inc, cap);
    }
}
