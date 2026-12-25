// SPDX-License-Identifier: GPL-3.0-only

//! Top-level CELT frame decode, ported from `celt_dec.c`.
//!
//! This ties together the bit allocator, energy decoder and band/PVQ decoder.
//! It does not reconstruct PCM: the model records the parameters, exactly as
//! balrogg's instrumented C decoder does.

use crate::celt::bands::quant_all_bands;
use crate::celt::energy::{unquant_coarse_energy, unquant_energy_finalise, unquant_fine_energy};
use crate::celt::rate::compute_allocation;
use crate::celt::{CeltMode, CELT_MODE_48000_960_120, SPREAD_NORMAL};
use crate::ec::BITRES;
use crate::hooks::{Hook, Model};
use crate::trace::site;

/// `OPUS_OK`.
pub const OPUS_OK: i32 = 0;
/// `OPUS_BAD_ARG`.
pub const OPUS_BAD_ARG: i32 = -1;
/// `OPUS_INTERNAL_ERROR`.
pub const OPUS_INTERNAL_ERROR: i32 = -3;

const TRIM_ICDF: [u8; 11] = [126, 124, 119, 109, 87, 41, 19, 9, 4, 2, 0];
const SPREAD_ICDF: [u8; 4] = [25, 23, 2, 0];
const TAPSET_ICDF: [u8; 3] = [2, 1, 0];

const TF_SELECT_TABLE: [[i8; 8]; 4] = [
    [0, -1, 0, -1, 0, -1, 0, -1],
    [0, -1, 0, -2, 1, 0, 1, -1],
    [0, -2, 0, -3, 2, 0, 1, -1],
    [0, -2, 0, -3, 3, 0, 1, -1],
];

/// CELT decoder state (`CELTDecoder`).
pub struct CeltDecoder {
    /// Mode.
    pub mode: &'static CeltMode,
    /// Decoder channels.
    pub channels: i32,
    /// Coded stream channels.
    pub stream_channels: i32,
    /// First band.
    pub start: i32,
    /// End band.
    pub end: i32,
    /// Last range state.
    pub rng: u32,
}

impl CeltDecoder {
    /// `celt_decoder_init`.
    pub fn new(channels: i32) -> Self {
        Self {
            mode: &CELT_MODE_48000_960_120,
            channels,
            stream_channels: channels,
            start: 0,
            end: CELT_MODE_48000_960_120.eff_ebands,
            rng: 0,
        }
    }

    /// `celt_decoder_reset`.
    pub fn reset(&mut self) {
        self.rng = 0;
    }
}

fn init_caps(m: &CeltMode, cap: &mut [i32; 21], lm: i32, c: i32) {
    for i in 0..m.nb_ebands {
        let n = ((m.ebands[i as usize + 1] - m.ebands[i as usize]) as i32) << lm;
        cap[i as usize] =
            ((m.cache.caps[(m.nb_ebands * (2 * lm + c - 1) + i) as usize] as i32 + 64) * c * n)
                >> 2;
    }
}

fn tf_decode<M: Model>(
    start: i32,
    end: i32,
    is_transient: bool,
    tf_res: &mut [i32; 21],
    lm: i32,
    h: &mut Hook<M>,
) {
    let mut budget = h.ec.storage as i32 * 8;
    let mut tell = h.tell();
    let mut logp = if is_transient { 2 } else { 4 };
    let tf_select_rsv = lm > 0 && tell + logp < budget;
    budget -= i32::from(tf_select_rsv);
    let mut tf_changed = 0;
    let mut curr = 0;
    for i in start..end {
        h.ctx_mut().band = i;
        if tell + logp <= budget {
            h.sync_ctx();
            curr ^= i32::from(h.dec_bit_logp(logp as u32, site::OREC_S_CELT_TF));
            tell = h.tell();
            tf_changed |= curr;
        }
        tf_res[i as usize] = curr;
        logp = if is_transient { 4 } else { 5 };
    }
    let mut tf_select = 0;
    let idx = 4 * i32::from(is_transient) + tf_changed;
    if tf_select_rsv
        && TF_SELECT_TABLE[lm as usize][idx as usize]
            != TF_SELECT_TABLE[lm as usize][(idx + 2) as usize]
    {
        h.sync_ctx();
        tf_select = i32::from(h.dec_bit_logp(1, site::OREC_S_CELT_TF_SELECT));
    }
    for i in start..end {
        tf_res[i as usize] = TF_SELECT_TABLE[lm as usize]
            [(4 * i32::from(is_transient) + 2 * tf_select + tf_res[i as usize]) as usize]
            as i32;
    }
}

