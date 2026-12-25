#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::if_same_then_else,
    clippy::identity_op,
    clippy::needless_late_init,
    clippy::unnecessary_cast,
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::manual_memcpy
)]
#![allow(missing_docs)]
// SPDX-License-Identifier: GPL-3.0-only

//! PVQ combinatorial tables from `src/opus/cwrs.h`.

/// Maximum vector length (`CW_N`).
pub const CW_N: usize = 208;
/// Row stride (`CW_W`).
pub const CW_W: usize = CW_N + 3;
/// Overflow sentinel (`CW_BAD`).
pub const CW_BAD: u32 = 0xFFFF_FFFF;

/// The `U[n][k]` table.
pub struct Cw {
    u: Vec<u32>,
}

impl Cw {
    /// `cw_new`.
    pub fn new() -> Self {
        let u = vec![0u32; CW_W * CW_W];
        let mut this = Self { u };
        for k in 0..CW_W {
            this.set(0, k, u32::from(k == 0));
        }
        for n in 1..CW_W {
            this.set(n, 0, 0);
            for k in 1..CW_W {
                let v = this.get(n - 1, k) as u64
                    + this.get(n, k - 1) as u64
                    + this.get(n - 1, k - 1) as u64;
                this.set(n, k, if v >= CW_BAD as u64 { CW_BAD } else { v as u32 });
            }
        }
        this
    }

    #[inline]
    fn idx(n: usize, k: usize) -> usize {
        n * CW_W + k
    }

    #[inline]
    fn get(&self, n: usize, k: usize) -> u32 {
        self.u[Self::idx(n, k)]
    }

    #[inline]
    fn set(&mut self, n: usize, k: usize, v: u32) {
        self.u[Self::idx(n, k)] = v;
    }

    /// `CW_U`.
    #[inline]
    pub fn u(&self, n: usize, k: usize) -> u32 {
        self.get(n, k)
    }

    /// `cw_V`.
    pub fn v(&self, n: i32, k: i32) -> u32 {
        if n < 0 || n as usize > CW_N || k < 0 || k as usize + 1 > CW_N + 2 {
            return CW_BAD;
        }
        let (n, k) = (n as usize, k as usize);
        let a = self.get(n, k);
        let b = self.get(n, k + 1);
        if a == CW_BAD || b == CW_BAD {
            return CW_BAD;
        }
        let v = a as u64 + b as u64;
        if v >= CW_BAD as u64 {
            CW_BAD
        } else {
            v as u32
        }
    }

    /// `cw_dec`.
    pub fn dec(&self, n: i32, mut k: i32, mut i: u32, y: &mut [i32]) {
        if k == 0 {
            for s in y.iter_mut().take(n as usize) {
                *s = 0;
            }
            return;
        }
        if n == 1 {
            y[0] = if i != 0 { -k } else { k };
            return;
        }
        let mut at = 0usize;
        let mut nn = n;
        while nn > 2 {
            y[at] = self.step(nn, &mut k, &mut i);
            at += 1;
            nn -= 1;
        }
        self.two(k, i, &mut y[at..at + 2]);
    }

    pub fn step(&self, n: i32, k: &mut i32, i: &mut u32) -> i32 {
        let val;
        if *k >= n {
            let p = self.get(n as usize, (*k + 1) as usize);
            let s = if *i >= p { -1 } else { 0 };
            if s != 0 {
                *i -= p;
            }
            let k0 = *k;
            let q = self.get(n as usize, n as usize);
            if q > *i {
                *k = n;
                loop {
                    *k -= 1;
                    let p = self.get(n as usize, *k as usize);
                    if p <= *i {
                        break;
                    }
                }
            } else {
                loop {
                    let p = self.get(n as usize, *k as usize);
                    if p <= *i {
                        break;
                    }
                    *k -= 1;
                }
            }
            let p = self.get(n as usize, *k as usize);
            *i -= p;
            val = (k0 - *k + s) ^ s;
        } else {
            let p = self.get(n as usize, *k as usize);
            let q = self.get(n as usize, (*k + 1) as usize);
            if p <= *i && *i < q {
                *i -= p;
                return 0;
            }
            let s = if *i >= q { -1 } else { 0 };
            if s != 0 {
                *i -= q;
            }
            let k0 = *k;
            loop {
                *k -= 1;
                let p = self.get(n as usize, *k as usize);
                if p <= *i {
                    break;
                }
            }
            let p = self.get(n as usize, *k as usize);
            *i -= p;
            val = (k0 - *k + s) ^ s;
        }
        val
    }

    pub fn two(&self, mut k: i32, mut i: u32, y: &mut [i32]) {
        let p = 2 * k as u32 + 1;
        let s = if i >= p { -1 } else { 0 };
        let k0 = k;
        if s != 0 {
            i -= p;
        }
        k = ((i + 1) >> 1) as i32;
        if k != 0 {
            i -= 2 * k as u32 - 1;
        }
        y[0] = (k0 - k + s) ^ s;
        let s2 = -(i as i32);
        y[1] = (k + s2) ^ s2;
    }

    /// `cw_enc`.
    pub fn enc(&self, n: i32, k: i32, y: &[i32]) -> u32 {
        if k == 0 {
            return 0;
        }
        if n == 1 {
            return u32::from(y[0] < 0);
        }
        self.idx_for(
            n,
            y,
            n - 1,
            u32::from(y[n as usize - 1] < 0),
            y[n as usize - 1].abs(),
        )
    }

    fn idx_for(&self, n: i32, y: &[i32], a: i32, mut i: u32, mut k: i32) -> u32 {
        let mut j = a - 1;
        while j >= 0 {
            i += self.get(k as usize, (n - j) as usize);
            k += y[j as usize].abs();
            if y[j as usize] < 0 {
                i += self.get((k + 1) as usize, (n - j) as usize);
            }
            j -= 1;
        }
        i
    }
}

impl Default for Cw {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values() {
        let cw = Cw::new();
        assert_eq!(cw.v(4, 2), 32);
        assert_eq!(cw.v(3, 1), 6);
    }
}

#[cfg(test)]
mod roundtrip_tests {
    use super::*;

    fn gen(n: usize, k: i32, y: &mut [i32], at: usize, out: &mut Vec<Vec<i32>>) {
        if at == n {
            if y.iter().map(|v| v.abs()).sum::<i32>() == k {
                out.push(y.to_vec());
            }
            return;
        }
        let left = k - y[..at].iter().map(|v| v.abs()).sum::<i32>();
        let mut m = left.abs();
        loop {
            y[at] = m;
            gen(n, k, y, at + 1, out);
            if m == 0 {
                y[at] = 0;
                gen(n, k, y, at + 1, out);
                break;
            }
            y[at] = -m;
            gen(n, k, y, at + 1, out);
            m -= 1;
        }
    }

    #[test]
    fn dec_enc_inverse() {
        let cw = Cw::new();
        for n in 1..=6usize {
            for k in 0..=6i32 {
                let mut y = vec![0i32; n];
                let mut all = Vec::new();
                gen(n, k, &mut y, 0, &mut all);
                for v in all {
                    let idx = cw.enc(n as i32, k, &v);
                    let mut d = vec![0i32; n];
                    cw.dec(n as i32, k, idx, &mut d);
                    assert_eq!(d, v, "n={n} k={k} idx={idx}");
                }
            }
        }
    }
}
