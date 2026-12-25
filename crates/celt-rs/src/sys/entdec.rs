// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub use crate::sys::types::{ec_ctx};
pub type __uint32_t = u32;
pub type uint32_t = __uint32_t;
pub type celt_uint32 = uint32_t;
pub type ec_window = celt_uint32;
pub type ec_dec = ec_ctx;
pub const EC_WINDOW_SIZE: i32 = core::mem::size_of::<ec_window>() as i32 * CHAR_BIT;
pub const EC_UINT_BITS: i32 = 8;

fn ec_read_byte(_this: &mut ec_dec) -> i32 {
    if _this.offs < _this.storage {
        let fresh0 = _this.offs;
        _this.offs = _this.offs.wrapping_add(1);
        _this.buf[fresh0 as usize] as i32
    } else {
        0
    }
}

fn ec_read_byte_from_end(_this: &mut ec_dec) -> i32 {
    if _this.end_offs < _this.storage {
        _this.end_offs = _this.end_offs.wrapping_add(1);
        _this.buf[(_this.storage.wrapping_sub(_this.end_offs)) as usize] as i32
    } else {
        0
    }
}

fn ec_dec_normalize(_this: &mut ec_dec) {
    while _this.rng <= EC_CODE_BOT {
        let mut sym: i32 = 0;
        _this.nbits_total += EC_SYM_BITS;
        _this.rng <<= EC_SYM_BITS;
        sym = _this.rem;
        _this.rem = ec_read_byte(_this);
        sym = (sym << EC_SYM_BITS | _this.rem) >> EC_SYM_BITS - EC_CODE_EXTRA;
        _this.val = ((_this.val << EC_SYM_BITS)
            .wrapping_add(EC_SYM_MAX as celt_uint32 & !sym as celt_uint32))
            & EC_CODE_TOP.wrapping_sub(1);
    }
}

pub fn ec_dec_init(
    _this: &mut ec_dec,
    _buf: &[u8],
    _storage: celt_uint32,
) {
    _this.buf = _buf[.._storage as usize].to_vec();
    _this.storage = _storage;
    _this.end_offs = 0;
    _this.end_window = 0;
    _this.nend_bits = 0;
    _this.offs = 0;
    _this.rng = (1u32 << EC_CODE_EXTRA) as celt_uint32;
    _this.rem = ec_read_byte(_this);
    _this.val = _this
        .rng
        .wrapping_sub(1)
        .wrapping_sub((_this.rem >> EC_SYM_BITS - EC_CODE_EXTRA) as celt_uint32);
    _this.error = 0;
    ec_dec_normalize(_this);
    _this.nbits_total = EC_CODE_BITS + 1;
}

pub fn ec_decode(
    _this: &mut ec_dec,
    _ft: u32,
) -> u32 {
    let mut s: u32 = 0;
    _this.ext = _this.rng.wrapping_div(_ft as celt_uint32);
    s = _this.val.wrapping_div((_this.ext)) as u32;
    _ft.wrapping_sub(
        s.wrapping_add(1).wrapping_add(
            _ft.wrapping_sub(s.wrapping_add(1))
                & -((_ft < s.wrapping_add(1)) as i32) as u32,
        ),
    )
}

pub fn ec_decode_bin(
    _this: &mut ec_dec,
    _bits: u32,
) -> u32 {
    let mut s: u32 = 0;
    _this.ext = _this.rng >> _bits;
    s = _this.val.wrapping_div((_this.ext)) as u32;
    ((1i32 << _bits) as u32).wrapping_sub(
        s.wrapping_add(1).wrapping_add(
            ((1i32 << _bits) as u32).wrapping_sub(s.wrapping_add(1))
                & -((((1i32 << _bits) as u32) < s.wrapping_add(1)) as i32) as u32,
        ),
    )
}

pub fn ec_dec_update(
    _this: &mut ec_dec,
    _fl: u32,
    _fh: u32,
    _ft: u32,
) {
    let mut s: celt_uint32 = 0;
    s = _this.ext.wrapping_mul((_ft as celt_uint32).wrapping_sub(_fh as celt_uint32));
    _this.val = _this.val.wrapping_sub(s);
    _this.rng = if _fl > 0 {
        _this.ext.wrapping_mul((_fh as celt_uint32).wrapping_sub(_fl as celt_uint32))
    } else {
        _this.rng.wrapping_sub(s)
    };
    ec_dec_normalize(_this);
}

