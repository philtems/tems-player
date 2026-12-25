// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub use crate::sys::types::{ec_ctx};
pub type size_t = usize;
pub type __uint32_t = u32;
pub type uint32_t = __uint32_t;
pub type celt_uint32 = uint32_t;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub const EC_WINDOW_SIZE: i32 = core::mem::size_of::<ec_window>() as i32 * CHAR_BIT;
pub const EC_UINT_BITS: i32 = 8;

fn ec_write_byte(
    _this: &mut ec_enc,
    _value: u32,
) -> i32 {
    if _this.offs.wrapping_add(_this.end_offs) >= _this.storage {
        return -1;
    }
    let fresh0 = _this.offs;
    _this.offs = _this.offs.wrapping_add(1);
    _this.buf[fresh0 as usize] = _value as u8;
    0
}

fn ec_write_byte_at_end(
    _this: &mut ec_enc,
    _value: u32,
) -> i32 {
    if _this.offs.wrapping_add(_this.end_offs) >= _this.storage {
        return -1;
    }
    _this.end_offs = _this.end_offs.wrapping_add(1);
    _this.buf[(_this.storage.wrapping_sub(_this.end_offs)) as usize] = _value as u8;
    0
}

fn ec_enc_carry_out(
    _this: &mut ec_enc,
    _c: i32,
) {
    if _c as u32 != EC_SYM_MAX {
        let mut carry: i32 = 0;
        carry = _c >> EC_SYM_BITS;
        if _this.rem >= 0 {
            _this.error |= ec_write_byte(_this, (_this.rem + carry) as u32);
        }
        if _this.ext > 0 {
            let mut sym: u32 = 0;
            sym = EC_SYM_MAX.wrapping_add(carry as u32) & EC_SYM_MAX;
            loop {
                _this.error |= ec_write_byte(_this, sym);
                _this.ext = _this.ext.wrapping_sub(1);
                if !(_this.ext > 0) {
                    break;
                }
            }
        }
        _this.rem = (_c as u32 & EC_SYM_MAX) as i32;
    } else {
        _this.ext = _this.ext.wrapping_add(1);
    };
}

fn ec_enc_normalize(_this: &mut ec_enc) {
    while _this.rng <= EC_CODE_BOT {
        ec_enc_carry_out(_this, (_this.val >> EC_CODE_SHIFT) as i32);
        _this.val = _this.val << EC_SYM_BITS
            & EC_CODE_TOP.wrapping_sub(1);
        _this.rng <<= EC_SYM_BITS;
        _this.nbits_total += EC_SYM_BITS;
    }
}

pub fn ec_enc_init(
    _this: &mut ec_enc,
    _size: celt_uint32,
) {
    _this.buf = vec![0u8; _size as usize];
    _this.storage = _size;
    _this.end_offs = 0;
    _this.end_window = 0;
    _this.nend_bits = 0;
    _this.nbits_total = EC_CODE_BITS + 1;
    _this.offs = 0;
    _this.rng = EC_CODE_TOP;
    _this.rem = -1;
    _this.val = 0;
    _this.ext = 0;
    _this.error = 0;
}

pub fn ec_encode(
    _this: &mut ec_enc,
    _fl: u32,
    _fh: u32,
    _ft: u32,
) {
    let mut r: celt_uint32 = 0;
    r = _this.rng.wrapping_div(_ft as celt_uint32);
    if _fl > 0 {
        _this.val = (_this.val
            .wrapping_add(
                _this
                    .rng
                    .wrapping_sub(
                        r
                            .wrapping_mul(
                                (_ft as celt_uint32).wrapping_sub(_fl as celt_uint32),
                            ),
                    ) as u32,
            ));
        _this.rng = r
            .wrapping_mul((_fh as u32).wrapping_sub(_fl as u32));
    } else {
        _this.rng = ((_this.rng as u32)
            .wrapping_sub(
                r.wrapping_mul((_ft as celt_uint32).wrapping_sub(_fh as celt_uint32))
                    as u32,
            ));
    }
    ec_enc_normalize(_this);
}

