// SPDX-License-Identifier: GPL-3.0-only

//! Adaptive side-information model (`zside.c`).

use crate::z::coef::{FlatCtr, ZcState};
use crate::z::frame::{
    hdr_bitrate, hdr_channels, hdr_granules, hdr_mode, hdr_mode_ext, hdr_mpeg1, hdr_padding,
    Granule, Mp3Frame,
};
use crate::z::rates::{RATES_W28, RATES_W40};
use crate::z::rc::{code_bit, code_tree_lt, counters_init, Ctr, Rc, RunBit};

const ZC_GG_MID: i32 = 8;
const ZC_GG_ESC: i32 = 17;
const HDR_SYNC_MASK: u32 = 0xffe0_0000;
const HDR_LAYER_III: u32 = 1;
const Z_CTR: Ctr = Ctr { p: 0, n: 0 };

/// Adaptive state for the header and granule side fields (`side_model`).
pub struct SideModel {
    emphasis: [Ctr; 4],
    original: [Ctr; 2],
    copyright: [Ctr; 2],
    mode: [Ctr; 4],
    private_bit: [Ctr; 2],
    samplerate: [Ctr; 4],
    protection: [Ctr; 2],
    mpeg1: [Ctr; 2],
    not_mpeg25: [Ctr; 2],
    private_bits: [Ctr; 32],
    scfsi: [[[[Ctr; 4]; 2]; 2]; 2],
    global_gain: [Ctr; 256],
    sfc_lsf: [[Ctr; 512]; 2],
    window_switching: [[Ctr; 2]; 2],
    preflag: [[Ctr; 2]; 16],
    scalefac_scale: [[[Ctr; 2]; 2]; 16],
    count1table: [[Ctr; 2]; 2],
    block_type: [Ctr; 4],
    mixed_block: Ctr,
    subblock_gain: [[Ctr; 8]; 3],
    padding: RunBit,
    block_type_miss: RunBit,
    scfsi_prev: [[u8; 4]; 2],
    scalefac_scale_prev: [[u8; 2]; 2],
    block_switch: u8,
}

impl SideModel {
    /// Create an initialised side model.
    pub fn new() -> Self {
        let mut s = Self {
            emphasis: [Z_CTR; 4],
            original: [Z_CTR; 2],
            copyright: [Z_CTR; 2],
            mode: [Z_CTR; 4],
            private_bit: [Z_CTR; 2],
            samplerate: [Z_CTR; 4],
            protection: [Z_CTR; 2],
            mpeg1: [Z_CTR; 2],
            not_mpeg25: [Z_CTR; 2],
            private_bits: [Z_CTR; 32],
            scfsi: [[[[Z_CTR; 4]; 2]; 2]; 2],
            global_gain: [Z_CTR; 256],
            sfc_lsf: [[Z_CTR; 512]; 2],
            window_switching: [[Z_CTR; 2]; 2],
            preflag: [[Z_CTR; 2]; 16],
            scalefac_scale: [[[Z_CTR; 2]; 2]; 16],
            count1table: [[Z_CTR; 2]; 2],
            block_type: [Z_CTR; 4],
            mixed_block: Z_CTR,
            subblock_gain: [[Z_CTR; 8]; 3],
            padding: RunBit::new(),
            block_type_miss: RunBit::new(),
            scfsi_prev: [[0; 4]; 2],
            scalefac_scale_prev: [[0; 2]; 2],
            block_switch: 0,
        };
        counters_init(s.emphasis.flatten_mut());
        counters_init(s.original.flatten_mut());
        counters_init(s.copyright.flatten_mut());
        counters_init(s.mode.flatten_mut());
        counters_init(s.private_bit.flatten_mut());
        counters_init(s.samplerate.flatten_mut());
        counters_init(s.protection.flatten_mut());
        counters_init(s.mpeg1.flatten_mut());
        counters_init(s.not_mpeg25.flatten_mut());
        counters_init(s.private_bits.flatten_mut());
        counters_init(s.scfsi.flatten_mut());
        counters_init(s.global_gain.flatten_mut());
        counters_init(s.sfc_lsf.flatten_mut());
        counters_init(s.window_switching.flatten_mut());
        counters_init(s.preflag.flatten_mut());
        counters_init(s.scalefac_scale.flatten_mut());
        counters_init(s.count1table.flatten_mut());
        counters_init(s.block_type.flatten_mut());
        counters_init(std::slice::from_mut(&mut s.mixed_block));
        counters_init(s.subblock_gain.flatten_mut());
        s
    }
}

impl Default for SideModel {
    fn default() -> Self {
        Self::new()
    }
}

