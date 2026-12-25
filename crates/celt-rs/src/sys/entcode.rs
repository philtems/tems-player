// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub use crate::sys::types::ec_ctx;
pub type __uint32_t = u32;
pub type uint32_t = __uint32_t;
pub type celt_uint32 = uint32_t;
pub type ec_window = celt_uint32;
pub const BITRES: i32 = 3;

pub fn ec_tell_frac(_this: &ec_ctx) -> celt_uint32 {
    let mut nbits: celt_uint32 = 0;
    let mut r: celt_uint32 = 0;
    let mut l: i32 = 0;
    let mut i: i32 = 0;
    nbits = (_this.nbits_total << BITRES) as celt_uint32;
    l = EC_CLZ0 - _this.rng.leading_zeros() as i32;
    r = _this.rng >> l - 16;
    i = BITRES;
    loop {
        let fresh0 = i;
        i = i - 1;
        if !(fresh0 > 0) {
            break;
        }
        let mut b: i32 = 0;
        r = r.wrapping_mul(r) >> 15;
        b = (r >> 16) as i32;
        l = l << 1 | b;
        r >>= b;
    }
    nbits.wrapping_sub(l as celt_uint32)
}
pub const CHAR_BIT: i32 = __CHAR_BIT__;
pub const EC_CLZ0: i32 = core::mem::size_of::<u32>() as i32 * CHAR_BIT;
pub const __CHAR_BIT__: i32 = 8;
