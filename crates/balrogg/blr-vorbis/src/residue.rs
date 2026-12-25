// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis residues (`residues` in `setup.c`).

#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::needless_range_loop)]

use crate::codebook::{f, m, Ctx, Reader};

/// Maximum residue classifications.
pub const VB_MAXRCL: usize = 64;

impl Default for Residue {
    fn default() -> Self {
        Self {
            kind: 0,
            beg: 0,
            end: 0,
            psz: 0,
            ncl: 0,
            cbook: 0,
            casc: [0; VB_MAXRCL],
            book: [[0; 8]; VB_MAXRCL],
            npass: 0,
            cdmul: 0,
            cdshift: 0,
        }
    }
}

/// One Vorbis residue.
#[derive(Clone)]
pub struct Residue {
    /// Residue type.
    pub kind: u32,
    /// Begin bin.
    pub beg: u32,
    /// End bin.
    pub end: u32,
    /// Partition size.
    pub psz: u32,
    /// Number of classifications.
    pub ncl: u32,
    /// Classification master book.
    pub cbook: u32,
    /// Per-classification cascade flags.
    pub casc: [u8; VB_MAXRCL],
    /// Per-classification books.
    pub book: [[i32; 8]; VB_MAXRCL],
    /// Number of passes.
    pub npass: u32,
    /// Division multiplier.
    pub cdmul: u32,
    /// Division shift.
    pub cdshift: u32,
}

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

pub(crate) fn residues(r: &mut Reader) -> Option<Vec<Residue>> {
    let nr = r.fld(m::NRES, 6, 0)? + 1;
    let mut out = Vec::with_capacity(nr as usize);
    for _ in 0..nr {
        let mut q = Residue::default();
        q.kind = r.tfld(f::RSTYPE, 2, 16)?;
        if q.kind > 2 {
            return None;
        }
        q.beg = r.fld(m::RBEG, 24, 0)?;
        q.end = r.fld(m::REND, 24, 0)?;
        q.psz = r.fld(m::RPSZ, 24, 0)? + 1;
        q.ncl = r.fld(m::RNCL, 6, 0)? + 1;
        if q.ncl as usize > VB_MAXRCL {
            return None;
        }
        q.cdshift = 24 + ilog(q.ncl - 1);
        q.cdmul = (((1u64 << q.cdshift) + u64::from(q.ncl) - 1) / u64::from(q.ncl)) as u32;
        let pb = r.pb();
        let cb = r.fld(m::RBOOK, 8, pb)?;
        r.set_pb(cb);
        q.cbook = cb;
        let mut m0 = cb;
        let mut m1 = cb.wrapping_sub(pb);
        for i in 0..q.ncl as usize {
            let mut c = 0u32;
            if r.enc_flag() {
                c = r.bget(3)?;
                let fl = r.bget(1)?;
                if fl != 0 {
                    c |= r.bget(5)? << 3;
                    if c >> 3 == 0 {
                        return None;
                    }
                }
            }
            c = r.mv(m::CASC, c, 0);
            if c >= 256 {
                return None;
            }
            q.casc[i] = c as u8;
            if !r.enc_flag() {
                r.bput(3, c & 7)?;
                r.bput(1, u32::from(c >> 3 != 0))?;
                if c >> 3 != 0 {
                    r.bput(5, c >> 3)?;
                }
            }
        }
        for i in 0..q.ncl as usize {
            for j in 0..8 {
                q.book[i][j] = -1;
                if q.casc[i] & (1 << j) == 0 {
                    continue;
                }
                let v = r.fld(m::RBOOK, 8, m0.wrapping_add(m1))?;
                m1 = v.wrapping_sub(m0);
                m0 = v;
                q.book[i][j] = v as i32;
            }
        }
        q.npass = 1;
        for i in 0..q.ncl as usize {
            while (q.casc[i] >> q.npass) != 0 {
                q.npass += 1;
            }
        }
        out.push(q);
    }
    Some(out)
}

/// Parse the residue section starting at bit `pos`.
pub fn parse_residues(packet: &[u8], pos: usize, ctx: &mut Ctx) -> Option<(usize, Vec<Residue>)> {
    let mut r = Reader::new_at(packet, pos, ctx);
    let out = residues(&mut r)?;
    let pos = r.pos();
    Some((pos, out))
}

/// Hash residue fields for differential tests.
pub fn residue_hash(q: &Residue) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    let mut add = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(1_099_511_628_211);
    };
    add(u64::from(q.kind));
    add(u64::from(q.beg));
    add(u64::from(q.end));
    add(u64::from(q.psz));
    add(u64::from(q.ncl));
    add(u64::from(q.cbook));
    add(u64::from(q.npass));
    add(u64::from(q.cdmul));
    add(u64::from(q.cdshift));
    for i in 0..VB_MAXRCL {
        add(u64::from(q.casc[i]));
        for j in 0..8 {
            add(q.book[i][j] as u32 as u64);
        }
    }
    h
}