fn bit(rc: &mut Rc<'_>, c: &mut Ctr, b: bool) -> bool {
    code_bit(rc, c, b, &RATES_W28, 16)
}

fn tree(rc: &mut Rc<'_>, nodes: &mut [Ctr], nbits: i32, v: u32) -> u32 {
    code_tree_lt(rc, nodes, nbits, v, 1 << nbits, &RATES_W28, 16)
}

fn hdr_put(h: &mut u32, shift: i32, nbits: i32, v: u32) {
    let mask = ((1u32 << nbits) - 1) << shift;
    *h = (*h & !mask) | (v << shift & mask);
}

fn code_field(h: &mut u32, rc: &mut Rc<'_>, nodes: &mut [Ctr], shift: i32, nbits: i32) {
    let v = (*h >> shift) & ((1u32 << nbits) - 1);
    let v = tree(rc, nodes, nbits, v);
    hdr_put(h, shift, nbits, v);
}

fn code_header(frame: &mut Mp3Frame, rc: &mut Rc<'_>, zc: &mut ZcState, s: &mut SideModel) {
    code_field(&mut frame.header, rc, &mut s.emphasis, 0, 2);
    let me = hdr_mode_ext(zc.hdr_prev) as usize;
    code_field(&mut frame.header, rc, &mut zc.mode_ext[me], 4, 2);
    code_field(&mut frame.header, rc, &mut s.mode, 6, 2);
    let pad = code_runbit_padding(rc, &mut s.padding, hdr_padding(frame.header) != 0);
    hdr_put(&mut frame.header, 9, 1, u32::from(pad));
    code_field(&mut frame.header, rc, &mut s.samplerate, 10, 2);
    code_field(&mut frame.header, rc, &mut s.protection, 16, 1);
    frame.header |= HDR_SYNC_MASK | HDR_LAYER_III << 17;
    code_field(&mut frame.header, rc, &mut s.mpeg1, 19, 1);
    if hdr_mpeg1(frame.header) != 0 {
        hdr_put(&mut frame.header, 20, 1, 1);
    } else {
        code_field(&mut frame.header, rc, &mut s.not_mpeg25, 20, 1);
    }
}

fn code_runbit_padding(rc: &mut Rc<'_>, r: &mut RunBit, b: bool) -> bool {
    use crate::z::rc::code_runbit;
    code_runbit(rc, r, b, &RATES_W28, 16)
}

fn code_header_extra(
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut SideModel,
    free_bytes: &mut i32,
) {
    let br = hdr_bitrate(zc.hdr_prev) as usize;
    code_field(&mut frame.header, rc, &mut zc.bitrate[br], 12, 4);
    if hdr_bitrate(frame.header) == 0 {
        if !code_bit(
            rc,
            &mut zc.free_same,
            *free_bytes == zc.free_last,
            &RATES_W28,
            16,
        ) {
            *free_bytes = rc.raw_bits(11, *free_bytes as u32) as i32;
        } else {
            *free_bytes = zc.free_last;
        }
        zc.free_last = *free_bytes;
    }
    code_field(&mut frame.header, rc, &mut s.original, 2, 1);
    code_field(&mut frame.header, rc, &mut s.copyright, 3, 1);
    code_field(&mut frame.header, rc, &mut s.private_bit, 8, 1);
    frame.private_bits = tree(rc, &mut s.private_bits, 5, frame.private_bits as u32) as i32;
}

fn code_scfsi(frame: &mut Mp3Frame, rc: &mut Rc<'_>, s: &mut SideModel, nch: usize) {
    for i in 0..nch {
        let mut prev = 0usize;
        for j in 0..4usize {
            let last = s.scfsi_prev[i][j] as usize;
            let v = bit(rc, &mut s.scfsi[prev][last][i][j], frame.scfsi[i][j] != 0);
            frame.scfsi[i][j] = i32::from(v);
            s.scfsi_prev[i][j] = v as u8;
            prev = v as usize;
        }
    }
}

fn code_block_type(g: &mut Granule, rc: &mut Rc<'_>, s: &mut SideModel, ch: usize) {
    if ch == 0 && s.block_switch < 2 {
        s.block_switch += 1;
    }
    let miss = code_runbit_padding(
        rc,
        &mut s.block_type_miss,
        s.block_switch as i32 != g.block_type,
    );
    if !miss {
        g.block_type = s.block_switch as i32;
    } else {
        let t = tree(rc, &mut s.block_type, 2, g.block_type as u32);
        g.block_type = t as i32;
        if t == 0 {
            s.block_switch += 1;
        } else {
            s.block_switch = 0;
        }
    }
    if ch == 1 && s.block_switch == 3 {
        s.block_switch = 0;
    }
}

