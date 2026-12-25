// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis mappings and modes (`mappings` in `setup.c`).

#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::needless_range_loop)]

use crate::codebook::{f, m, Ctx, Reader};

/// Maximum channels.
pub const VB_MAXCH: usize = 256;
/// Maximum submaps.
pub const VB_MAXSUB: usize = 16;
/// Maximum modes.
pub const VB_MAXMODE: usize = 64;

impl Default for Modes {
    fn default() -> Self {
        Self {
            nmode: 0,
            blockflag: [0; VB_MAXMODE],
            mdmap: [0; VB_MAXMODE],
        }
    }
}

/// One Vorbis mapping.
#[derive(Clone)]
pub struct Mapping {
    /// Submap count.
    pub sub: u32,
    /// Coupling step count.
    pub nstep: u32,
    /// Magnitude channel per coupling step.
    pub mag: [u8; VB_MAXCH],
    /// Angle channel per coupling step.
    pub ang: [u8; VB_MAXCH],
    /// Channel-to-submap mapping.
    pub mux: [u8; VB_MAXCH],
    /// Submap floors.
    pub fl: [u8; VB_MAXSUB],
    /// Submap residues.
    pub rs: [u8; VB_MAXSUB],
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            sub: 0,
            nstep: 0,
            mag: [0; VB_MAXCH],
            ang: [0; VB_MAXCH],
            mux: [0; VB_MAXCH],
            fl: [0; VB_MAXSUB],
            rs: [0; VB_MAXSUB],
        }
    }
}

/// Mode table.
#[derive(Clone)]
pub struct Modes {
    /// Number of modes.
    pub nmode: u32,
    /// Long-block flag per mode.
    pub blockflag: [u8; VB_MAXMODE],
    /// Mapping index per mode.
    pub mdmap: [u8; VB_MAXMODE],
}

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

pub(crate) fn mappings(r: &mut Reader, ch: u32) -> Option<(Vec<Mapping>, Modes)> {
    let nm = r.fld(m::NMAP, 6, 0)? + 1;
    let mut maps = Vec::with_capacity(nm as usize);
    for _ in 0..nm {
        let mut q = Mapping::default();
        r.cst(16, 0)?;
        let mut sub0 = 1u32;
        if r.enc_flag() {
            let fl = r.bget(1)?;
            sub0 = if fl != 0 {
                let s = r.bget(4)? + 1;
                if s <= 1 {
                    return None;
                }
                s
            } else {
                1
            };
        }
        let sub = r.mv(m::SUBM, sub0 - 1, 0) + 1;
        if !(1..=VB_MAXSUB as u32).contains(&sub) {
            return None;
        }
        if !r.enc_flag() {
            r.bput(1, u32::from(sub > 1))?;
            if sub > 1 {
                r.bput(4, sub - 1)?;
            }
        }
        let mut steps0 = 0u32;
        if r.enc_flag() {
            steps0 = if r.bget(1)? != 0 { r.bget(8)? + 1 } else { 0 };
        }
        let steps = r.mv(m::CSTEP, steps0, 0);
        if steps as usize > VB_MAXCH {
            return None;
        }
        if !r.enc_flag() {
            r.bput(1, u32::from(steps != 0))?;
            if steps != 0 {
                r.bput(8, steps - 1)?;
            }
        }
        q.sub = sub;
        q.nstep = steps;
        let bits = ilog(ch - 1);
        for i in 0..steps as usize {
            q.mag[i] = r.fld(m::MAGANG, bits, 0)? as u8;
            q.ang[i] = r.fld(m::MAGANG, bits, 0)? as u8;
            if q.mag[i] as u32 >= ch || q.ang[i] as u32 >= ch || q.mag[i] == q.ang[i] {
                return None;
            }
        }
        r.cst(2, 0)?;
        if sub > 1 {
            for i in 0..ch as usize {
                q.mux[i] = r.fld(m::MUX, 4, 0)? as u8;
                if q.mux[i] as u32 >= sub {
                    return None;
                }
            }
        }
        for i in 0..sub as usize {
            let _ = r.fld(m::SMT, 8, 0)?;
            q.fl[i] = r.fld(m::SMF, 8, 0)? as u8;
            q.rs[i] = r.fld(m::SMR, 8, 0)? as u8;
        }
        maps.push(q);
    }
    let nmode = r.fld(m::NMODE, 6, 0)? + 1;
    if nmode as usize > VB_MAXMODE {
        return None;
    }
    let mut modes = Modes::default();
    modes.nmode = nmode;
    for i in 0..nmode as usize {
        modes.blockflag[i] = r.tfld(f::BLKF, 1, 1)? as u8;
        r.cst(16, 0)?;
        r.cst(16, 0)?;
        modes.mdmap[i] = r.fld(m::MDMAP, 8, 0)? as u8;
    }
    r.cst(1, 1)?;
    Some((maps, modes))
}

/// Parse the mapping and mode sections starting at bit `pos`.
pub fn parse_mappings(
    packet: &[u8],
    pos: usize,
    ctx: &mut Ctx,
    ch: u32,
) -> Option<(usize, Vec<Mapping>, Modes)> {
    let mut r = Reader::new_at(packet, pos, ctx);
    let (maps, modes) = mappings(&mut r, ch)?;
    let pos = r.pos();
    Some((pos, maps, modes))
}

/// Hash mapping fields for differential tests.
pub fn mapping_hash(q: &Mapping) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    let mut add = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(1_099_511_628_211);
    };
    add(u64::from(q.sub));
    add(u64::from(q.nstep));
    for i in 0..VB_MAXCH {
        add(u64::from(q.mag[i]));
        add(u64::from(q.ang[i]));
        add(u64::from(q.mux[i]));
    }
    for i in 0..VB_MAXSUB {
        add(u64::from(q.fl[i]));
        add(u64::from(q.rs[i]));
    }
    h
}

/// Hash mode fields for differential tests.
pub fn modes_hash(m: &Modes) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    let mut add = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(1_099_511_628_211);
    };
    add(u64::from(m.nmode));
    for i in 0..VB_MAXMODE {
        add(u64::from(m.blockflag[i]));
        add(u64::from(m.mdmap[i]));
    }
    h
}