/// `celt_decode_with_ec`.
pub fn celt_decode_with_ec<M: Model>(
    st: &mut CeltDecoder,
    len: i32,
    frame_size: i32,
    h: &mut Hook<M>,
) -> i32 {
    let mode = st.mode;
    let start = st.start;
    let end = st.end;
    let c = st.stream_channels;

    let mut lm = 0;
    while lm <= mode.max_lm {
        if (mode.short_mdct_size << lm) == frame_size {
            break;
        }
        lm += 1;
    }
    if lm > mode.max_lm {
        return OPUS_BAD_ARG;
    }
    let m = 1 << lm;

    if !(0..=1275).contains(&len) {
        return OPUS_BAD_ARG;
    }
    if len <= 1 {
        return OPUS_OK;
    }

    {
        let ctx = h.ctx_mut();
        ctx.fstart += 1;
        ctx.flen = len;
        ctx.c = c;
    }

    let mut total_bits = len * 8;
    let mut tell = h.tell();

    let mut silence = 0;
    if tell >= total_bits {
        silence = 1;
    } else if tell == 1 {
        h.sync_ctx();
        silence = i32::from(h.dec_bit_logp(15, site::OREC_S_CELT_SILENCE));
    }
    if silence != 0 {
        let target = len * 8;
        h.ec.nbits_total += target - h.tell();
        tell = target;
    }

    if start == 0 && tell + 16 <= total_bits {
        h.sync_ctx();
        if h.dec_bit_logp(1, site::OREC_S_CELT_PF_FLAG) {
            h.sync_ctx();
            let octave = h.dec_uint(6, site::OREC_S_CELT_PF_OCTAVE) as i32;
            h.sync_ctx();
            h.dec_bits(4 + octave as u32, site::OREC_S_CELT_PF_PITCH);
            h.sync_ctx();
            h.dec_bits(3, site::OREC_S_CELT_PF_GAIN);
            if h.tell() + 2 <= total_bits {
                h.sync_ctx();
                h.dec_icdf(&TAPSET_ICDF, 2, site::OREC_S_CELT_PF_TAPSET);
            }
        }
        tell = h.tell();
    }

    let is_transient;
    if lm > 0 && tell + 3 <= total_bits {
        h.sync_ctx();
        is_transient = h.dec_bit_logp(3, site::OREC_S_CELT_TRANSIENT);
        tell = h.tell();
    } else {
        is_transient = false;
    }

    {
        let ctx = h.ctx_mut();
        ctx.lm = lm;
        ctx.cframe += 1;
        ctx.trans = i32::from(is_transient);
    }
    let short_blocks = if is_transient { m } else { 0 };

    let intra_ener = if tell + 3 <= total_bits {
        h.sync_ctx();
        i32::from(h.dec_bit_logp(3, site::OREC_S_CELT_INTRA))
    } else {
        0
    };
    {
        let ctx = h.ctx_mut();
        ctx.bstart = start;
        ctx.bend = end;
    }
    unquant_coarse_energy(mode, start, end, intra_ener, h, c, lm);

    let mut tf_res = [0i32; 21];
    tf_decode(start, end, is_transient, &mut tf_res, lm, h);

    tell = h.tell();
    let mut spread = SPREAD_NORMAL;
    if tell + 4 <= total_bits {
        h.sync_ctx();
        spread = h.dec_icdf(&SPREAD_ICDF, 5, site::OREC_S_CELT_SPREAD);
    }
    h.ctx_mut().spread = spread;

    let mut cap = [0i32; 21];
    init_caps(mode, &mut cap, lm, c);

    let mut offsets = [0i32; 21];
    let mut dynalloc_logp = 6;
    total_bits <<= BITRES;
    tell = h.tell_frac() as i32;
    for i in start..end {
        let width = (c * (mode.ebands[i as usize + 1] - mode.ebands[i as usize]) as i32) << lm;
        let quanta = (width << BITRES).min((6 << BITRES).max(width));
        let mut dynalloc_loop_logp = dynalloc_logp;
        let mut boost = 0;
        h.ctx_mut().band = i;
        while tell + (dynalloc_loop_logp << BITRES) < total_bits && boost < cap[i as usize] {
            h.sync_ctx();
            let flag = h.dec_bit_logp(dynalloc_loop_logp as u32, site::OREC_S_CELT_DYNALLOC);
            tell = h.tell_frac() as i32;
            if !flag {
                break;
            }
            boost += quanta;
            total_bits -= quanta;
            dynalloc_loop_logp = 1;
        }
        offsets[i as usize] = boost;
        if boost > 0 {
            dynalloc_logp = 2.max(dynalloc_logp - 1);
        }
    }

    let alloc_trim = if tell + (6 << BITRES) <= total_bits {
        h.sync_ctx();
        h.dec_icdf(&TRIM_ICDF, 7, site::OREC_S_CELT_TRIM)
    } else {
        5
    };
    h.ctx_mut().trim = alloc_trim;

    let mut bits = ((len * 8) << BITRES) - h.tell_frac() as i32 - 1;
    let anti_collapse_rsv = if is_transient && lm >= 2 && bits >= ((lm + 2) << BITRES) {
        1 << BITRES
    } else {
        0
    };
    bits -= anti_collapse_rsv;

    let alloc = compute_allocation(mode, start, end, &offsets, &cap, alloc_trim, bits, c, lm, h);

    for i in 0..end {
        h.ctx_mut().fq[i as usize] = alloc.ebits[i as usize];
        h.ctx_mut().fpri[i as usize] = alloc.fine_priority[i as usize];
    }

    unquant_fine_energy(mode, start, end, &alloc.ebits, h, c);

    let ch = h.ctx.ch;
    quant_all_bands(
        mode,
        start,
        end,
        c,
        &alloc.pulses,
        short_blocks != 0,
        spread,
        alloc.dual_stereo,
        alloc.intensity,
        &tf_res,
        len * (8 << BITRES) - anti_collapse_rsv,
        alloc.balance,
        h,
        lm,
        alloc.coded_bands,
        ch,
    );

    if anti_collapse_rsv > 0 {
        h.sync_ctx();
        h.dec_bits(1, site::OREC_S_CELT_ANTICOLLAPSE);
    }
    unquant_energy_finalise(
        mode,
        start,
        end,
        &alloc.ebits,
        &alloc.fine_priority,
        len * 8 - h.tell(),
        h,
        c,
    );

    st.rng = h.ec.rng;

    if h.tell() > 8 * len {
        OPUS_INTERNAL_ERROR
    } else {
        OPUS_OK
    }
}
