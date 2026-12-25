// SPDX-License-Identifier: GPL-3.0-only

//! Scalefactor models for the `z` engine (`zscf.c` and `zlsf.c`).

#![allow(clippy::type_complexity)]

use std::sync::OnceLock;

use crate::z::coef::{FlatCtr, ZcState, MP3Z_SCF};
use crate::z::frame::{
    hdr_channels, hdr_granules, hdr_mode_ext, Granule, Mp3Frame, BLOCK_SHORT, SCF_SHORT,
};
use crate::z::mix::tree_mix;
use crate::z::rates::RATES_W40;
use crate::z::rc::{code_tree_lt, counters_init, Ctr, Rc};
use crate::z::tables::{MP3_LSF_NR, MP3_SCFSI_BAND, MP3_SLEN1, MP3_SLEN2};

const SCF_BITS: i32 = 4;
const LONG_BANDS: usize = 21;
const MIXED_LONG_BANDS: usize = 8;
const MIXED_FIRST_SHORT: usize = 3;
const SLEN1_LONG: usize = 11;
const SLEN1_SHORT: usize = 6;
const LSF_TREE_BITS: i32 = 7;
const PARTITIONS: usize = 4;

const Z_CTR: Ctr = Ctr { p: 0, n: 0 };

/// MPEG-1 scalefactor trees (`scf_model` in C).
pub struct ScfModel {
    short_: Box<[[[[Ctr; 16]; 12]; 2]]>,
    mixed_long: Box<[[[Ctr; 16]; 8]]>,
    long_: Box<[[[[[Ctr; 16]; 21]; 2]; 16]]>,
}

impl ScfModel {
    /// Create an initialised MPEG-1 scalefactor model.
    pub fn new() -> Self {
        let mut m = Self {
            short_: vec![[[[Z_CTR; 16]; 12]; 2]; 16].into_boxed_slice(),
            mixed_long: vec![[[Z_CTR; 16]; 8]; 2].into_boxed_slice(),
            long_: vec![[[[[Z_CTR; 16]; 21]; 2]; 16]; 4].into_boxed_slice(),
        };
        counters_init(m.short_.flatten_mut());
        counters_init(m.mixed_long.flatten_mut());
        counters_init(m.long_.flatten_mut());
        m
    }
}

impl Default for ScfModel {
    fn default() -> Self {
        Self::new()
    }
}

/// LSF scalefactor trees (`lsf_model` in C).
pub struct LsfModel {
    tree: Box<[[Ctr; 128]]>,
}

impl LsfModel {
    /// Create an initialised LSF scalefactor model.
    pub fn new() -> Self {
        let mut m = Self {
            tree: vec![[Z_CTR; 128]; 39].into_boxed_slice(),
        };
        counters_init(m.tree.flatten_mut());
        m
    }
}

impl Default for LsfModel {
    fn default() -> Self {
        Self::new()
    }
}

struct LsfSlenTables {
    tab: [u32; 512],
    is_tab: [u32; 256],
}

fn lsf_slen_tables() -> &'static LsfSlenTables {
    static T: OnceLock<LsfSlenTables> = OnceLock::new();
    T.get_or_init(|| {
        let mut tab = [0u32; 512];
        let mut n = 0usize;
        for a in 0..5u32 {
            for b in 0..5u32 {
                for c in 0..4u32 {
                    for d in 0..4u32 {
                        tab[n] = a | b << 3 | c << 6 | d << 9;
                        n += 1;
                    }
                }
            }
        }
        for i in 0..5u32 {
            for j in 0..5u32 {
                for k in 0..4u32 {
                    tab[n] = i | j << 3 | k << 6 | 0x1000;
                    n += 1;
                }
            }
        }
        for i in 0..4u32 {
            for j in 0..3u32 {
                tab[n] = i | j << 3 | 0xa000;
                n += 1;
            }
        }
        let mut is_tab = [0u32; 256];
        let mut n = 0usize;
        for i in 0..5u32 {
            for j in 0..6u32 {
                for k in 0..6u32 {
                    is_tab[n] = i | j << 3 | k << 6 | 0x3000;
                    n += 1;
                }
            }
        }
        for i in 0..4u32 {
            for j in 0..4u32 {
                for k in 0..4u32 {
                    is_tab[n] = i | j << 3 | k << 6 | 0x4000;
                    n += 1;
                }
            }
        }
        for i in 0..4u32 {
            for j in 0..3u32 {
                is_tab[n] = i | j << 3 | 0x5000;
                n += 1;
            }
        }
        LsfSlenTables { tab, is_tab }
    })
}

