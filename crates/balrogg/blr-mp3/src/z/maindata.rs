// SPDX-License-Identifier: GPL-3.0-only

//! Raw MP3 main-data coding (`mp3_code_main_data` in `zhuff.c`).

use crate::z::bits::{BitReader, BitWriter};
use crate::z::frame::{
    hdr_channels, hdr_granules, hdr_mpeg1, Granule, Mp3Frame, BLOCK_SHORT, MP3_SCF_COUNT, SCF_SHORT,
};
use crate::z::huff::{get_spectrum, put_spectrum};
use crate::z::scf::{lsf_partitions, lsf_slen};
use crate::z::tables::{MP3_SCFSI_BAND, MP3_SLEN1, MP3_SLEN2};

const MIXED_LONG_BANDS: usize = 8;
const MIXED_FIRST_SHORT: usize = 3;
const SLEN1_LONG: usize = 11;
const SLEN1_SHORT: usize = 6;

fn code_scalefac(reading: bool, br: &mut BitReader, bw: &mut BitWriter, nbits: i32, f: &mut u16) {
    if nbits == 0 {
        if reading {
            *f = 0;
        }
        return;
    }
    if reading {
        *f = br.read(nbits) as u16;
    } else {
        bw.put(nbits, u32::from(*f));
    }
}

fn code_scf_lsf(
    f: &mut Mp3Frame,
    g: &mut Granule,
    sf: &mut [u16; MP3_SCF_COUNT],
    ch: usize,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) {
    let h = f.header;
    let mut slen = lsf_slen(h, ch, g.scalefac_compress);
    g.preflag = ((slen >> 15) & 1) as i32;
    let blocks = if g.block_type == BLOCK_SHORT {
        if g.mixed_block == 0 {
            1
        } else {
            2
        }
    } else {
        0
    };
    let nr_sfb = lsf_partitions(g, slen);
    let mut k = 0usize;
    for &count in nr_sfb {
        let nbits = (slen & 7) as i32;
        slen >>= 3;
        for _ in 0..count {
            code_scalefac(reading, br, bw, nbits, &mut sf[k]);
            k += 1;
        }
    }
    for _ in 0..blocks * 2 + 1 {
        if k < MP3_SCF_COUNT {
            sf[k] = 0;
            k += 1;
        }
    }
}

fn code_scf_short(
    g: &Granule,
    sf: &mut [u16; MP3_SCF_COUNT],
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) {
    let sfc = g.scalefac_compress.max(0) as usize;
    let slen1 = MP3_SLEN1[sfc.min(15)];
    let slen2 = MP3_SLEN2[sfc.min(15)];
    let mut first_short = 0usize;
    if g.mixed_block != 0 {
        for v in sf.iter_mut().take(MIXED_LONG_BANDS) {
            code_scalefac(reading, br, bw, slen1, v);
        }
        first_short = MIXED_FIRST_SHORT;
    }
    for sfb in first_short..12 {
        let slen = if sfb < SLEN1_SHORT { slen1 } else { slen2 };
        for j in 0..3usize {
            let at = SCF_SHORT + sfb * 3 + j;
            code_scalefac(reading, br, bw, slen, &mut sf[at]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn code_scf_long(
    f: &Mp3Frame,
    g: &Granule,
    sf: &mut [u16; MP3_SCF_COUNT],
    gr: usize,
    ch: usize,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) {
    let sfc = g.scalefac_compress.max(0) as usize;
    let slen1 = MP3_SLEN1[sfc.min(15)];
    let slen2 = MP3_SLEN2[sfc.min(15)];
    for j in 0..4usize {
        let lo = MP3_SCFSI_BAND[j] as usize;
        let hi = MP3_SCFSI_BAND[j + 1] as usize;
        for i in lo..hi {
            let slen = if i < SLEN1_LONG { slen1 } else { slen2 };
            if gr == 0 || f.scfsi[ch][j] == 0 {
                code_scalefac(reading, br, bw, slen, &mut sf[i]);
            } else {
                sf[i] = f.scalefac[0][ch][i];
            }
        }
    }
}

fn bitpos(reading: bool, br: &BitReader, bw: &BitWriter) -> i32 {
    if reading {
        br.bitpos
    } else {
        bw.bitpos
    }
}

/// Code the main data of one frame (scalefactors and spectrum).
pub fn mp3_code_main_data(
    frame: &mut Mp3Frame,
    reading: bool,
    br: &mut BitReader,
    bw: &mut BitWriter,
) -> u32 {
    let header = frame.header;
    let mpeg1 = hdr_mpeg1(header) != 0;
    let ngr = hdr_granules(header) as usize;
    let nch = hdr_channels(header) as usize;
    let mut err = 0u32;
    for i in 0..ngr {
        for j in 0..nch {
            let mut g = frame.gr[i][j];
            if mpeg1 && g.part2_3_length == 0 {
                continue;
            }
            let end = bitpos(reading, br, bw) - g.part2_3_length;
            if reading {
                frame.scalefac[i][j] = [0; MP3_SCF_COUNT];
            }
            let mut sf = frame.scalefac[i][j];
            let mut coef = frame.coef[i][j];
            if mpeg1 {
                if g.block_type == BLOCK_SHORT {
                    code_scf_short(&g, &mut sf, reading, br, bw);
                } else {
                    code_scf_long(frame, &g, &mut sf, i, j, reading, br, bw);
                }
            } else {
                code_scf_lsf(frame, &mut g, &mut sf, j, reading, br, bw);
            }
            if reading {
                err |= get_spectrum(header, &g, &mut coef, end, br);
            } else {
                put_spectrum(header, &g, &coef, end, bw);
            }
            frame.scalefac[i][j] = sf;
            frame.coef[i][j] = coef;
            frame.gr[i][j] = g;
        }
    }
    err
}
