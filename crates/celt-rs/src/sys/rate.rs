// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::entenc::{ec_enc_bit_logp, ec_enc_uint};
use crate::sys::entdec::{ec_dec_bit_logp, ec_dec_uint};
use crate::sys::cwrs::{get_required_bits};
pub use crate::sys::types::{CELTMode, PulseCache, mdct_lookup, kiss_fft_state, kiss_twiddle_cpx, ec_ctx};
pub type __int16_t = i16;
pub type __int32_t = i32;
pub type __uint32_t = u32;
pub type int16_t = __int16_t;
pub type int32_t = __int32_t;
pub type uint32_t = __uint32_t;
pub type celt_int16 = int16_t;
pub type celt_int32 = int32_t;
pub type celt_uint32 = uint32_t;
pub type celt_word16 = ::core::ffi::c_float;
pub type size_t = usize;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
pub const BITRES: ::core::ffi::c_int = 3 as ::core::ffi::c_int;
static LOG2_FRAC_TABLE: [::core::ffi::c_uchar; 24] = [
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    13 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    16 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    19 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    21 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    23 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    24 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    26 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    27 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    28 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    29 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    30 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    31 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    32 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    32 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    34 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    34 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    35 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    36 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    36 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    37 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    37 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
fn fits_in32(
    mut _n: ::core::ffi::c_int,
    mut _k: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    static maxN: [celt_int16; 15] = [
        32767 as ::core::ffi::c_int as celt_int16,
        32767 as ::core::ffi::c_int as celt_int16,
        32767 as ::core::ffi::c_int as celt_int16,
        1476 as ::core::ffi::c_int as celt_int16,
        283 as ::core::ffi::c_int as celt_int16,
        109 as ::core::ffi::c_int as celt_int16,
        60 as ::core::ffi::c_int as celt_int16,
        40 as ::core::ffi::c_int as celt_int16,
        29 as ::core::ffi::c_int as celt_int16,
        24 as ::core::ffi::c_int as celt_int16,
        20 as ::core::ffi::c_int as celt_int16,
        18 as ::core::ffi::c_int as celt_int16,
        16 as ::core::ffi::c_int as celt_int16,
        14 as ::core::ffi::c_int as celt_int16,
        13 as ::core::ffi::c_int as celt_int16,
    ];
    static maxK: [celt_int16; 15] = [
        32767 as ::core::ffi::c_int as celt_int16,
        32767 as ::core::ffi::c_int as celt_int16,
        32767 as ::core::ffi::c_int as celt_int16,
        32767 as ::core::ffi::c_int as celt_int16,
        1172 as ::core::ffi::c_int as celt_int16,
        238 as ::core::ffi::c_int as celt_int16,
        95 as ::core::ffi::c_int as celt_int16,
        53 as ::core::ffi::c_int as celt_int16,
        36 as ::core::ffi::c_int as celt_int16,
        27 as ::core::ffi::c_int as celt_int16,
        22 as ::core::ffi::c_int as celt_int16,
        18 as ::core::ffi::c_int as celt_int16,
        16 as ::core::ffi::c_int as celt_int16,
        15 as ::core::ffi::c_int as celt_int16,
        13 as ::core::ffi::c_int as celt_int16,
    ];
    if _n >= 14 as ::core::ffi::c_int {
        if _k >= 14 as ::core::ffi::c_int {
            return 0 as ::core::ffi::c_int
        } else {
            return (_n <= maxN[_k as usize] as ::core::ffi::c_int) as ::core::ffi::c_int
        }
    } else {
        return (_k <= maxK[_n as usize] as ::core::ffi::c_int) as ::core::ffi::c_int
    };
}
pub fn compute_pulse_cache(
    mut m: &mut CELTMode,
    mut LM: i32,
) {
    let mut C: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut curr: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut nbEntries: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut entryN: [::core::ffi::c_int; 100] = [0; 100];
    let mut entryK: [::core::ffi::c_int; 100] = [0; 100];
    let mut entryI: [::core::ffi::c_int; 100] = [0; 100];
    let mut cindex: Vec<celt_int16> = vec![
        0 as celt_int16;
        (m.nbEBands as usize)
            .wrapping_mul((LM + 2 as ::core::ffi::c_int) as usize)
    ];
    i = 0 as ::core::ffi::c_int;
    while i <= LM + 1 as ::core::ffi::c_int {
        j = 0 as ::core::ffi::c_int;
        while j < m.nbEBands {
            let mut k: ::core::ffi::c_int = 0;
            let mut N: ::core::ffi::c_int = (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int
                - m.eBands[j as usize] as ::core::ffi::c_int) << i
                >> 1 as ::core::ffi::c_int;
            cindex[(i * m.nbEBands + j) as usize] = -(1 as ::core::ffi::c_int)
                as celt_int16;
            k = 0 as ::core::ffi::c_int;
            while k <= i {
                let mut n: ::core::ffi::c_int = 0;
                n = 0 as ::core::ffi::c_int;
                while n < m.nbEBands && (k != i || n < j) {
                    if N
                        == (m.eBands[(n + 1 as ::core::ffi::c_int) as usize]
                            as ::core::ffi::c_int
                            - m.eBands[n as usize] as ::core::ffi::c_int) << k
                            >> 1 as ::core::ffi::c_int
                    {
                        cindex[(i * m.nbEBands + j) as usize] = cindex
                            [(k * m.nbEBands + n) as usize];
                        break;
                    } else {
                        n += 1;
                    }
                }
                k += 1;
            }
            if cindex[(i * m.nbEBands + j) as usize]
                as ::core::ffi::c_int == -(1 as ::core::ffi::c_int)
                && N != 0 as ::core::ffi::c_int
            {
                let mut K: ::core::ffi::c_int = 0;
                entryN[nbEntries as usize] = N;
                K = 0 as ::core::ffi::c_int;
                while fits_in32(N, get_pulses(K + 1 as ::core::ffi::c_int)) != 0
                    && K < MAX_PSEUDO
                {
                    K += 1;
                }
                entryK[nbEntries as usize] = K;
                cindex[(i * m.nbEBands + j) as usize] = curr as celt_int16;
                entryI[nbEntries as usize] = curr;
                curr += K + 1 as ::core::ffi::c_int;
                nbEntries += 1;
            }
            j += 1;
        }
        i += 1;
    }
    let mut bits: Vec<::core::ffi::c_uchar> = vec![
        0 as ::core::ffi::c_uchar;
        curr as usize
    ];
    i = 0 as ::core::ffi::c_int;
    while i < nbEntries {
        let base: ::core::ffi::c_int = entryI[i as usize];
        let mut tmp: [celt_int16; 129] = [0; 129];
        get_required_bits(
            &mut tmp,
            entryN[i as usize],
            get_pulses(entryK[i as usize]),
            BITRES,
        );
        j = 1 as ::core::ffi::c_int;
        while j <= entryK[i as usize] {
            bits[(base + j) as usize] = (tmp[get_pulses(j) as usize] as ::core::ffi::c_int
                - 1 as ::core::ffi::c_int) as ::core::ffi::c_uchar;
            j += 1;
        }
        bits[base as usize] = entryK[i as usize]
            as ::core::ffi::c_uchar;
        i += 1;
    }
    let mut cap: Vec<::core::ffi::c_uchar> = Vec::with_capacity(
        ((LM + 1 as ::core::ffi::c_int) as usize)
            .wrapping_mul(2 as usize)
            .wrapping_mul(m.nbEBands as usize),
    );
    i = 0 as ::core::ffi::c_int;
    while i <= LM {
        C = 1 as ::core::ffi::c_int;
        while C <= 2 as ::core::ffi::c_int {
            j = 0 as ::core::ffi::c_int;
            while j < m.nbEBands {
                let mut N0: ::core::ffi::c_int = 0;
                let mut max_bits: ::core::ffi::c_int = 0;
                N0 = m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int
                    - m.eBands[j as usize] as ::core::ffi::c_int;
                if N0 << i == 1 as ::core::ffi::c_int {
                    max_bits = C * (1 as ::core::ffi::c_int + MAX_FINE_BITS) << BITRES;
                } else {
                    let mut num: celt_int32 = 0;
                    let mut den: celt_int32 = 0;
                    let mut LM0: ::core::ffi::c_int = 0;
                    let mut N_0: ::core::ffi::c_int = 0;
                    let mut offset: ::core::ffi::c_int = 0;
                    let mut ndof: ::core::ffi::c_int = 0;
                    let mut qb: ::core::ffi::c_int = 0;
                    let mut k_0: ::core::ffi::c_int = 0;
                    LM0 = 0 as ::core::ffi::c_int;
                    if N0 > 2 as ::core::ffi::c_int && N0 & 1 as ::core::ffi::c_int == 0
                    {
                        N0 >>= 1 as ::core::ffi::c_int;
                        LM0 -= 1;
                    } else if N0 <= 1 as ::core::ffi::c_int {
                        LM0 = if i < 1 as ::core::ffi::c_int {
                            i
                        } else {
                            1 as ::core::ffi::c_int
                        };
                        N0 <<= LM0;
                    }
                    let pcache_idx: ::core::ffi::c_int = cindex
                        [((LM0 + 1 as ::core::ffi::c_int) * m.nbEBands + j) as usize]
                        as ::core::ffi::c_int;
                    max_bits = bits[(pcache_idx as usize)
                        + bits[pcache_idx as usize] as usize] as ::core::ffi::c_int
                        + 1 as ::core::ffi::c_int;
                    N_0 = N0;
                    k_0 = 0 as ::core::ffi::c_int;
                    while k_0 < i - LM0 {
                        max_bits <<= 1 as ::core::ffi::c_int;
                        offset = (m.logN[j as usize] as ::core::ffi::c_int
                            + (LM0 + k_0 << BITRES) >> 1 as ::core::ffi::c_int)
                            - QTHETA_OFFSET;
                        num = 459 as celt_int32
                            * ((2 as ::core::ffi::c_int * N_0 - 1 as ::core::ffi::c_int)
                                * offset + max_bits) as celt_int32;
                        den = (((2 as ::core::ffi::c_int * N_0 - 1 as ::core::ffi::c_int)
                            as celt_int32) << 9 as ::core::ffi::c_int)
                            - 459 as celt_int32;
                        qb = (if (num + (den >> 1 as ::core::ffi::c_int)) / den
                            < 57 as celt_int32
                        {
                            (num + (den >> 1 as ::core::ffi::c_int)) / den
                        } else {
                            57 as celt_int32
                        }) as ::core::ffi::c_int;
                        max_bits += qb;
                        N_0 <<= 1 as ::core::ffi::c_int;
                        k_0 += 1;
                    }
                    if C == 2 as ::core::ffi::c_int {
                        max_bits <<= 1 as ::core::ffi::c_int;
                        offset = (m.logN[j as usize] as ::core::ffi::c_int
                            + (i << BITRES) >> 1 as ::core::ffi::c_int)
                            - (if N_0 == 2 as ::core::ffi::c_int {
                                QTHETA_OFFSET_TWOPHASE
                            } else {
                                QTHETA_OFFSET
                            });
                        ndof = 2 as ::core::ffi::c_int * N_0 - 1 as ::core::ffi::c_int
                            - (N_0 == 2 as ::core::ffi::c_int) as ::core::ffi::c_int;
                        num = (if N_0 == 2 as ::core::ffi::c_int {
                            512 as celt_int32
                        } else {
                            487 as celt_int32
                        }) * (max_bits + ndof * offset) as celt_int32;
                        den = ((ndof as celt_int32) << 9 as ::core::ffi::c_int)
                            - (if N_0 == 2 as ::core::ffi::c_int {
                                512 as celt_int32
                            } else {
                                487 as celt_int32
                            });
                        qb = (if (num + (den >> 1 as ::core::ffi::c_int)) / den
                            < (if N_0 == 2 as ::core::ffi::c_int {
                                64 as celt_int32
                            } else {
                                61 as celt_int32
                            })
                        {
                            (num + (den >> 1 as ::core::ffi::c_int)) / den
                        } else if N_0 == 2 as ::core::ffi::c_int {
                            64 as celt_int32
                        } else {
                            61 as celt_int32
                        }) as ::core::ffi::c_int;
                        max_bits += qb;
                    }
                    ndof = C * N_0
                        + (if C == 2 as ::core::ffi::c_int
                            && N_0 > 2 as ::core::ffi::c_int
                        {
                            1 as ::core::ffi::c_int
                        } else {
                            0 as ::core::ffi::c_int
                        });
                    offset = (m.logN[j as usize] as ::core::ffi::c_int
                        + (i << BITRES) >> 1 as ::core::ffi::c_int) - FINE_OFFSET;
                    if N_0 == 2 as ::core::ffi::c_int {
                        offset
                            += (1 as ::core::ffi::c_int) << BITRES
                                >> 2 as ::core::ffi::c_int;
                    }
                    num = (max_bits + ndof * offset) as celt_int32;
                    den = ((ndof - 1 as ::core::ffi::c_int) << BITRES) as celt_int32;
                    qb = (if (num + (den >> 1 as ::core::ffi::c_int)) / den
                        < 8 as celt_int32
                    {
                        (num + (den >> 1 as ::core::ffi::c_int)) / den
                    } else {
                        8 as celt_int32
                    }) as ::core::ffi::c_int;
                    max_bits += C * qb << BITRES;
                }
                max_bits = 4 as ::core::ffi::c_int * max_bits
                    / (C
                        * ((m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                            as ::core::ffi::c_int
                            - m.eBands[j as usize] as ::core::ffi::c_int)
                            << i)) - 64 as ::core::ffi::c_int;
                cap.push(max_bits as ::core::ffi::c_uchar);
                j += 1;
            }
            C += 1;
        }
        i += 1;
    }
    m.cache.index = cindex;
    m.cache.bits = bits;
    m.cache.size = curr;
    m.cache.caps = cap;
}
pub const ALLOC_STEPS: ::core::ffi::c_int = 6 as ::core::ffi::c_int;
#[inline]
fn interp_bits2pulses(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    skip_start: ::core::ffi::c_int,
    bits1: &[::core::ffi::c_int],
    bits2: &[::core::ffi::c_int],
    thresh: &[::core::ffi::c_int],
    cap: &[::core::ffi::c_int],
    mut total: celt_int32,
    _balance: &mut celt_int32,
    skip_rsv: ::core::ffi::c_int,
    intensity: &mut ::core::ffi::c_int,
    mut intensity_rsv: ::core::ffi::c_int,
    dual_stereo: &mut ::core::ffi::c_int,
    mut dual_stereo_rsv: ::core::ffi::c_int,
    bits: &mut [::core::ffi::c_int],
    ebits: &mut [::core::ffi::c_int],
    fine_priority: &mut [::core::ffi::c_int],
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    ec: &mut ec_ctx,
    encode: ::core::ffi::c_int,
    prev: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut psum: celt_int32 = 0;
    let mut lo: ::core::ffi::c_int = 0;
    let mut hi: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let mut logM: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    let mut stereo: ::core::ffi::c_int = 0;
    let mut codedBands: ::core::ffi::c_int = -(1 as ::core::ffi::c_int);
    let mut alloc_floor: ::core::ffi::c_int = 0;
    let mut left: celt_int32 = 0;
    let mut percoeff: celt_int32 = 0;
    let mut done: ::core::ffi::c_int = 0;
    let mut balance: ::core::ffi::c_int = 0;
    alloc_floor = C << BITRES;
    stereo = (C > 1 as ::core::ffi::c_int) as ::core::ffi::c_int;
    logM = LM << BITRES;
    lo = 0 as ::core::ffi::c_int;
    hi = (1 as ::core::ffi::c_int) << ALLOC_STEPS;
    i = 0 as ::core::ffi::c_int;
    while i < ALLOC_STEPS {
        let mut mid: ::core::ffi::c_int = lo + hi >> 1 as ::core::ffi::c_int;
        psum = 0 as ::core::ffi::c_int as celt_int32;
        done = 0 as ::core::ffi::c_int;
        j = end;
        loop {
            let fresh3 = j;
            j = j - 1;
            if !(fresh3 > start) {
                break;
            }
            let mut tmp: ::core::ffi::c_int = bits1[j as usize]
                + (mid * bits2[j as usize] >> ALLOC_STEPS);
            if tmp >= thresh[j as usize] || done != 0 {
                done = 1 as ::core::ffi::c_int;
                psum = (psum as ::core::ffi::c_int
                    + if tmp < cap[j as usize] {
                        tmp
                    } else {
                        cap[j as usize]
                    }) as celt_int32;
            } else if tmp >= alloc_floor {
                psum = (psum as ::core::ffi::c_int + alloc_floor) as celt_int32;
            }
        }
        if psum > total {
            hi = mid;
        } else {
            lo = mid;
        }
        i += 1;
    }
    psum = 0 as ::core::ffi::c_int as celt_int32;
    done = 0 as ::core::ffi::c_int;
    j = end;
    loop {
        let fresh4 = j;
        j = j - 1;
        if !(fresh4 > start) {
            break;
        }
        let mut tmp_0: ::core::ffi::c_int = bits1[j as usize]
            + (lo * bits2[j as usize] >> ALLOC_STEPS);
        if tmp_0 < thresh[j as usize] && done == 0 {
            if tmp_0 >= alloc_floor {
                tmp_0 = alloc_floor;
            } else {
                tmp_0 = 0 as ::core::ffi::c_int;
            }
        } else {
            done = 1 as ::core::ffi::c_int;
        }
        tmp_0 = if tmp_0 < cap[j as usize] {
            tmp_0
        } else {
            cap[j as usize]
        };
        bits[j as usize] = tmp_0;
        psum = (psum as ::core::ffi::c_int + tmp_0) as celt_int32;
    }
    codedBands = end;
    loop {
        let mut band_width: ::core::ffi::c_int = 0;
        let mut band_bits: ::core::ffi::c_int = 0;
        let mut rem: ::core::ffi::c_int = 0;
        j = codedBands - 1 as ::core::ffi::c_int;
        if j <= skip_start {
            total = (total as ::core::ffi::c_int + skip_rsv) as celt_int32;
            break;
        } else {
            left = total - psum;
            percoeff = left
                / (m.eBands[codedBands as usize] as celt_int32
                    - m.eBands[start as usize] as celt_int32);
            left = (left as ::core::ffi::c_int
                - ((m.eBands[codedBands as usize] as celt_int32
                    - m.eBands[start as usize] as celt_int32) * percoeff)
                    as ::core::ffi::c_int) as celt_int32;
            rem = (if left
                - (m.eBands[j as usize] as celt_int32
                    - m.eBands[start as usize] as celt_int32)
                > 0 as celt_int32
            {
                left
                    - (m.eBands[j as usize] as celt_int32
                        - m.eBands[start as usize] as celt_int32)
            } else {
                0 as celt_int32
            }) as ::core::ffi::c_int;
            band_width = m.eBands[codedBands as usize] as ::core::ffi::c_int
                - m.eBands[j as usize] as ::core::ffi::c_int;
            band_bits = (bits[j as usize] as celt_int32
                + percoeff * band_width as celt_int32 + rem as celt_int32)
                as ::core::ffi::c_int;
            if band_bits
                >= (if thresh[j as usize]
                    > alloc_floor
                        + ((1 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int)
                {
                    thresh[j as usize]
                } else {
                    alloc_floor + ((1 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int)
                })
            {
                if encode != 0 {
                    if band_bits
                        > (if j < prev {
                            7 as ::core::ffi::c_int
                        } else {
                            9 as ::core::ffi::c_int
                        }) * band_width << LM << BITRES >> 4 as ::core::ffi::c_int
                    {
                        ec_enc_bit_logp(
                            ec,
                            1 as ::core::ffi::c_int,
                            1 as ::core::ffi::c_uint,
                        );
                        break;
                    } else {
                        ec_enc_bit_logp(
                            ec,
                            0 as ::core::ffi::c_int,
                            1 as ::core::ffi::c_uint,
                        );
                    }
                } else if ec_dec_bit_logp(ec, 1 as ::core::ffi::c_uint)
                    != 0
                {
                    break;
                }
                psum = (psum as ::core::ffi::c_int
                    + ((1 as ::core::ffi::c_int) << BITRES)) as celt_int32;
                band_bits -= (1 as ::core::ffi::c_int) << BITRES;
            }
            psum = (psum as ::core::ffi::c_int
                - (bits[j as usize] + intensity_rsv)) as celt_int32;
            if intensity_rsv > 0 as ::core::ffi::c_int {
                intensity_rsv = LOG2_FRAC_TABLE[(j - start) as usize]
                    as ::core::ffi::c_int;
            }
            psum = (psum as ::core::ffi::c_int + intensity_rsv) as celt_int32;
            if band_bits >= alloc_floor {
                psum = (psum as ::core::ffi::c_int + alloc_floor) as celt_int32;
                bits[j as usize] = alloc_floor;
            } else {
                bits[j as usize] = 0 as ::core::ffi::c_int;
            }
            codedBands -= 1;
        }
    }
    if intensity_rsv > 0 as ::core::ffi::c_int {
        if encode != 0 {
            *intensity = if *intensity < codedBands { *intensity } else { codedBands };
            ec_enc_uint(
                ec,
                (*intensity - start) as celt_uint32,
                (codedBands + 1 as ::core::ffi::c_int - start) as celt_uint32,
            );
        } else {
            *intensity = (start as celt_uint32)
                .wrapping_add(
                    ec_dec_uint(
                        ec,
                        (codedBands + 1 as ::core::ffi::c_int - start) as celt_uint32,
                    ),
                ) as ::core::ffi::c_int;
        }
    } else {
        *intensity = 0 as ::core::ffi::c_int;
    }
    if *intensity <= start {
        total = (total as ::core::ffi::c_int + dual_stereo_rsv) as celt_int32;
        dual_stereo_rsv = 0 as ::core::ffi::c_int;
    }
    if dual_stereo_rsv > 0 as ::core::ffi::c_int {
        if encode != 0 {
            ec_enc_bit_logp(ec, *dual_stereo, 1 as ::core::ffi::c_uint);
        } else {
            *dual_stereo = ec_dec_bit_logp(ec, 1 as ::core::ffi::c_uint);
        }
    } else {
        *dual_stereo = 0 as ::core::ffi::c_int;
    }
    left = total - psum;
    percoeff = left
        / (m.eBands[codedBands as usize] as celt_int32
            - m.eBands[start as usize] as celt_int32);
    left = (left as ::core::ffi::c_int
        - ((m.eBands[codedBands as usize] as celt_int32
            - m.eBands[start as usize] as celt_int32) * percoeff)
            as ::core::ffi::c_int) as celt_int32;
    j = start;
    while j < codedBands {
        bits[j as usize]
            += percoeff as ::core::ffi::c_int
                * (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int
                    - m.eBands[j as usize] as ::core::ffi::c_int);
        j += 1;
    }
    j = start;
    while j < codedBands {
        let mut tmp_1: ::core::ffi::c_int = (if left
            < m.eBands[(j + 1 as ::core::ffi::c_int) as usize] as celt_int32
                - m.eBands[j as usize] as celt_int32
        {
            left
        } else {
            m.eBands[(j + 1 as ::core::ffi::c_int) as usize] as celt_int32
                - m.eBands[j as usize] as celt_int32
        }) as ::core::ffi::c_int;
        bits[j as usize] += tmp_1;
        left = (left as ::core::ffi::c_int - tmp_1) as celt_int32;
        j += 1;
    }
    balance = 0 as ::core::ffi::c_int;
    j = start;
    while j < codedBands {
        let mut N0: ::core::ffi::c_int = 0;
        let mut N: ::core::ffi::c_int = 0;
        let mut den: ::core::ffi::c_int = 0;
        let mut offset: ::core::ffi::c_int = 0;
        let mut NClogN: ::core::ffi::c_int = 0;
        let mut excess: ::core::ffi::c_int = 0;
        N0 = m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int
            - m.eBands[j as usize] as ::core::ffi::c_int;
        N = N0 << LM;
        bits[j as usize] += balance;
        if N > 1 as ::core::ffi::c_int {
            excess = if bits[j as usize] - cap[j as usize]
                > 0 as ::core::ffi::c_int
            {
                bits[j as usize] - cap[j as usize]
            } else {
                0 as ::core::ffi::c_int
            };
            bits[j as usize] -= excess;
            den = C * N
                + (if C == 2 as ::core::ffi::c_int && N > 2 as ::core::ffi::c_int
                    && *dual_stereo == 0 && j < *intensity
                {
                    1 as ::core::ffi::c_int
                } else {
                    0 as ::core::ffi::c_int
                });
            NClogN = den * (m.logN[j as usize] as ::core::ffi::c_int + logM);
            offset = (NClogN >> 1 as ::core::ffi::c_int) - den * FINE_OFFSET;
            if N == 2 as ::core::ffi::c_int {
                offset += den << BITRES >> 2 as ::core::ffi::c_int;
            }
            if bits[j as usize] + offset
                < (den * 2 as ::core::ffi::c_int) << BITRES
            {
                offset += NClogN >> 2 as ::core::ffi::c_int;
            } else if bits[j as usize] + offset
                < (den * 3 as ::core::ffi::c_int) << BITRES
            {
                offset += NClogN >> 3 as ::core::ffi::c_int;
            }
            ebits[j as usize] = if 0 as ::core::ffi::c_int
                > (bits[j as usize] + offset
                    + (den << 3 as ::core::ffi::c_int - 1 as ::core::ffi::c_int))
                    / (den << 3 as ::core::ffi::c_int)
            {
                0 as ::core::ffi::c_int
            } else {
                (bits[j as usize] + offset
                    + (den << 3 as ::core::ffi::c_int - 1 as ::core::ffi::c_int))
                    / (den << 3 as ::core::ffi::c_int)
            };
            if C * ebits[j as usize] > bits[j as usize] >> BITRES {
                ebits[j as usize] = bits[j as usize] >> stereo >> BITRES;
            }
            ebits[j as usize] = if ebits[j as usize]
                < 8 as ::core::ffi::c_int
            {
                ebits[j as usize]
            } else {
                8 as ::core::ffi::c_int
            };
            fine_priority[j as usize] = (ebits[j as usize]
                * (den << BITRES) >= bits[j as usize] + offset)
                as ::core::ffi::c_int;
            bits[j as usize] -= C * ebits[j as usize] << BITRES;
        } else {
            excess = if 0 as ::core::ffi::c_int
                > bits[j as usize] - (C << 3 as ::core::ffi::c_int)
            {
                0 as ::core::ffi::c_int
            } else {
                bits[j as usize] - (C << 3 as ::core::ffi::c_int)
            };
            bits[j as usize] -= excess;
            ebits[j as usize] = 0 as ::core::ffi::c_int;
            fine_priority[j as usize] = 1 as ::core::ffi::c_int;
        }
        if excess > 0 as ::core::ffi::c_int {
            let mut extra_fine: ::core::ffi::c_int = 0;
            let mut extra_bits: ::core::ffi::c_int = 0;
            extra_fine = if (excess >> stereo + 3 as ::core::ffi::c_int)
                < 8 as ::core::ffi::c_int - ebits[j as usize]
            {
                excess >> stereo + 3 as ::core::ffi::c_int
            } else {
                8 as ::core::ffi::c_int - ebits[j as usize]
            };
            ebits[j as usize] += extra_fine;
            extra_bits = extra_fine * C << BITRES;
            fine_priority[j as usize] = (extra_bits >= excess - balance)
                as ::core::ffi::c_int;
            excess -= extra_bits;
        }
        balance = excess;
        j += 1;
    }
    *_balance = balance as celt_int32;
    while j < end {
        ebits[j as usize] = bits[j as usize] >> stereo >> BITRES;
        bits[j as usize] = 0 as ::core::ffi::c_int;
        fine_priority[j as usize] = (ebits[j as usize]
            < 1 as ::core::ffi::c_int) as ::core::ffi::c_int;
        j += 1;
    }
    return codedBands;
}
pub fn compute_allocation(
    mut m: &CELTMode,
    mut start: i32,
    mut end: i32,
    mut offsets: &[i32],
    mut cap: &[i32],
    mut alloc_trim: i32,
    mut intensity: &mut i32,
    mut dual_stereo: &mut i32,
    mut total: celt_int32,
    mut balance: &mut celt_int32,
    mut pulses: &mut [i32],
    mut ebits: &mut [i32],
    mut fine_priority: &mut [i32],
    mut _C: i32,
    mut LM: i32,
    mut ec: &mut ec_ctx,
    mut encode: i32,
    mut prev: i32,
) -> i32 {
    let mut lo: ::core::ffi::c_int = 0;
    let mut hi: ::core::ffi::c_int = 0;
    let mut len: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    let mut codedBands: ::core::ffi::c_int = 0;
    let mut skip_start: ::core::ffi::c_int = 0;
    let mut skip_rsv: ::core::ffi::c_int = 0;
    let mut intensity_rsv: ::core::ffi::c_int = 0;
    let mut dual_stereo_rsv: ::core::ffi::c_int = 0;
    total = if total > 0 as celt_int32 { total } else { 0 as celt_int32 };
    len = m.nbEBands;
    skip_start = start;
    skip_rsv = if total >= (1 as celt_int32) << BITRES {
        (1 as ::core::ffi::c_int) << BITRES
    } else {
        0 as ::core::ffi::c_int
    };
    total = (total as ::core::ffi::c_int - skip_rsv) as celt_int32;
    dual_stereo_rsv = 0 as ::core::ffi::c_int;
    intensity_rsv = dual_stereo_rsv;
    if C == 2 as ::core::ffi::c_int {
        intensity_rsv = LOG2_FRAC_TABLE[(end - start) as usize] as ::core::ffi::c_int;
        if intensity_rsv as celt_int32 > total {
            intensity_rsv = 0 as ::core::ffi::c_int;
        } else {
            total = (total as ::core::ffi::c_int - intensity_rsv) as celt_int32;
            dual_stereo_rsv = if total >= (1 as celt_int32) << BITRES {
                (1 as ::core::ffi::c_int) << BITRES
            } else {
                0 as ::core::ffi::c_int
            };
            total = (total as ::core::ffi::c_int - dual_stereo_rsv) as celt_int32;
        }
    }
    let vla = len as usize;
    let mut bits1: Vec<::core::ffi::c_int> = ::std::vec::from_elem(0, vla);
    let vla_0 = len as usize;
    let mut bits2: Vec<::core::ffi::c_int> = ::std::vec::from_elem(0, vla_0);
    let vla_1 = len as usize;
    let mut thresh: Vec<::core::ffi::c_int> = ::std::vec::from_elem(0, vla_1);
    let vla_2 = len as usize;
    let mut trim_offset: Vec<::core::ffi::c_int> = ::std::vec::from_elem(0, vla_2);
    j = start;
    while j < end {
        thresh[j as usize] = if C << 3 as ::core::ffi::c_int
            > 3 as ::core::ffi::c_int
                * (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int
                    - m.eBands[j as usize] as ::core::ffi::c_int) << LM
                << 3 as ::core::ffi::c_int >> 4 as ::core::ffi::c_int
        {
            C << 3 as ::core::ffi::c_int
        } else {
            3 as ::core::ffi::c_int
                * (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                    as ::core::ffi::c_int
                    - m.eBands[j as usize] as ::core::ffi::c_int) << LM
                << 3 as ::core::ffi::c_int >> 4 as ::core::ffi::c_int
        };
        trim_offset[j as usize] = C
            * (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int
                - m.eBands[j as usize] as ::core::ffi::c_int)
            * (alloc_trim - 5 as ::core::ffi::c_int - LM)
            * (end - j - 1 as ::core::ffi::c_int) << LM + BITRES
            >> 6 as ::core::ffi::c_int;
        if (m.eBands[(j + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int
            - m.eBands[j as usize] as ::core::ffi::c_int) << LM
            == 1 as ::core::ffi::c_int
        {
            trim_offset[j as usize] -= C << BITRES;
        }
        j += 1;
    }
    lo = 1 as ::core::ffi::c_int;
    hi = m.nbAllocVectors - 1 as ::core::ffi::c_int;
    loop {
        let mut done: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let mut psum: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let mut mid: ::core::ffi::c_int = lo + hi >> 1 as ::core::ffi::c_int;
        j = end;
        loop {
            let fresh1 = j;
            j = j - 1;
            if !(fresh1 > start) {
                break;
            }
            let mut bitsj: ::core::ffi::c_int = 0;
            let mut N: ::core::ffi::c_int = m
                .eBands[(j + 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
                - m.eBands[j as usize] as ::core::ffi::c_int;
            bitsj = (C * N
                * m.allocVectors[(mid * len + j) as usize]
                    as ::core::ffi::c_int) << LM >> 2 as ::core::ffi::c_int;
            if bitsj > 0 as ::core::ffi::c_int {
                bitsj = if 0 as ::core::ffi::c_int
                    > bitsj + trim_offset[j as usize]
                {
                    0 as ::core::ffi::c_int
                } else {
                    bitsj + trim_offset[j as usize]
                };
            }
            bitsj += offsets[j as usize];
            if bitsj >= thresh[j as usize] || done != 0 {
                done = 1 as ::core::ffi::c_int;
                psum
                    += if bitsj < cap[j as usize] {
                        bitsj
                    } else {
                        cap[j as usize]
                    };
            } else if bitsj >= C << BITRES {
                psum += C << BITRES;
            }
        }
        if psum as celt_int32 > total {
            hi = mid - 1 as ::core::ffi::c_int;
        } else {
            lo = mid + 1 as ::core::ffi::c_int;
        }
        if !(lo <= hi) {
            break;
        }
    }
    let fresh2 = lo;
    lo = lo - 1;
    hi = fresh2;
    j = start;
    while j < end {
        let mut bits1j: ::core::ffi::c_int = 0;
        let mut bits2j: ::core::ffi::c_int = 0;
        let mut N_0: ::core::ffi::c_int = m
            .eBands[(j + 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
            - m.eBands[j as usize] as ::core::ffi::c_int;
        bits1j = (C * N_0
            * m.allocVectors[(lo * len + j) as usize] as ::core::ffi::c_int)
            << LM >> 2 as ::core::ffi::c_int;
        bits2j = if hi >= m.nbAllocVectors {
            cap[j as usize]
        } else {
            (C * N_0
                * m.allocVectors[(hi * len + j) as usize]
                    as ::core::ffi::c_int) << LM >> 2 as ::core::ffi::c_int
        };
        if bits1j > 0 as ::core::ffi::c_int {
            bits1j = if 0 as ::core::ffi::c_int
                > bits1j + trim_offset[j as usize]
            {
                0 as ::core::ffi::c_int
            } else {
                bits1j + trim_offset[j as usize]
            };
        }
        if bits2j > 0 as ::core::ffi::c_int {
            bits2j = if 0 as ::core::ffi::c_int
                > bits2j + trim_offset[j as usize]
            {
                0 as ::core::ffi::c_int
            } else {
                bits2j + trim_offset[j as usize]
            };
        }
        if lo > 0 as ::core::ffi::c_int {
            bits1j += offsets[j as usize];
        }
        bits2j += offsets[j as usize];
        if offsets[j as usize] > 0 as ::core::ffi::c_int {
            skip_start = j;
        }
        bits2j = if 0 as ::core::ffi::c_int > bits2j - bits1j {
            0 as ::core::ffi::c_int
        } else {
            bits2j - bits1j
        };
        bits1[j as usize] = bits1j;
        bits2[j as usize] = bits2j;
        j += 1;
    }
    codedBands = interp_bits2pulses(
        m,
        start,
        end,
        skip_start,
        &bits1,
        &bits2,
        &thresh,
        cap,
        total,
        balance,
        skip_rsv,
        intensity,
        intensity_rsv,
        dual_stereo,
        dual_stereo_rsv,
        pulses,
        ebits,
        fine_priority,
        C,
        LM,
        ec,
        encode,
        prev,
    );
    return codedBands;
}
pub const MAX_PSEUDO: ::core::ffi::c_int = 40 as ::core::ffi::c_int;
pub const MAX_FINE_BITS: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
pub const FINE_OFFSET: ::core::ffi::c_int = 21 as ::core::ffi::c_int;
pub const QTHETA_OFFSET: ::core::ffi::c_int = 4 as ::core::ffi::c_int;
pub const QTHETA_OFFSET_TWOPHASE: ::core::ffi::c_int = 16 as ::core::ffi::c_int;
#[inline]
fn get_pulses(mut i: ::core::ffi::c_int) -> ::core::ffi::c_int {
    return if i < 8 as ::core::ffi::c_int {
        i
    } else {
        8 as ::core::ffi::c_int + (i & 7 as ::core::ffi::c_int)
            << (i >> 3 as ::core::ffi::c_int) - 1 as ::core::ffi::c_int
    };
}
