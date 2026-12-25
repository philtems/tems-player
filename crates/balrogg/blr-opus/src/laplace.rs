// SPDX-License-Identifier: GPL-3.0-only

//! Laplace coder for CELT coarse energy, ported from
//! `src/opus/parse/celt_laplace.c`.
//!
//! The C hook layer wraps these functions in `orec_laplace_decode` so the
//! model sees the symbol. This module provides the raw arithmetic; the hook
//! wrapper follows in the trace layer.

use crate::ec::EcCtx;

const LAPLACE_LOG_MINP: i32 = 0;
const LAPLACE_MINP: u32 = 1 << LAPLACE_LOG_MINP;
const LAPLACE_NMIN: i32 = 16;

#[inline]
fn get_freq1(fs0: u32, decay: i32) -> u32 {
    let ft = 32768 - LAPLACE_MINP * (2 * LAPLACE_NMIN as u32) - fs0;
    (ft * (16384 - decay) as u32) >> 15
}

/// Encode `value`; the value may be clamped (see [`fits`]) and is updated in
/// place, exactly like `ec_laplace_encode`.
pub fn encode(enc: &mut EcCtx, value: &mut i32, fs0: u32, decay: i32) {
    let mut val = *value;
    let mut fl: u32 = 0;
    let mut fs = fs0;

    if val != 0 {
        let s: i32 = if val < 0 { -1 } else { 0 };
        val = (val + s) ^ s;
        fl = fs;
        fs = get_freq1(fs, decay);
        let mut i: i32 = 1;
        while fs > 0 && i < val {
            fs *= 2;
            fl += fs + 2 * LAPLACE_MINP;
            fs = fs.wrapping_mul(decay as u32) >> 15;
            i += 1;
        }
        if fs == 0 {
            let ndi_max = (32768 - fl + LAPLACE_MINP - 1) >> LAPLACE_LOG_MINP;
            let ndi_max = ((ndi_max as i32 - s) >> 1) as u32;
            let di = (val - i).min(ndi_max as i32 - 1);
            fl = fl.wrapping_add(((2 * di + 1 + s) * LAPLACE_MINP as i32) as u32);
            fs = LAPLACE_MINP.min(32768 - fl);
            *value = (i + di + s) ^ s;
        } else {
            fs += LAPLACE_MINP;
            fl += fs & (!s as u32);
        }
        debug_assert!(fl + fs <= 32768);
        debug_assert!(fs > 0);
    }

    enc.encode_bin(fl, fl + fs, 15);
}

/// Whether `ec_laplace_encode` would represent `val` exactly.
pub fn fits(val: i32, fs0: u32, decay: i32) -> bool {
    if val == 0 {
        return true;
    }
    let s: i32 = if val < 0 { -1 } else { 0 };
    let val = (val + s) ^ s;
    let mut fl = fs0;
    let mut fs = get_freq1(fs0, decay);
    let mut i: i32 = 1;
    while fs > 0 && i < val {
        fs *= 2;
        fl += fs + 2 * LAPLACE_MINP;
        fs = fs.wrapping_mul(decay as u32) >> 15;
        i += 1;
    }
    if fs != 0 {
        return true;
    }
    let ndi_max = (32768 - fl + LAPLACE_MINP - 1) >> LAPLACE_LOG_MINP;
    let ndi_max = ((ndi_max as i32 - s) >> 1) as u32;
    val - i < ndi_max as i32
}

/// Decode a Laplace-coded value (`ec_laplace_decode_raw`).
pub fn decode_raw(dec: &mut EcCtx, fs0: u32, decay: i32) -> i32 {
    let mut val = 0;
    let mut fl: u32 = 0;
    let mut fs = fs0;

    let fm = dec.decode_bin(15);
    if fm >= fs {
        val += 1;
        fl = fs;
        fs = get_freq1(fs, decay) + LAPLACE_MINP;
        while fs > LAPLACE_MINP && fm >= fl + 2 * fs {
            fs *= 2;
            fl += fs;
            fs = (((fs - 2 * LAPLACE_MINP) as i32 * decay) >> 15) as u32;
            fs += LAPLACE_MINP;
            val += 1;
        }
        if fs <= LAPLACE_MINP {
            let di = ((fm - fl) >> (LAPLACE_LOG_MINP + 1)) as i32;
            val += di;
            fl += 2 * di as u32 * LAPLACE_MINP;
        }
        if fm < fl + fs {
            val = -val;
        } else {
            fl += fs;
        }
    }

    debug_assert!(fl < 32768);
    debug_assert!(fs > 0);
    let fh = (fl + fs).min(32768);
    dec.dec_update(fl, fh, 32768);
    val
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_values() {
        let mut enc = EcCtx::new_encoder(vec![0; 1024], 1024);
        let mut expected = Vec::new();
        for value in -24..=24 {
            for fs in [16u32, 256, 2048, 8192] {
                for decay in [0, 4000, 8000, 16000] {
                    if !fits(value, fs, decay) {
                        continue;
                    }
                    let mut v = value;
                    encode(&mut enc, &mut v, fs, decay);
                    expected.push((v, fs, decay));
                }
            }
        }
        enc.enc_done();

        let mut dec = EcCtx::new_decoder(enc.buf.clone(), 1024);
        for (value, fs, decay) in expected {
            assert_eq!(
                decode_raw(&mut dec, fs, decay),
                value,
                "fs={fs} decay={decay}"
            );
        }
    }

    #[test]
    fn fits_rejects_far_values() {
        assert!(fits(0, 16, 8000));
        assert!(fits(1, 16, 8000));
        assert!(!fits(1_000_000, 16, 16000));
    }
}