pub fn ec_dec_bit_logp(
    _this: &mut ec_dec,
    _logp: u32,
) -> i32 {
    let mut r: celt_uint32 = 0;
    let mut d: celt_uint32 = 0;
    let mut s: celt_uint32 = 0;
    let mut ret: i32 = 0;
    r = _this.rng;
    d = _this.val;
    s = r >> _logp;
    ret = (d < s) as i32;
    if ret == 0 {
        _this.val = d.wrapping_sub(s);
    }
    _this.rng = if ret != 0 { s } else { r.wrapping_sub(s) };
    ec_dec_normalize(_this);
    ret
}

pub fn ec_dec_icdf(
    _this: &mut ec_dec,
    _icdf: &[u8],
    _ftb: u32,
) -> i32 {
    let mut r: celt_uint32 = 0;
    let mut d: celt_uint32 = 0;
    let mut s: celt_uint32 = 0;
    let mut t: celt_uint32 = 0;
    let mut ret: i32 = 0;
    s = _this.rng;
    d = _this.val;
    r = s >> _ftb;
    ret = -1;
    loop {
        t = s;
        ret += 1;
        s = r.wrapping_mul(_icdf[ret as usize] as celt_uint32);
        if !(d < s) {
            break;
        }
    }
    _this.val = d.wrapping_sub(s);
    _this.rng = t.wrapping_sub(s);
    ec_dec_normalize(_this);
    ret
}

pub fn ec_dec_uint(
    _this: &mut ec_dec,
    mut _ft: celt_uint32,
) -> celt_uint32 {
    let mut ft: u32 = 0;
    let mut s: u32 = 0;
    let mut ftb: i32 = 0;
    _ft = _ft.wrapping_sub(1);
    ftb = EC_CLZ0 - _ft.leading_zeros() as i32;
    if ftb > EC_UINT_BITS {
        let mut t: celt_uint32 = 0;
        ftb -= EC_UINT_BITS;
        ft = ((_ft >> ftb) as u32).wrapping_add(1);
        s = ec_decode(_this, ft);
        ec_dec_update(_this, s, s.wrapping_add(1), ft);
        t = (s as celt_uint32) << ftb | ec_dec_bits(_this, ftb as u32);
        if t <= _ft {
            return t;
        }
        _this.error = 1;
        _ft
    } else {
        _ft = _ft.wrapping_add(1);
        s = ec_decode(_this, _ft as u32);
        ec_dec_update(
            _this,
            s,
            s.wrapping_add(1),
            _ft as u32,
        );
        s as celt_uint32
    }
}

pub fn ec_dec_bits(
    _this: &mut ec_dec,
    _bits: u32,
) -> celt_uint32 {
    let mut window: ec_window = 0;
    let mut available: i32 = 0;
    let mut ret: celt_uint32 = 0;
    window = _this.end_window;
    available = _this.nend_bits;
    if (available as u32) < _bits {
        loop {
            window |= (ec_read_byte_from_end(_this) as ec_window) << available;
            available += EC_SYM_BITS;
            if !(available <= EC_WINDOW_SIZE - EC_SYM_BITS) {
                break;
            }
        }
    }
    ret = window
        & (1u32 << _bits)
            .wrapping_sub(1);
    window >>= _bits;
    available = (available as u32).wrapping_sub(_bits) as i32;
    _this.end_window = window;
    _this.nend_bits = available;
    _this.nbits_total = (_this.nbits_total as u32).wrapping_add(_bits) as i32;
    ret
}
pub const EC_CLZ0: i32 = core::mem::size_of::<u32>() as i32 * CHAR_BIT;
pub const __CHAR_BIT__: i32 = 8;
pub const CHAR_BIT: i32 = __CHAR_BIT__;
pub const EC_SYM_BITS: i32 = 8;
pub const EC_CODE_BITS: i32 = 32;
pub const EC_SYM_MAX: u32 = (1u32 << EC_SYM_BITS).wrapping_sub(1);
pub const EC_CODE_TOP: celt_uint32 = 1u32 << EC_CODE_BITS - 1;
pub const EC_CODE_BOT: celt_uint32 = EC_CODE_TOP >> EC_SYM_BITS;
pub const EC_CODE_EXTRA: i32 = (EC_CODE_BITS - 2) % EC_SYM_BITS + 1;
