// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis floor type 1 (`floors`, `fl_sort` in `setup.c`).

#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::needless_range_loop)]

use crate::codebook::{f, m, Ctx, Reader};

/// Maximum number of floor classes.
pub const VB_MAXCLASS: usize = 16;
/// Maximum number of floor partitions.
pub const VB_MAXPART: usize = 32;
/// Maximum number of floor posts.
pub const VB_MAXPOST: usize = 256;

/// One Vorbis floor.
#[derive(Clone)]
pub struct Floor {
    /// Partition count.
    pub parts: u32,
    /// Multiplier index.
    pub mult: u32,
    /// Quantiser value.
    pub quant: u32,
    /// Post count.
    pub posts: u32,
    /// X range.
    pub rng: u32,
    /// Partition classes.
    pub pcls: [u8; VB_MAXPART],
    /// Class dimensions.
    pub cdim: [u8; VB_MAXCLASS],
    /// Class subclasses.
    pub csub: [u8; VB_MAXCLASS],
    /// Class master books.
    pub cbook: [i32; VB_MAXCLASS],
    /// Class subclass books.
    pub csb: [[i32; 8]; VB_MAXCLASS],
    /// X positions.
    pub x: [u32; VB_MAXPOST],
    /// Sorted post order.
    pub srt: [u8; VB_MAXPOST],
    /// Lower neighbour.
    pub lo: [u8; VB_MAXPOST],
    /// Upper neighbour.
    pub hi: [u8; VB_MAXPOST],
    /// Reciprocal range.
    pub rdx: [u64; VB_MAXPOST],
}

impl Default for Floor {
    fn default() -> Self {
        Self {
            parts: 0,
            mult: 0,
            quant: 0,
            posts: 0,
            rng: 0,
            pcls: [0; VB_MAXPART],
            cdim: [0; VB_MAXCLASS],
            csub: [0; VB_MAXCLASS],
            cbook: [0; VB_MAXCLASS],
            csb: [[0; 8]; VB_MAXCLASS],
            x: [0; VB_MAXPOST],
            srt: [0; VB_MAXPOST],
            lo: [0; VB_MAXPOST],
            hi: [0; VB_MAXPOST],
            rdx: [0; VB_MAXPOST],
        }
    }
}

const QUANT: [u32; 4] = [256, 128, 86, 64];

fn rcp(d: u32) -> u64 {
    if d == 0 {
        0
    } else {
        ((1u64 << 40) + u64::from(d) - 1) / u64::from(d)
    }
}

fn fl_sort(f: &mut Floor) {
    for i in 0..f.posts as usize {
        f.srt[i] = i as u8;
        let mut j = i;
        while j > 0 && f.x[f.srt[j - 1] as usize] > f.x[f.srt[j] as usize] {
            f.srt.swap(j, j - 1);
            j -= 1;
        }
    }
    for i in 1..f.posts as usize {
        assert!(f.x[f.srt[i] as usize] != f.x[f.srt[i - 1] as usize]);
    }
    for i in 0..f.posts as usize {
        let (mut lo, mut hi) = (0usize, 1usize);
        for j in 0..i {
            if f.x[j] < f.x[i] && f.x[j] >= f.x[lo] {
                lo = j;
            }
            if f.x[j] > f.x[i] && f.x[j] <= f.x[hi] {
                hi = j;
            }
        }
        f.lo[i] = lo as u8;
        f.hi[i] = hi as u8;
        f.rdx[i] = if f.x[hi] > f.x[lo] {
            rcp(f.x[hi] - f.x[lo])
        } else {
            0
        };
    }
}

pub(crate) fn floors(r: &mut Reader) -> Option<Vec<Floor>> {
    let nt = r.fld(m::NTIME, 6, 0)? + 1;
    for _ in 0..nt {
        r.cst(16, 0)?;
    }
    let nf = r.fld(m::NFLOOR, 6, 0)? + 1;
    let mut floors = Vec::with_capacity(nf as usize);
    for _ in 0..nf {
        let ft = r.tfld(f::FLTYPE, 1, 16)?;
        if ft != 1 {
            return None;
        }
        let mut q = Floor::default();
        q.parts = r.fld(m::PART, 5, 0)?;
        if q.parts as usize > VB_MAXPART {
            return None;
        }
        let mut nc = 0usize;
        for i in 0..q.parts as usize {
            q.pcls[i] = r.fld(m::PCLS, 4, 0)? as u8;
            if q.pcls[i] as usize >= VB_MAXCLASS {
                return None;
            }
            nc = nc.max(q.pcls[i] as usize + 1);
        }
        for i in 0..nc {
            q.cdim[i] = (r.tfld(f::CDIM, 3, 3)? + 1) as u8;
            let sub = r.tfld(f::CSUB, 2, 2)?;
            q.csub[i] = sub as u8;
            q.cbook[i] = -1;
            if sub != 0 {
                q.cbook[i] = r.fld(m::MBOOK, 8, 0)? as i32;
            }
            for j in 0..(1usize << sub) {
                let pb = r.pb();
                let v = r.fld(m::SBOOK, 8, pb)?;
                r.set_pb(v);
                q.csb[i][j] = v as i32 - 1;
            }
        }
        q.mult = r.tfld(f::FMUL, 2, 2)? + 1;
        q.quant = QUANT[q.mult as usize - 1];
        q.rng = r.tfld(f::RANGE, 4, 4)?;
        q.x[0] = 0;
        q.x[1] = 1u32 << q.rng;
        q.posts = 2;
        for i in 0..q.parts as usize {
            for _ in 0..q.cdim[q.pcls[i] as usize] {
                if q.posts as usize >= VB_MAXPOST {
                    return None;
                }
                q.x[q.posts as usize] = r.fld(m::FX, q.rng, 0)?;
                q.posts += 1;
            }
        }
        fl_sort(&mut q);
        floors.push(q);
    }
    Some(floors)
}

/// Parse the floor section starting at bit `pos`.
pub fn parse_floors(packet: &[u8], pos: usize, ctx: &mut Ctx) -> Option<(usize, Vec<Floor>)> {
    let mut r = Reader::new_at(packet, pos, ctx);
    let floors = floors(&mut r)?;
    let pos = r.pos();
    Some((pos, floors))
}

/// Hash floor fields for differential tests.
pub fn floor_hash(f: &Floor) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    let mut add = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(1_099_511_628_211);
    };
    add(u64::from(f.parts));
    add(u64::from(f.mult));
    add(u64::from(f.quant));
    add(u64::from(f.posts));
    add(u64::from(f.rng));
    for i in 0..VB_MAXPART {
        add(u64::from(f.pcls[i]));
    }
    for i in 0..VB_MAXCLASS {
        add(u64::from(f.cdim[i]));
        add(u64::from(f.csub[i]));
        add(f.cbook[i] as u32 as u64);
        for j in 0..8 {
            add(f.csb[i][j] as u32 as u64);
        }
    }
    for i in 0..VB_MAXPOST {
        add(u64::from(f.x[i]));
        add(u64::from(f.srt[i]));
        add(u64::from(f.lo[i]));
        add(u64::from(f.hi[i]));
        add(f.rdx[i]);
    }
    h
}