pub(crate) fn lsf_slen(header: u32, ch: usize, sfc: i32) -> u32 {
    let t = lsf_slen_tables();
    let sfc = sfc.max(0) as usize;
    if (hdr_mode_ext(header) & 1) != 0 && ch == 1 {
        t.is_tab[(sfc >> 1).min(255)]
    } else {
        t.tab[sfc.min(511)]
    }
}

pub(crate) fn lsf_partitions(g: &Granule, slen: u32) -> &'static [u8] {
    let kind = if g.block_type == BLOCK_SHORT {
        if g.mixed_block == 0 {
            1
        } else {
            2
        }
    } else {
        0
    };
    let at = ((slen >> 12) & 7) as usize * PARTITIONS + kind * 24;
    &MP3_LSF_NR[at..at + PARTITIONS]
}

/// LSF precision (bits) and band count per partition.
pub fn lsf_partition_info(header: u32, g: &Granule, ch: usize) -> ([u32; 4], [usize; 4]) {
    let mut slen = lsf_slen(header, ch, g.scalefac_compress);
    let parts = lsf_partitions(g, slen);
    let mut nbits = [0u32; 4];
    let mut counts = [0usize; 4];
    for (p, nbits_p) in nbits.iter_mut().enumerate() {
        *nbits_p = slen & 7;
        slen >>= 3;
        counts[p] = usize::from(parts[p]);
    }
    (nbits, counts)
}

/// Number of LSF scalefactors for one granule.
pub fn lsf_sfb_count(header: u32, g: &Granule, ch: usize) -> usize {
    let slen = lsf_slen(header, ch, g.scalefac_compress);
    lsf_partitions(g, slen)
        .iter()
        .map(|&n| usize::from(n))
        .sum()
}

fn long_coded(g: &Granule, sfb: usize) -> bool {
    g.block_type != BLOCK_SHORT || (g.mixed_block != 0 && sfb < MIXED_LONG_BANDS)
}

fn code_scf(rc: &mut Rc<'_>, tree: &mut [Ctr; 16], slen: u32, v: u16) -> u16 {
    code_tree_lt(
        rc,
        tree,
        SCF_BITS,
        u32::from(v),
        1 << slen,
        &RATES_W40,
        0x80,
    ) as u16
}

fn code_short(frame: &mut Mp3Frame, rc: &mut Rc<'_>, s: &mut ScfModel, gr: usize, ch: usize) {
    let g = frame.gr[gr][ch];
    let mut sf = frame.scalefac[gr][ch];
    let sfc = g.scalefac_compress.max(0) as usize;
    let slen1 = MP3_SLEN1[sfc.min(15)] as u32;
    let slen2 = MP3_SLEN2[sfc.min(15)] as u32;
    let mut first_short = 0usize;
    if g.mixed_block != 0 {
        for i in 0..MIXED_LONG_BANDS {
            sf[i] = code_scf(rc, &mut s.mixed_long[ch][i], slen1, sf[i]);
            frame.gr[gr][ch].part2_length += slen1 as i32;
        }
        first_short = MIXED_FIRST_SHORT;
    }
    for (sfb, tree) in s.short_[sfc.min(15)][ch]
        .iter_mut()
        .enumerate()
        .skip(first_short)
    {
        let slen = if sfb < SLEN1_SHORT { slen1 } else { slen2 };
        for j in 0..3usize {
            let at = SCF_SHORT + sfb * 3 + j;
            sf[at] = code_scf(rc, tree, slen, sf[at]);
            frame.gr[gr][ch].part2_length += slen as i32;
        }
    }
    frame.scalefac[gr][ch] = sf;
}

fn code_long(
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut ScfModel,
    gr: usize,
    ch: usize,
) {
    let g = frame.gr[gr][ch];
    let mut sf = frame.scalefac[gr][ch];
    let prev_sf = frame.scalefac[0][ch];
    let prev_g = frame.gr[0][ch];
    let scfsi = frame.scfsi[ch];
    let sfc = g.scalefac_compress.max(0) as usize;
    let slen1 = MP3_SLEN1[sfc.min(15)] as u32;
    let slen2 = MP3_SLEN2[sfc.min(15)] as u32;
    let mut prev = 0usize;
    let mut added = 0i32;

    for i in 0..4usize {
        let lo = MP3_SCFSI_BAND[i] as usize;
        let hi = MP3_SCFSI_BAND[i + 1] as usize;
        if gr == 1 && scfsi[i] != 0 {
            for sfb in lo..hi {
                sf[sfb] = if long_coded(&prev_g, sfb) {
                    prev_sf[sfb]
                } else {
                    0
                };
            }
            continue;
        }
        for sfb in lo..hi {
            let slen = if sfb < SLEN1_LONG { slen1 } else { slen2 };
            if zc.opt & MP3Z_SCF != 0 && zc.scf_ready[ch] >> sfb & 1 == 0 {
                counters_init(zc.scf2[ch][sfb].flatten_mut());
                zc.scf_ready[ch] |= 1 << sfb;
            }
            if zc.opt & MP3Z_SCF != 0 {
                sf[sfb] = tree_mix(
                    rc,
                    &mut s.long_[slen as usize & 3][prev][ch][sfb],
                    &mut zc.scf2[ch][sfb][usize::from(zc.scf_prev[ch][sfb]) & 15],
                    &mut zc.scfm[ch][sfb],
                    SCF_BITS,
                    u32::from(sf[sfb]),
                    1 << slen,
                    &RATES_W40,
                    0x80,
                    &RATES_W40,
                ) as u16;
            } else {
                sf[sfb] = code_scf(
                    rc,
                    &mut s.long_[slen as usize & 3][prev][ch][sfb],
                    slen,
                    sf[sfb],
                );
            }
            prev = usize::from(sf[sfb]);
            added += slen as i32;
        }
    }
    frame.scalefac[gr][ch] = sf;
    frame.gr[gr][ch].part2_length += added;
}

