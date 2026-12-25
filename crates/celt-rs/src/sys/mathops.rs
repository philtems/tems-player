// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub type __uint32_t = u32;
pub type uint32_t = __uint32_t;
pub type celt_uint32 = uint32_t;

pub fn isqrt32(mut _val: celt_uint32) -> u32 {
    let mut b: u32 = 0;
    let mut g: u32 = 0;
    let mut bshift: i32 = 0;
    g = 0;
    bshift = EC_CLZ0 - _val.leading_zeros() as i32 - 1 >> 1;
    b = 1u32 << bshift;
    loop {
        let mut t: celt_uint32 = 0;
        t = ((g as celt_uint32) << 1).wrapping_add(b as celt_uint32) << bshift;
        if t <= _val {
            g = g.wrapping_add(b);
            _val = _val.wrapping_sub(t);
        }
        b >>= 1;
        bshift -= 1;
        if !(bshift >= 0) {
            break;
        }
    }
    g
}
pub const CHAR_BIT: i32 = __CHAR_BIT__;
pub const __CHAR_BIT__: i32 = 8;
pub const EC_CLZ0: i32 = core::mem::size_of::<u32>() as i32 * CHAR_BIT;
