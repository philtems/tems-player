// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::entdec::{ec_dec_update, ec_decode_bin};
use crate::sys::entenc::ec_encode_bin;
pub use crate::sys::types::ec_ctx;
pub type __int32_t = i32;
pub type __uint32_t = u32;
pub type int32_t = __int32_t;
pub type uint32_t = __uint32_t;
pub type celt_int32 = int32_t;
pub type celt_uint32 = uint32_t;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
pub const LAPLACE_LOG_MINP: i32 = 0;
pub const LAPLACE_MINP: i32 = 1 << LAPLACE_LOG_MINP;
pub const LAPLACE_NMIN: i32 = 16;

fn ec_laplace_get_freq1(mut fs0: i32, mut decay: i32) -> i32 {
    let mut ft: celt_int32 = 0;
    ft = (32768 - LAPLACE_MINP * (2 * LAPLACE_NMIN) - fs0) as celt_int32;
    ft as i32 * (16384 - decay) >> 15
}

pub fn ec_laplace_encode(
    enc: &mut ec_enc,
    value: &mut i32,
    mut fs: i32,
    decay: i32,
) {
    let mut fl: u32 = 0;
    let mut val: i32 = *value;
    fl = 0;
    if val != 0 {
        let mut s: i32 = 0;
        let mut i: i32 = 0;
        s = -((val < 0) as i32);
        val = val + s ^ s;
        fl = fs as u32;
        fs = ec_laplace_get_freq1(fs, decay);
        i = 1;
        while fs > 0 && i < val {
            fs *= 2;
            fl = fl.wrapping_add((fs + 2 * LAPLACE_MINP) as u32);
            fs = (fs as celt_int32 * decay as celt_int32 >> 15) as i32;
            i += 1;
        }
        if fs <= 0 {
            let mut di: i32 = 0;
            let mut ndi_max: i32 = 0;
            ndi_max = (32768u32
                .wrapping_sub(fl)
                .wrapping_add(LAPLACE_MINP as u32)
                .wrapping_sub(1)
                >> LAPLACE_LOG_MINP) as i32;
            ndi_max = ndi_max - s >> 1;
            di = if val - i < ndi_max - 1 {
                val - i
            } else {
                ndi_max - 1
            };
            fl = fl.wrapping_add(
                ((2 * di + 1 + s) * LAPLACE_MINP) as u32,
            );
            fs = (if (1u32 << 0) < 32768u32.wrapping_sub(fl) {
                1u32 << 0
            } else {
                32768u32.wrapping_sub(fl)
            }) as i32;
            *value = i + di + s ^ s;
        } else {
            fs += LAPLACE_MINP;
            fl = fl.wrapping_add((fs & !s) as u32);
        }
    }
    ec_encode_bin(
        enc,
        fl,
        fl.wrapping_add(fs as u32),
        15,
    );
}

pub fn ec_laplace_decode(
    dec: &mut ec_dec,
    mut fs: i32,
    decay: i32,
) -> i32 {
    let mut val: i32 = 0;
    let mut fl: u32 = 0;
    let mut fm: i32 = 0;
    fm = ec_decode_bin(dec, 15) as i32;
    fl = 0;
    if fm >= fs {
        val += 1;
        fl = fs as u32;
        fs = ec_laplace_get_freq1(fs, decay) + LAPLACE_MINP;
        while fs > LAPLACE_MINP
            && fm as u32 >= fl.wrapping_add((2 * fs) as u32)
        {
            fs *= 2;
            fl = fl.wrapping_add(fs as u32);
            fs = ((fs as celt_int32 - 2 * LAPLACE_MINP as celt_int32) * decay as celt_int32
                >> 15) as i32;
            fs += LAPLACE_MINP;
            val += 1;
        }
        if fs <= LAPLACE_MINP {
            let mut di: i32 = 0;
            di = ((fm as u32).wrapping_sub(fl) >> LAPLACE_LOG_MINP + 1) as i32;
            val += di;
            fl = fl.wrapping_add((2 * di * LAPLACE_MINP) as u32);
        }
        if (fm as u32) < fl.wrapping_add(fs as u32) {
            val = -val;
        } else {
            fl = fl.wrapping_add(fs as u32);
        }
    }
    ec_dec_update(
        dec,
        fl,
        if fl.wrapping_add(fs as u32) < 32768u32 {
            fl.wrapping_add(fs as u32)
        } else {
            32768u32
        },
        32768u32,
    );
    val
}