#[allow(clippy::too_many_arguments)]
fn code_gain(
    g: &mut Granule,
    g0: i32,
    nch: usize,
    mode: u32,
    mode_ext: u32,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut SideModel,
    ch: usize,
) {
    let mut base = zc.gg_prev[ch];
    if ch == 1 && !(mode == 1 && (mode_ext & 2) != 0) {
        base = g0 + zc.gg_prev[1] - zc.gg_old0;
    }
    let d = g.global_gain - base;
    let mut sym = d + ZC_GG_MID;
    let refv = if ch == 1 {
        g0 - zc.gg_prev[0]
    } else {
        zc.gg_diff[0]
    };
    let dq = if refv == 0 {
        0
    } else if refv > 0 {
        if refv > 2 {
            2
        } else {
            1
        }
    } else if refv < -2 {
        4
    } else {
        3
    };
    let ws = zc.ws_prev[ch] as usize;
    let t = &mut zc.gg_tree[ch][dq as usize][ws];
    if !(0..ZC_GG_ESC).contains(&sym) {
        sym = ZC_GG_ESC;
    }
    sym = code_tree_lt(rc, t, 5, sym as u32, ZC_GG_ESC + 1, &RATES_W40, 16) as i32;
    if sym == ZC_GG_ESC {
        g.global_gain = tree(rc, &mut s.global_gain, 8, g.global_gain as u32) as i32;
    } else {
        g.global_gain = base + sym - ZC_GG_MID;
    }
    let r = g.global_gain - zc.gg_prev[ch];
    if ch == 0 || nch == 1 {
        zc.gg_diff[0] = r;
    }
    if ch == 0 {
        zc.gg_old0 = zc.gg_prev[0];
    }
    zc.gg_prev[ch] = g.global_gain;
}

fn code_granule(
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut SideModel,
    gr: usize,
    ch: usize,
    mpeg1: bool,
) {
    let nch = hdr_channels(frame.header) as usize;
    let mode = hdr_mode(frame.header);
    let mode_ext = hdr_mode_ext(frame.header);
    let g0 = frame.gr[gr][0].global_gain;
    let g = &mut frame.gr[gr][ch];
    code_gain(g, g0, nch, mode, mode_ext, rc, zc, s, ch);
    if mpeg1 {
        let idx = (zc.sfc_prev[ch] & 15) as usize;
        let v = tree(rc, &mut zc.sfc[ch][idx], 4, g.scalefac_compress as u32) as i32;
        zc.sfc_prev[ch] = v;
        g.scalefac_compress = v;
    } else {
        g.scalefac_compress = tree(rc, &mut s.sfc_lsf[ch], 9, g.scalefac_compress as u32) as i32;
    }
    g.window_switching = i32::from(bit(
        rc,
        &mut s.window_switching[usize::from(s.block_switch != 0)][ch],
        g.window_switching != 0,
    ));
    let sfc = (g.scalefac_compress & 15) as usize;
    if mpeg1 {
        g.preflag = i32::from(bit(rc, &mut s.preflag[sfc][ch], g.preflag != 0));
    }
    let prev = s.scalefac_scale_prev[gr][ch] as usize;
    g.scalefac_scale = i32::from(bit(
        rc,
        &mut s.scalefac_scale[sfc][prev][ch],
        g.scalefac_scale != 0,
    ));
    s.scalefac_scale_prev[gr][ch] = g.scalefac_scale as u8;
    g.count1table_select = i32::from(bit(
        rc,
        &mut s.count1table[g.scalefac_scale as usize][ch],
        g.count1table_select != 0,
    ));
    zc.ws_prev[ch] = g.window_switching;
    if g.window_switching != 0 {
        code_block_type(g, rc, s, ch);
        g.mixed_block = i32::from(bit(rc, &mut s.mixed_block, g.mixed_block != 0));
        for i in 0..3usize {
            g.subblock_gain[i] =
                tree(rc, &mut s.subblock_gain[i], 3, g.subblock_gain[i] as u32) as i32;
        }
    }
}

/// Code one frame's header and side information (`side_model_code`).
pub fn side_model_code(
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    s: &mut SideModel,
    free_bytes: &mut i32,
) {
    code_header(frame, rc, zc, s);
    code_header_extra(frame, rc, zc, s, free_bytes);
    let mpeg1 = hdr_mpeg1(frame.header) != 0;
    let nch = hdr_channels(frame.header) as usize;
    if mpeg1 {
        code_scfsi(frame, rc, s, nch);
    }
    let ngr = hdr_granules(frame.header) as usize;
    for gr in 0..ngr {
        for ch in 0..nch {
            code_granule(frame, rc, zc, s, gr, ch, mpeg1);
        }
    }
    zc.hdr_prev = frame.header;
}