pub fn ec_encode_bin(
    _this: &mut ec_enc,
    _fl: u32,
    _fh: u32,
    _bits: u32,
) {
    let mut r: celt_uint32 = 0;
    r = _this.rng >> _bits;
    if _fl > 0 {
        _this.val = _this.val
            .wrapping_add(
                _this
                    .rng
                    .wrapping_sub(
                        r
                            .wrapping_mul(
                                ((1i32 << _bits) as celt_uint32)
                                    .wrapping_sub(_fl as celt_uint32),
                            ),
                    ) as u32,
            );
        _this.rng = r
            .wrapping_mul((_fh as u32).wrapping_sub(_fl as u32));
    } else {
        _this.rng = (_this.rng as u32)
            .wrapping_sub(
                r
                    .wrapping_mul(
                        ((1i32 << _bits) as celt_uint32)
                            .wrapping_sub(_fh as celt_uint32),
                    ) as u32,
            );
    }
    ec_enc_normalize(_this);
}

pub fn ec_enc_bit_logp(
    _this: &mut ec_enc,
    _val: i32,
    _logp: u32,
) {
    let mut r: celt_uint32 = 0;
    let mut s: celt_uint32 = 0;
    let mut l: celt_uint32 = 0;
    r = _this.rng;
    l = _this.val;
    s = r >> _logp;
    r = r.wrapping_sub(s);
    if _val != 0 {
        _this.val = l.wrapping_add(r);
    }
    _this.rng = if _val != 0 { s } else { r };
    ec_enc_normalize(_this);
}

pub fn ec_enc_icdf(
    _this: &mut ec_enc,
    _s: i32,
    _icdf: &[u8],
    _ftb: u32,
) {
    let mut r: celt_uint32 = 0;
    r = _this.rng >> _ftb;
    if _s > 0 {
        _this.val = _this
            .val
            .wrapping_add(
                _this
                    .rng
                    .wrapping_sub(
                        r
                            .wrapping_mul(
                                _icdf[(_s - 1) as usize] as celt_uint32,
                            ),
                    ),
            );
        _this.rng = r
            .wrapping_mul(
                (_icdf[(_s - 1) as usize] as i32 - _icdf[_s as usize] as i32) as celt_uint32,
            );
    } else {
        _this.rng = _this
            .rng
            .wrapping_sub(r.wrapping_mul(_icdf[_s as usize] as celt_uint32));
    }
    ec_enc_normalize(_this);
}

pub fn ec_enc_uint(
    _this: &mut ec_enc,
    _fl: celt_uint32,
    mut _ft: celt_uint32,
) {
    let mut ft: u32 = 0;
    let mut fl: u32 = 0;
    let mut ftb: i32 = 0;
    _ft = _ft.wrapping_sub(1);
    ftb = EC_CLZ0 - _ft.leading_zeros() as i32;
    if ftb > EC_UINT_BITS {
        ftb -= EC_UINT_BITS;
        ft = (_ft >> ftb).wrapping_add(1) as u32;
        fl = (_fl >> ftb) as u32;
        ec_encode(_this, fl, fl.wrapping_add(1), ft);
        ec_enc_bits(
            _this,
            _fl & (1u32 << ftb).wrapping_sub(1),
            ftb as u32,
        );
    } else {
        ec_encode(
            _this,
            _fl as u32,
            (_fl as u32).wrapping_add(1),
            (_ft as u32).wrapping_add(1),
        );
    };
}

pub fn ec_enc_bits(
    _this: &mut ec_enc,
    _fl: celt_uint32,
    _bits: u32,
) {
    let mut window: ec_window = 0;
    let mut used: i32 = 0;
    window = _this.end_window;
    used = _this.nend_bits;
    if (used as u32).wrapping_add(_bits) > EC_WINDOW_SIZE as u32 {
        loop {
            _this.error |= ec_write_byte_at_end(
                _this,
                window as u32 & EC_SYM_MAX,
            );
            window >>= EC_SYM_BITS;
            used -= EC_SYM_BITS;
            if !(used >= EC_SYM_BITS) {
                break;
            }
        }
    }
    window |= _fl << used;
    used = (used as u32).wrapping_add(_bits) as i32;
    _this.end_window = window;
    _this.nend_bits = used;
    _this.nbits_total = (_this.nbits_total as u32).wrapping_add(_bits) as i32;
}