/// Code one frame's MPEG-1 scalefactors (`scf_model_code`).
pub fn scf_model_code(frame: &mut Mp3Frame, rc: &mut Rc<'_>, zc: &mut ZcState, s: &mut ScfModel) {
    let ngr = hdr_granules(frame.header) as usize;
    let nch = hdr_channels(frame.header) as usize;
    for i in 0..ngr {
        for j in 0..nch {
            frame.gr[i][j].part2_length = 0;
            if j == 1 && zc.dup[i] {
                let sf = frame.scalefac[i][0];
                let len = frame.gr[i][0].part2_length;
                frame.scalefac[i][1] = sf;
                frame.gr[i][1].part2_length = len;
                zc.scf_prev[1] = zc.scf_prev[0];
            } else if frame.gr[i][j].block_type == BLOCK_SHORT {
                code_short(frame, rc, s, i, j);
            } else {
                code_long(frame, rc, zc, s, i, j);
                for k in 0..LONG_BANDS {
                    zc.scf_prev[j][k] = frame.scalefac[i][j][k] as u8;
                }
            }
        }
    }
}

/// Code the LSF scalefactors of one frame (`lsf_scf_model_code`).
pub fn lsf_scf_model_code(
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut LsfModel,
) {
    let nch = hdr_channels(frame.header) as usize;
    for ch in 0..nch {
        let g = frame.gr[0][ch];
        let mut sf = frame.scalefac[0][ch];
        frame.gr[0][ch].part2_length = 0;
        if ch == 1 && zc.dup[0] {
            let sf0 = frame.scalefac[0][0];
            let len = frame.gr[0][0].part2_length;
            frame.scalefac[0][1] = sf0;
            frame.gr[0][1].part2_length = len;
            zc.scf_prev[1] = zc.scf_prev[0];
            continue;
        }
        let mut slen = lsf_slen(frame.header, ch, g.scalefac_compress);
        let nr_sfb = lsf_partitions(&g, slen);
        let mut k = 0usize;
        let mut added = 0i32;
        for &count in nr_sfb {
            let sl = slen & 7;
            slen >>= 3;
            let n = usize::from(count);
            if sl == 0 {
                for _ in 0..n {
                    sf[k] = 0;
                    k += 1;
                }
                continue;
            }
            for _ in 0..n {
                if zc.opt & MP3Z_SCF != 0 && zc.lsf_ready >> k & 1 == 0 {
                    counters_init(zc.lsf2[k].flatten_mut());
                    zc.lsf_ready |= 1 << k;
                }
                if zc.opt & MP3Z_SCF != 0 {
                    sf[k] = tree_mix(
                        rc,
                        &mut s.tree[k + 1],
                        &mut zc.lsf2[k][usize::from(zc.scf_prev[ch][k]) & 15],
                        &mut zc.lsfm[k],
                        LSF_TREE_BITS,
                        u32::from(sf[k]),
                        1 << sl,
                        &RATES_W40,
                        64,
                        &RATES_W40,
                    ) as u16;
                } else {
                    sf[k] = code_tree_lt(
                        rc,
                        &mut s.tree[k + 1],
                        LSF_TREE_BITS,
                        u32::from(sf[k]),
                        1 << sl,
                        &RATES_W40,
                        64,
                    ) as u16;
                }
                added += sl as i32;
                k += 1;
            }
        }
        frame.scalefac[0][ch] = sf;
        frame.gr[0][ch].part2_length = added;
        for j in 0..40usize {
            zc.scf_prev[ch][j] = if j < k { sf[j] as u8 } else { 0 };
        }
    }
}
