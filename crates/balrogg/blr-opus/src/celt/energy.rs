// SPDX-License-Identifier: GPL-3.0-only

//! CELT energy decoding, ported from `celt_energy.c`.
//!
//! balrogg's parser discards the reconstructed energy values: it only drives
//! the entropy decoder and lets the model record them. These functions keep
//! that shape: the return values are unused, but the hook/model context is set
//! exactly as the C globals are.

use crate::celt::{CeltMode, MAX_FINE_BITS};
use crate::hooks::{Hook, Model};
use crate::trace::site;

/// Coarse-energy probability model (`e_prob_model`).
pub const E_PROB_MODEL: [[[u8; 42]; 2]; 4] = [
    [
        [
            72, 127, 65, 129, 66, 128, 65, 128, 64, 128, 62, 128, 64, 128, 64, 128, 92, 78, 92, 79,
            92, 78, 90, 79, 116, 41, 115, 40, 114, 40, 132, 26, 132, 26, 145, 17, 161, 12, 176, 10,
            177, 11,
        ],
        [
            24, 179, 48, 138, 54, 135, 54, 132, 53, 134, 56, 133, 55, 132, 55, 132, 61, 114, 70,
            96, 74, 88, 75, 88, 87, 74, 89, 66, 91, 67, 100, 59, 108, 50, 120, 40, 122, 37, 97, 43,
            78, 50,
        ],
    ],
    [
        [
            83, 78, 84, 81, 88, 75, 86, 74, 87, 71, 90, 73, 93, 74, 93, 74, 109, 40, 114, 36, 117,
            34, 117, 34, 143, 17, 145, 18, 146, 19, 162, 12, 165, 10, 178, 7, 189, 6, 190, 8, 177,
            9,
        ],
        [
            23, 178, 54, 115, 63, 102, 66, 98, 69, 99, 74, 89, 71, 91, 73, 91, 78, 89, 86, 80, 92,
            66, 93, 64, 102, 59, 103, 60, 104, 60, 117, 52, 123, 44, 138, 35, 133, 31, 97, 38, 77,
            45,
        ],
    ],
    [
        [
            61, 90, 93, 60, 105, 42, 107, 41, 110, 45, 116, 38, 113, 38, 112, 38, 124, 26, 132, 27,
            136, 19, 140, 20, 155, 14, 159, 16, 158, 18, 170, 13, 177, 10, 187, 8, 192, 6, 175, 9,
            159, 10,
        ],
        [
            21, 178, 59, 110, 71, 86, 75, 85, 84, 83, 91, 66, 88, 73, 87, 72, 92, 75, 98, 72, 105,
            58, 107, 54, 115, 52, 114, 55, 112, 56, 129, 51, 132, 40, 150, 33, 140, 29, 98, 35, 77,
            42,
        ],
    ],
    [
        [
            42, 121, 96, 66, 108, 43, 111, 40, 117, 44, 123, 32, 120, 36, 119, 33, 127, 33, 134,
            34, 139, 21, 147, 23, 152, 20, 158, 25, 154, 26, 166, 21, 173, 16, 184, 13, 184, 10,
            150, 13, 139, 15,
        ],
        [
            22, 178, 63, 114, 74, 82, 84, 83, 92, 82, 103, 62, 96, 72, 96, 67, 101, 73, 107, 72,
            113, 55, 118, 52, 125, 52, 118, 52, 117, 55, 135, 49, 137, 39, 157, 32, 145, 29, 97,
            33, 77, 40,
        ],
    ],
];

const SMALL_ENERGY_ICDF: [u8; 3] = [2, 1, 0];

/// Decode coarse energy for `start..end`.
pub fn unquant_coarse_energy<M: Model>(
    _m: &CeltMode,
    start: i32,
    end: i32,
    intra: i32,
    h: &mut Hook<M>,
    c: i32,
    lm: i32,
) {
    let prob_model = &E_PROB_MODEL[lm as usize][intra as usize];
    let budget = h.ec.storage as i32 * 8;

    for i in start..end {
        for ch in 0..c {
            let tell = h.tell();
            {
                let ctx = h.ctx_mut();
                ctx.band = i;
                ctx.band1 = i;
                ctx.ch = ch;
                ctx.intra = intra;
                ctx.lm = lm;
            }
            h.sync_ctx();
            if budget - tell >= 15 {
                let pi = 2 * i.min(20) as usize;
                h.laplace(
                    (prob_model[pi] as u32) << 7,
                    (prob_model[pi + 1] as i32) << 6,
                );
            } else if budget - tell >= 2 {
                h.dec_icdf(&SMALL_ENERGY_ICDF, 2, site::OREC_S_CELT_COARSE_SMALL);
            } else if budget - tell >= 1 {
                h.dec_bit_logp(1, site::OREC_S_CELT_COARSE_BIT);
            }
        }
    }
}

/// Decode fine energy for `start..end`.
pub fn unquant_fine_energy<M: Model>(
    _m: &CeltMode,
    start: i32,
    end: i32,
    fine_quant: &[i32],
    h: &mut Hook<M>,
    c: i32,
) {
    for i in start..end {
        let extra = fine_quant[i as usize];
        if extra <= 0 {
            continue;
        }
        if h.tell() + c * extra > h.ec.storage as i32 * 8 {
            continue;
        }
        for ch in 0..c {
            {
                let ctx = h.ctx_mut();
                ctx.band = i;
                ctx.band1 = i;
                ctx.ch = ch;
                ctx.ftb = extra;
            }
            h.sync_ctx();
            h.dec_bits(extra as u32, site::OREC_S_CELT_FINE);
        }
    }
}

/// Decode the final fine-energy bits.
#[allow(clippy::too_many_arguments)]
pub fn unquant_energy_finalise<M: Model>(
    _m: &CeltMode,
    start: i32,
    end: i32,
    fine_quant: &[i32],
    fine_priority: &[i32],
    bits_left: i32,
    h: &mut Hook<M>,
    c: i32,
) {
    let mut bits_left = bits_left;
    for prio in 0..2 {
        for i in start..end {
            if bits_left < c {
                break;
            }
            if fine_quant[i as usize] >= MAX_FINE_BITS || fine_priority[i as usize] != prio {
                continue;
            }
            for ch in 0..c {
                {
                    let ctx = h.ctx_mut();
                    ctx.band = i;
                    ctx.band1 = i;
                    ctx.ch = ch;
                    ctx.ftb = 1;
                }
                h.sync_ctx();
                h.dec_bits(1, site::OREC_S_CELT_FINALISE);
                bits_left -= 1;
            }
        }
    }
}
