// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::entenc::{ec_enc_uint, ec_enc_bits};
use crate::sys::entdec::{ec_dec_uint, ec_dec_bits};
use crate::sys::mathops::{isqrt32};
pub use crate::sys::types::{ec_ctx};
pub type __int16_t = i16;
pub type __uint32_t = u32;
pub type int16_t = __int16_t;
pub type uint32_t = __uint32_t;
pub type celt_int16 = int16_t;
pub type celt_uint32 = uint32_t;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
pub fn log2_frac(
    mut val: celt_uint32,
    mut frac: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut l: ::core::ffi::c_int = 0;
    l = EC_CLZ0 - val.leading_zeros() as i32;
    if val & val.wrapping_sub(1 as celt_uint32) != 0 {
        if l > 16 as ::core::ffi::c_int {
            val = (val >> l - 16 as ::core::ffi::c_int)
                .wrapping_add(
                    (val
                        & (((1 as ::core::ffi::c_int) << l - 16 as ::core::ffi::c_int)
                            - 1 as ::core::ffi::c_int) as celt_uint32)
                        .wrapping_add(
                            ((1 as ::core::ffi::c_int) << l - 16 as ::core::ffi::c_int)
                                as celt_uint32,
                        )
                        .wrapping_sub(1 as celt_uint32) >> l - 16 as ::core::ffi::c_int,
                );
        } else {
            val <<= 16 as ::core::ffi::c_int - l;
        }
        l = (l - 1 as ::core::ffi::c_int) << frac;
        loop {
            let mut b: ::core::ffi::c_int = 0;
            b = (val >> 16 as ::core::ffi::c_int) as ::core::ffi::c_int;
            l += b << frac;
            val = val.wrapping_add(b as celt_uint32) >> b;
            val = val.wrapping_mul(val).wrapping_add(0x7fff as celt_uint32)
                >> 15 as ::core::ffi::c_int;
            let fresh0 = frac;
            frac = frac - 1;
            if !(fresh0 > 0 as ::core::ffi::c_int) {
                break;
            }
        }
        return l + (val > 0x8000 as celt_uint32) as ::core::ffi::c_int;
    } else {
        return (l - 1 as ::core::ffi::c_int) << frac
    };
}
pub const MASK32: ::core::ffi::c_uint = 0xffffffff as ::core::ffi::c_uint;
static INV_TABLE: [celt_uint32; 64] = [
    0x1 as ::core::ffi::c_int as celt_uint32,
    0xaaaaaaab as ::core::ffi::c_uint,
    0xcccccccd as ::core::ffi::c_uint,
    0xb6db6db7 as ::core::ffi::c_uint,
    0x38e38e39 as ::core::ffi::c_int as celt_uint32,
    0xba2e8ba3 as ::core::ffi::c_uint,
    0xc4ec4ec5 as ::core::ffi::c_uint,
    0xeeeeeeef as ::core::ffi::c_uint,
    0xf0f0f0f1 as ::core::ffi::c_uint,
    0x286bca1b as ::core::ffi::c_int as celt_uint32,
    0x3cf3cf3d as ::core::ffi::c_int as celt_uint32,
    0xe9bd37a7 as ::core::ffi::c_uint,
    0xc28f5c29 as ::core::ffi::c_uint,
    0x684bda13 as ::core::ffi::c_int as celt_uint32,
    0x4f72c235 as ::core::ffi::c_int as celt_uint32,
    0xbdef7bdf as ::core::ffi::c_uint,
    0x3e0f83e1 as ::core::ffi::c_int as celt_uint32,
    0x8af8af8b as ::core::ffi::c_uint,
    0x914c1bad as ::core::ffi::c_uint,
    0x96f96f97 as ::core::ffi::c_uint,
    0xc18f9c19 as ::core::ffi::c_uint,
    0x2fa0be83 as ::core::ffi::c_int as celt_uint32,
    0xa4fa4fa5 as ::core::ffi::c_uint,
    0x677d46cf as ::core::ffi::c_int as celt_uint32,
    0x1a1f58d1 as ::core::ffi::c_int as celt_uint32,
    0xfafafafb as ::core::ffi::c_uint,
    0x8c13521d as ::core::ffi::c_uint,
    0x586fb587 as ::core::ffi::c_int as celt_uint32,
    0xb823ee09 as ::core::ffi::c_uint,
    0xa08ad8f3 as ::core::ffi::c_uint,
    0xc10c9715 as ::core::ffi::c_uint,
    0xbefbefbf as ::core::ffi::c_uint,
    0xc0fc0fc1 as ::core::ffi::c_uint,
    0x7a44c6b as ::core::ffi::c_int as celt_uint32,
    0xa33f128d as ::core::ffi::c_uint,
    0xe327a977 as ::core::ffi::c_uint,
    0xc7e3f1f9 as ::core::ffi::c_uint,
    0x962fc963 as ::core::ffi::c_uint,
    0x3f2b3885 as ::core::ffi::c_int as celt_uint32,
    0x613716af as ::core::ffi::c_int as celt_uint32,
    0x781948b1 as ::core::ffi::c_int as celt_uint32,
    0x2b2e43db as ::core::ffi::c_int as celt_uint32,
    0xfcfcfcfd as ::core::ffi::c_uint,
    0x6fd0eb67 as ::core::ffi::c_int as celt_uint32,
    0xfa3f47e9 as ::core::ffi::c_uint,
    0xd2fd2fd3 as ::core::ffi::c_uint,
    0x3f4fd3f5 as ::core::ffi::c_int as celt_uint32,
    0xd4e25b9f as ::core::ffi::c_uint,
    0x5f02a3a1 as ::core::ffi::c_int as celt_uint32,
    0xbf5a814b as ::core::ffi::c_uint,
    0x7c32b16d as ::core::ffi::c_int as celt_uint32,
    0xd3431b57 as ::core::ffi::c_uint,
    0xd8fd8fd9 as ::core::ffi::c_uint,
    0x8d28ac43 as ::core::ffi::c_uint,
    0xda6c0965 as ::core::ffi::c_uint,
    0xdb195e8f as ::core::ffi::c_uint,
    0xfdbc091 as ::core::ffi::c_int as celt_uint32,
    0x61f2a4bb as ::core::ffi::c_int as celt_uint32,
    0xdcfdcfdd as ::core::ffi::c_uint,
    0x46fdd947 as ::core::ffi::c_int as celt_uint32,
    0x56be69c9 as ::core::ffi::c_int as celt_uint32,
    0xeb2fdeb3 as ::core::ffi::c_uint,
    0x26e978d5 as ::core::ffi::c_int as celt_uint32,
    0xefdfbf7f as ::core::ffi::c_uint,
];
#[inline]
fn imusdiv32odd(
    mut _a: celt_uint32,
    mut _b: celt_uint32,
    mut _c: celt_uint32,
    mut _d: ::core::ffi::c_int,
) -> celt_uint32 {
    return _a.wrapping_mul(_b).wrapping_sub(_c).wrapping_mul(INV_TABLE[_d as usize])
        & MASK32 as celt_uint32;
}
#[inline]
fn imusdiv32even(
    mut _a: celt_uint32,
    mut _b: celt_uint32,
    mut _c: celt_uint32,
    mut _d: ::core::ffi::c_int,
) -> celt_uint32 {
    let mut inv: celt_uint32 = 0;
    let mut mask: ::core::ffi::c_int = 0;
    let mut shift: ::core::ffi::c_int = 0;
    let mut one: ::core::ffi::c_int = 0;
    shift = EC_CLZ0
        - ((_d ^ _d - 1 as ::core::ffi::c_int) as ::core::ffi::c_uint).leading_zeros()
            as i32;
    inv = INV_TABLE[(_d - 1 as ::core::ffi::c_int >> shift) as usize];
    shift -= 1;
    one = (1 as ::core::ffi::c_int) << shift;
    mask = one - 1 as ::core::ffi::c_int;
    return _a
        .wrapping_mul(_b >> shift)
        .wrapping_sub(_c >> shift)
        .wrapping_add(
            _a
                .wrapping_mul(_b & mask as celt_uint32)
                .wrapping_add(one as celt_uint32)
                .wrapping_sub(_c & mask as celt_uint32) >> shift,
        )
        .wrapping_sub(1 as celt_uint32)
        .wrapping_mul(inv) & MASK32 as celt_uint32;
}
#[inline]
fn ucwrs2(mut _k: ::core::ffi::c_uint) -> ::core::ffi::c_uint {
    return if _k != 0 {
        _k.wrapping_add(_k.wrapping_sub(1 as ::core::ffi::c_uint))
    } else {
        0 as ::core::ffi::c_uint
    };
}
#[inline]
fn ncwrs2(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        (4 as celt_uint32).wrapping_mul(_k as celt_uint32)
    } else {
        1 as celt_uint32
    };
}
#[inline]
fn ucwrs3(mut _k: ::core::ffi::c_uint) -> celt_uint32 {
    return if _k != 0 {
        (2 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_sub(2 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_add(1 as celt_uint32)
    } else {
        0 as celt_uint32
    };
}
#[inline]
fn ncwrs3(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        (2 as celt_uint32)
            .wrapping_mul(
                (2 as celt_uint32)
                    .wrapping_mul(_k as celt_uint32)
                    .wrapping_mul(_k as celt_uint32)
                    .wrapping_add(1 as celt_uint32),
            )
    } else {
        1 as celt_uint32
    };
}
#[inline]
fn ucwrs4(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        imusdiv32odd(
            (2 as ::core::ffi::c_int * _k) as celt_uint32,
            ((2 as ::core::ffi::c_int * _k - 3 as ::core::ffi::c_int) as celt_uint32)
                .wrapping_mul(_k as celt_uint32)
                .wrapping_add(4 as celt_uint32),
            3 as celt_uint32,
            1 as ::core::ffi::c_int,
        )
    } else {
        0 as celt_uint32
    };
}
#[inline]
fn ncwrs4(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        (_k as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_add(2 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_div(3 as celt_uint32) << 3 as ::core::ffi::c_int
    } else {
        1 as celt_uint32
    };
}
#[inline]
fn ucwrs5(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        (((_k - 2 as ::core::ffi::c_int) as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_add(5 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_sub(4 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_div(3 as celt_uint32) << 1 as ::core::ffi::c_int)
            .wrapping_add(1 as celt_uint32)
    } else {
        0 as celt_uint32
    };
}
#[inline]
fn ncwrs5(mut _k: ::core::ffi::c_int) -> celt_uint32 {
    return if _k != 0 {
        ((_k as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_add(5 as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_mul(_k as celt_uint32)
            .wrapping_div(3 as celt_uint32) << 2 as ::core::ffi::c_int)
            .wrapping_add(2 as celt_uint32)
    } else {
        1 as celt_uint32
    };
}
#[inline]
fn unext(
    mut _ui: &mut [celt_uint32],
    mut _len: ::core::ffi::c_uint,
    mut _ui0: celt_uint32,
) {
    let mut ui1: celt_uint32 = 0;
    let mut j: ::core::ffi::c_uint = 0;
    j = 1 as ::core::ffi::c_uint;
    loop {
        ui1 = (_ui[j as usize])
            .wrapping_add(_ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize])
            .wrapping_add(_ui0);
        _ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize] = _ui0;
        _ui0 = ui1;
        j = j.wrapping_add(1);
        if !(j < _len) {
            break;
        }
    }
    _ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize] = _ui0;
}
#[inline]
fn uprev(
    mut _ui: &mut [celt_uint32],
    mut _n: ::core::ffi::c_uint,
    mut _ui0: celt_uint32,
) {
    let mut ui1: celt_uint32 = 0;
    let mut j: ::core::ffi::c_uint = 0;
    j = 1 as ::core::ffi::c_uint;
    loop {
        ui1 = (_ui[j as usize])
            .wrapping_sub(_ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize])
            .wrapping_sub(_ui0);
        _ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize] = _ui0;
        _ui0 = ui1;
        j = j.wrapping_add(1);
        if !(j < _n) {
            break;
        }
    }
    _ui[j.wrapping_sub(1 as ::core::ffi::c_uint) as usize] = _ui0;
}
fn ncwrs_urow(
    mut _n: ::core::ffi::c_uint,
    mut _k: ::core::ffi::c_uint,
    mut _u: &mut [celt_uint32],
) -> celt_uint32 {
    let mut um2: celt_uint32 = 0;
    let mut len: ::core::ffi::c_uint = 0;
    let mut k: ::core::ffi::c_uint = 0;
    len = _k.wrapping_add(2 as ::core::ffi::c_uint);
    _u[0 as ::core::ffi::c_int as usize] = 0 as celt_uint32;
    um2 = 1 as celt_uint32;
    _u[1 as ::core::ffi::c_int as usize] = um2;
    if _n <= 6 as ::core::ffi::c_uint || _k > 255 as ::core::ffi::c_uint {
        k = 2 as ::core::ffi::c_uint;
        loop {
            _u[k as usize] = (k << 1 as ::core::ffi::c_int)
                .wrapping_sub(1 as ::core::ffi::c_uint) as celt_uint32;
            k = k.wrapping_add(1);
            if !(k < len) {
                break;
            }
        }
        k = 2 as ::core::ffi::c_uint;
        while k < _n {
            unext(
                &mut _u[1 as ::core::ffi::c_int as usize..],
                _k.wrapping_add(1 as ::core::ffi::c_uint),
                1 as celt_uint32,
            );
            k = k.wrapping_add(1);
        }
    } else {
        let mut um1: celt_uint32 = 0;
        let mut n2m1: celt_uint32 = 0;
        um1 = (_n << 1 as ::core::ffi::c_int).wrapping_sub(1 as ::core::ffi::c_uint)
            as celt_uint32;
        n2m1 = um1;
        _u[2 as ::core::ffi::c_int as usize] = n2m1;
        k = 3 as ::core::ffi::c_uint;
        while k < len {
            um2 = imusdiv32even(
                    n2m1,
                    um1,
                    um2,
                    k.wrapping_sub(1 as ::core::ffi::c_uint) as ::core::ffi::c_int,
                )
                .wrapping_add(um2);
            _u[k as usize] = um2;
            k = k.wrapping_add(1);
            if k >= len {
                break;
            }
            um1 = imusdiv32odd(
                    n2m1,
                    um2,
                    um1,
                    (k.wrapping_sub(1 as ::core::ffi::c_uint) >> 1 as ::core::ffi::c_int)
                        as ::core::ffi::c_int,
                )
                .wrapping_add(um1);
            _u[k as usize] = um1;
            k = k.wrapping_add(1);
        }
    }
    return (_u[_k as usize])
        .wrapping_add(_u[_k.wrapping_add(1 as ::core::ffi::c_uint) as usize]);
}
#[inline]
fn cwrsi1(
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
) {
    let mut s: ::core::ffi::c_int = 0;
    s = -(_i as ::core::ffi::c_int);
    _y[0 as ::core::ffi::c_int as usize] = _k + s ^ s;
}
#[inline]
fn cwrsi2(
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
) {
    let mut p: celt_uint32 = 0;
    let mut s: ::core::ffi::c_int = 0;
    let mut yj: ::core::ffi::c_int = 0;
    p = ucwrs2((_k as ::core::ffi::c_uint).wrapping_add(1 as ::core::ffi::c_uint))
        as celt_uint32;
    s = -((_i >= p) as ::core::ffi::c_int);
    _i = _i.wrapping_sub(p & s as celt_uint32);
    yj = _k;
    _k = (_i.wrapping_add(1 as celt_uint32) >> 1 as ::core::ffi::c_int)
        as ::core::ffi::c_int;
    p = ucwrs2(_k as ::core::ffi::c_uint) as celt_uint32;
    _i = _i.wrapping_sub(p);
    yj -= _k;
    _y[0 as ::core::ffi::c_int as usize] = yj + s ^ s;
    cwrsi1(_k, _i, &mut _y[1 as ::core::ffi::c_int as usize..]);
}
fn cwrsi3(
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
) {
    let mut p: celt_uint32 = 0;
    let mut s: ::core::ffi::c_int = 0;
    let mut yj: ::core::ffi::c_int = 0;
    p = ucwrs3((_k as ::core::ffi::c_uint).wrapping_add(1 as ::core::ffi::c_uint));
    s = -((_i >= p) as ::core::ffi::c_int);
    _i = _i.wrapping_sub(p & s as celt_uint32);
    yj = _k;
    _k = (if _i > 0 as celt_uint32 {
        isqrt32((2 as celt_uint32).wrapping_mul(_i).wrapping_sub(1 as celt_uint32))
            .wrapping_add(1 as ::core::ffi::c_uint) >> 1 as ::core::ffi::c_int
    } else {
        0 as ::core::ffi::c_uint
    }) as ::core::ffi::c_int;
    p = ucwrs3(_k as ::core::ffi::c_uint);
    _i = _i.wrapping_sub(p);
    yj -= _k;
    _y[0 as ::core::ffi::c_int as usize] = yj + s ^ s;
    cwrsi2(_k, _i, &mut _y[1 as ::core::ffi::c_int as usize..]);
}
fn cwrsi4(
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
) {
    let mut p: celt_uint32 = 0;
    let mut s: ::core::ffi::c_int = 0;
    let mut yj: ::core::ffi::c_int = 0;
    let mut kl: ::core::ffi::c_int = 0;
    let mut kr: ::core::ffi::c_int = 0;
    p = ucwrs4(_k + 1 as ::core::ffi::c_int);
    s = -((_i >= p) as ::core::ffi::c_int);
    _i = _i.wrapping_sub(p & s as celt_uint32);
    yj = _k;
    kl = 0 as ::core::ffi::c_int;
    kr = _k;
    loop {
        _k = kl + kr >> 1 as ::core::ffi::c_int;
        p = ucwrs4(_k);
        if p < _i {
            if _k >= kr {
                break;
            }
            kl = _k + 1 as ::core::ffi::c_int;
        } else {
            if !(p > _i) {
                break;
            }
            kr = _k - 1 as ::core::ffi::c_int;
        }
    }
    _i = _i.wrapping_sub(p);
    yj -= _k;
    _y[0 as ::core::ffi::c_int as usize] = yj + s ^ s;
    cwrsi3(_k, _i, &mut _y[1 as ::core::ffi::c_int as usize..]);
}
fn cwrsi5(
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
) {
    let mut p: celt_uint32 = 0;
    let mut s: ::core::ffi::c_int = 0;
    let mut yj: ::core::ffi::c_int = 0;
    p = ucwrs5(_k + 1 as ::core::ffi::c_int);
    s = -((_i >= p) as ::core::ffi::c_int);
    _i = _i.wrapping_sub(p & s as celt_uint32);
    yj = _k;
    let mut kl: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut kr: ::core::ffi::c_int = _k;
    loop {
        _k = kl + kr >> 1 as ::core::ffi::c_int;
        p = ucwrs5(_k);
        if p < _i {
            if _k >= kr {
                break;
            }
            kl = _k + 1 as ::core::ffi::c_int;
        } else {
            if !(p > _i) {
                break;
            }
            kr = _k - 1 as ::core::ffi::c_int;
        }
    }
    _i = _i.wrapping_sub(p);
    yj -= _k;
    _y[0 as ::core::ffi::c_int as usize] = yj + s ^ s;
    cwrsi4(_k, _i, &mut _y[1 as ::core::ffi::c_int as usize..]);
}
fn cwrsi(
    mut _n: ::core::ffi::c_int,
    mut _k: ::core::ffi::c_int,
    mut _i: celt_uint32,
    mut _y: &mut [i32],
    mut _u: &mut [celt_uint32],
) {
    let mut j: ::core::ffi::c_int = 0;
    j = 0 as ::core::ffi::c_int;
    loop {
        let mut p: celt_uint32 = 0;
        let mut s: ::core::ffi::c_int = 0;
        let mut yj: ::core::ffi::c_int = 0;
        p = _u[(_k + 1 as ::core::ffi::c_int) as usize];
        s = -((_i >= p) as ::core::ffi::c_int);
        _i = _i.wrapping_sub(p & s as celt_uint32);
        yj = _k;
        p = _u[_k as usize];
        while p > _i {
            _k -= 1;
            p = _u[_k as usize];
        }
        _i = _i.wrapping_sub(p);
        yj -= _k;
        _y[j as usize] = yj + s ^ s;
        uprev(
            _u,
            (_k + 2 as ::core::ffi::c_int) as ::core::ffi::c_uint,
            0 as celt_uint32,
        );
        j += 1;
        if !(j < _n) {
            break;
        }
    };
}
#[inline]
fn icwrs1(
    mut _y: &[i32],
    mut _k: &mut i32,
) -> celt_uint32 {
    *_k = crate::sys::rt::abs(_y[0 as ::core::ffi::c_int as usize]);
    return (_y[0 as ::core::ffi::c_int as usize] < 0 as ::core::ffi::c_int)
        as ::core::ffi::c_int as celt_uint32;
}
#[inline]
fn icwrs2(
    mut _y: &[i32],
    mut _k: &mut i32,
) -> celt_uint32 {
    let mut i: celt_uint32 = 0;
    let mut k: ::core::ffi::c_int = 0;
    i = icwrs1(&_y[1 as ::core::ffi::c_int as usize..], &mut k);
    i = (i as ::core::ffi::c_uint).wrapping_add(ucwrs2(k as ::core::ffi::c_uint))
        as celt_uint32 as celt_uint32;
    k += crate::sys::rt::abs(_y[0 as ::core::ffi::c_int as usize]);
    if _y[0 as ::core::ffi::c_int as usize] < 0 as ::core::ffi::c_int {
        i = (i as ::core::ffi::c_uint)
            .wrapping_add(
                ucwrs2((k as ::core::ffi::c_uint).wrapping_add(1 as ::core::ffi::c_uint)),
            ) as celt_uint32 as celt_uint32;
    }
    *_k = k;
    return i;
}
#[inline]
fn icwrs3(
    mut _y: &[i32],
    mut _k: &mut i32,
) -> celt_uint32 {
    let mut i: celt_uint32 = 0;
    let mut k: ::core::ffi::c_int = 0;
    i = icwrs2(&_y[1 as ::core::ffi::c_int as usize..], &mut k);
    i = i.wrapping_add(ucwrs3(k as ::core::ffi::c_uint));
    k += crate::sys::rt::abs(_y[0 as ::core::ffi::c_int as usize]);
    if _y[0 as ::core::ffi::c_int as usize] < 0 as ::core::ffi::c_int {
        i = i
            .wrapping_add(
                ucwrs3((k as ::core::ffi::c_uint).wrapping_add(1 as ::core::ffi::c_uint)),
            );
    }
    *_k = k;
    return i;
}
#[inline]
fn icwrs4(
    mut _y: &[i32],
    mut _k: &mut i32,
) -> celt_uint32 {
    let mut i: celt_uint32 = 0;
    let mut k: ::core::ffi::c_int = 0;
    i = icwrs3(&_y[1 as ::core::ffi::c_int as usize..], &mut k);
    i = i.wrapping_add(ucwrs4(k));
    k += crate::sys::rt::abs(_y[0 as ::core::ffi::c_int as usize]);
    if _y[0 as ::core::ffi::c_int as usize] < 0 as ::core::ffi::c_int {
        i = i.wrapping_add(ucwrs4(k + 1 as ::core::ffi::c_int));
    }
    *_k = k;
    return i;
}
#[inline]
fn icwrs5(
    mut _y: &[i32],
    mut _k: &mut i32,
) -> celt_uint32 {
    let mut i: celt_uint32 = 0;
    let mut k: ::core::ffi::c_int = 0;
    i = icwrs4(&_y[1 as ::core::ffi::c_int as usize..], &mut k);
    i = i.wrapping_add(ucwrs5(k));
    k += crate::sys::rt::abs(_y[0 as ::core::ffi::c_int as usize]);
    if _y[0 as ::core::ffi::c_int as usize] < 0 as ::core::ffi::c_int {
        i = i.wrapping_add(ucwrs5(k + 1 as ::core::ffi::c_int));
    }
    *_k = k;
    return i;
}
pub fn icwrs(
    mut _n: ::core::ffi::c_int,
    mut _k: ::core::ffi::c_int,
    mut _nc: &mut celt_uint32,
    mut _y: &[i32],
    mut _u: &mut [celt_uint32],
) -> celt_uint32 {
    let mut i: celt_uint32 = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut k: ::core::ffi::c_int = 0;
    _u[0 as ::core::ffi::c_int as usize] = 0 as celt_uint32;
    k = 1 as ::core::ffi::c_int;
    while k <= _k + 1 as ::core::ffi::c_int {
        _u[k as usize] = ((k << 1 as ::core::ffi::c_int)
            - 1 as ::core::ffi::c_int) as celt_uint32;
        k += 1;
    }
    i = icwrs1(
        &_y[(_n as usize) - 1..],
        &mut k,
    );
    j = _n - 2 as ::core::ffi::c_int;
    i = i.wrapping_add(_u[k as usize]);
    k += crate::sys::rt::abs(_y[j as usize]);
    if _y[j as usize] < 0 as ::core::ffi::c_int {
        i = i.wrapping_add(_u[(k + 1 as ::core::ffi::c_int) as usize]);
    }
    loop {
        let fresh1 = j;
        j = j - 1;
        if !(fresh1 > 0 as ::core::ffi::c_int) {
            break;
        }
        unext(
            _u,
            (_k + 2 as ::core::ffi::c_int) as ::core::ffi::c_uint,
            0 as celt_uint32,
        );
        i = i.wrapping_add(_u[k as usize]);
        k += crate::sys::rt::abs(_y[j as usize]);
        if _y[j as usize] < 0 as ::core::ffi::c_int {
            i = i.wrapping_add(_u[(k + 1 as ::core::ffi::c_int) as usize]);
        }
    }
    *_nc = (_u[k as usize])
        .wrapping_add(_u[(k + 1 as ::core::ffi::c_int) as usize]);
    return i;
}
pub fn get_required_bits(
    mut _bits: &mut [celt_int16],
    mut _n: ::core::ffi::c_int,
    mut _maxk: ::core::ffi::c_int,
    mut _frac: ::core::ffi::c_int,
) {
    let mut k: ::core::ffi::c_int = 0;
    _bits[0 as ::core::ffi::c_int as usize] = 0 as celt_int16;
    if _n == 1 as ::core::ffi::c_int {
        k = 1 as ::core::ffi::c_int;
        while k <= _maxk {
            _bits[k as usize] = ((1 as ::core::ffi::c_int) << _frac)
                as celt_int16;
            k += 1;
        }
    } else {
        let vla = (_maxk as ::core::ffi::c_uint).wrapping_add(2 as ::core::ffi::c_uint)
            as usize;
        let mut u: Vec<celt_uint32> = ::std::vec::from_elem(0, vla);
        ncwrs_urow(
            _n as ::core::ffi::c_uint,
            _maxk as ::core::ffi::c_uint,
            &mut u,
        );
        k = 1 as ::core::ffi::c_int;
        while k <= _maxk {
            _bits[k as usize] = log2_frac(
                u[k as usize]
                    .wrapping_add(
                        u[(k + 1 as ::core::ffi::c_int) as usize],
                    ),
                _frac,
            ) as celt_int16;
            k += 1;
        }
    };
}
pub fn encode_pulses(
    mut _y: &[i32],
    mut _n: ::core::ffi::c_int,
    mut _k: ::core::ffi::c_int,
    mut _enc: &mut ec_enc,
) {
    let mut i: celt_uint32 = 0;
    if _k == 0 as ::core::ffi::c_int {
        return;
    }
    match _n {
        1 => {
            i = icwrs1(_y, &mut _k);
            ec_enc_bits(_enc, i, 1 as ::core::ffi::c_uint);
        }
        2 => {
            i = icwrs2(_y, &mut _k);
            ec_enc_uint(_enc, i, ncwrs2(_k));
        }
        3 => {
            i = icwrs3(_y, &mut _k);
            ec_enc_uint(_enc, i, ncwrs3(_k));
        }
        4 => {
            i = icwrs4(_y, &mut _k);
            ec_enc_uint(_enc, i, ncwrs4(_k));
        }
        5 => {
            i = icwrs5(_y, &mut _k);
            ec_enc_uint(_enc, i, ncwrs5(_k));
        }
        _ => {
            let mut nc: celt_uint32 = 0;
            let vla = (_k as ::core::ffi::c_uint).wrapping_add(2 as ::core::ffi::c_uint)
                as usize;
            let mut u: Vec<celt_uint32> = ::std::vec::from_elem(0, vla);
            i = icwrs(_n, _k, &mut nc, _y, &mut u);
            ec_enc_uint(_enc, i, nc);
        }
    };
}
pub fn decode_pulses(
    mut _y: &mut [i32],
    mut _n: ::core::ffi::c_int,
    mut _k: ::core::ffi::c_int,
    mut _dec: &mut ec_dec,
) {
    if _k == 0 as ::core::ffi::c_int {
        let mut i: ::core::ffi::c_int = 0;
        i = 0 as ::core::ffi::c_int;
        while i < _n {
            _y[i as usize] = 0 as ::core::ffi::c_int;
            i += 1;
        }
        return;
    }
    match _n {
        1 => {
            cwrsi1(_k, ec_dec_bits(_dec, 1 as ::core::ffi::c_uint), _y);
        }
        2 => {
            cwrsi2(_k, ec_dec_uint(_dec, ncwrs2(_k)), _y);
        }
        3 => {
            cwrsi3(_k, ec_dec_uint(_dec, ncwrs3(_k)), _y);
        }
        4 => {
            cwrsi4(_k, ec_dec_uint(_dec, ncwrs4(_k)), _y);
        }
        5 => {
            cwrsi5(_k, ec_dec_uint(_dec, ncwrs5(_k)), _y);
        }
        _ => {
            let vla = (_k as ::core::ffi::c_uint).wrapping_add(2 as ::core::ffi::c_uint)
                as usize;
            let mut u: Vec<celt_uint32> = ::std::vec::from_elem(0, vla);
            cwrsi(
                _n,
                _k,
                ec_dec_uint(
                    _dec,
                    ncwrs_urow(
                        _n as ::core::ffi::c_uint,
                        _k as ::core::ffi::c_uint,
                        &mut u,
                    ),
                ),
                _y,
                &mut u,
            );
        }
    };
}
pub const CHAR_BIT: ::core::ffi::c_int = __CHAR_BIT__;
pub const EC_CLZ0: ::core::ffi::c_int = ::core::mem::size_of::<::core::ffi::c_uint>()
    as ::core::ffi::c_int * CHAR_BIT;
pub const __CHAR_BIT__: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