pub fn ec_enc_patch_initial_bits(
    _this: &mut ec_enc,
    _val: u32,
    _nbits: u32,
) {
    let mut shift: i32 = 0;
    let mut mask: u32 = 0;
    shift = 8u32.wrapping_sub(_nbits) as i32;
    mask = (((1i32 << _nbits) - 1) << shift) as u32;
    if _this.offs > 0 {
        _this.buf[0] = (_this.buf[0] as u32 & !mask | _val << shift) as u8;
    } else if _this.rem >= 0 {
        _this.rem = (_this.rem as u32 & !mask | _val << shift) as i32;
    } else if _this.rng <= EC_CODE_TOP >> shift {
        _this.val = _this.val & !(mask << EC_CODE_SHIFT)
            | _val << (EC_CODE_SHIFT + shift);
    } else {
        _this.error = -1;
    };
}

pub fn ec_enc_shrink(_this: &mut ec_enc, _size: celt_uint32) {
    let end_offs = _this.end_offs as usize;
    let storage = _this.storage as usize;
    let size = _size as usize;
    let src = storage - end_offs;
    let dst = size - end_offs;
    _this.buf.copy_within(src..src + end_offs, dst);
    _this.storage = _size;
}

pub fn ec_enc_done(_this: &mut ec_enc) {
    let mut window: ec_window = 0;
    let mut used: i32 = 0;
    let mut msk: celt_uint32 = 0;
    let mut end: celt_uint32 = 0;
    let mut l: i32 = 0;
    l = EC_CODE_BITS - (EC_CLZ0 - _this.rng.leading_zeros() as i32);
    msk = EC_CODE_TOP.wrapping_sub(1) >> l;
    end = _this.val.wrapping_add(msk) & !msk;
    if end | msk >= _this.val.wrapping_add(_this.rng) {
        l += 1;
        msk >>= 1;
        end = _this.val.wrapping_add(msk) & !msk;
    }
    while l > 0 {
        ec_enc_carry_out(_this, (end >> EC_CODE_SHIFT) as i32);
        end = end << EC_SYM_BITS & EC_CODE_TOP.wrapping_sub(1);
        l -= EC_SYM_BITS;
    }
    if _this.rem >= 0 || _this.ext > 0 {
        ec_enc_carry_out(_this, 0);
    }
    window = _this.end_window;
    used = _this.nend_bits;
    while used >= EC_SYM_BITS {
        _this.error |= ec_write_byte_at_end(_this, window as u32 & EC_SYM_MAX);
        window >>= EC_SYM_BITS;
        used -= EC_SYM_BITS;
    }
    if _this.error == 0 {
        let start = _this.offs as usize;
        let end_pos = (_this.storage.wrapping_sub(_this.end_offs)) as usize;
        if start <= end_pos {
            _this.buf[start..end_pos].fill(0);
        }
        if used > 0 {
            if _this.end_offs >= _this.storage {
                _this.error = -1;
            } else {
                l = -l;
                if _this.offs.wrapping_add(_this.end_offs) >= _this.storage
                    && l < used
                {
                    window &= ((1i32 << l) - 1) as ec_window;
                    _this.error = -1;
                }
            }
            let idx = _this
                .storage
                .wrapping_sub(_this.end_offs)
                .wrapping_sub(1) as usize;
            let fresh1 = &mut _this.buf[idx];
            *fresh1 = (*fresh1 as i32
                | window as u8 as i32) as u8;
        }
    }
}
pub const EC_CLZ0: i32 = core::mem::size_of::<u32>() as i32 * CHAR_BIT;
pub const __CHAR_BIT__: i32 = 8;
pub const CHAR_BIT: i32 = __CHAR_BIT__;
pub const EC_SYM_BITS: i32 = 8;
pub const EC_CODE_BITS: i32 = 32;
pub const EC_SYM_MAX: u32 = (1u32 << EC_SYM_BITS).wrapping_sub(1);
pub const EC_CODE_SHIFT: i32 = EC_CODE_BITS - EC_SYM_BITS - 1;
pub const EC_CODE_TOP: celt_uint32 = 1u32 << EC_CODE_BITS - 1;
pub const EC_CODE_BOT: celt_uint32 = EC_CODE_TOP >> EC_SYM_BITS;
