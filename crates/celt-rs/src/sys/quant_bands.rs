// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::entcode::{ec_tell_frac};
use crate::sys::entenc::{ec_enc_bit_logp, ec_enc_icdf, ec_enc_bits};
use crate::sys::entdec::{ec_dec_bit_logp, ec_dec_icdf, ec_dec_bits};
use crate::sys::laplace::{ec_laplace_encode, ec_laplace_decode};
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
pub type celt_word32 = ::core::ffi::c_float;
pub type celt_ener = ::core::ffi::c_float;
pub type size_t = usize;
pub type ec_window = celt_uint32;
pub type ec_enc = ec_ctx;
pub type ec_dec = ec_ctx;
#[inline]
fn ec_range_bytes(_this: &ec_ctx) -> celt_uint32 {
    return _this.offs;
}
#[inline]
fn ec_tell(_this: &ec_ctx) -> ::core::ffi::c_int {
    return _this.nbits_total - (EC_CLZ0 - _this.rng.leading_zeros() as i32);
}
static eMeans: [celt_word16; 25] = [
    6.437500f32,
    6.250000f32,
    5.750000f32,
    5.312500f32,
    5.062500f32,
    4.812500f32,
    4.500000f32,
    4.375000f32,
    4.875000f32,
    4.687500f32,
    4.562500f32,
    4.437500f32,
    4.875000f32,
    4.625000f32,
    4.312500f32,
    4.500000f32,
    4.375000f32,
    4.625000f32,
    4.750000f32,
    4.437500f32,
    3.750000f32,
    3.750000f32,
    3.750000f32,
    3.750000f32,
    3.750000f32,
];
static pred_coef: [celt_word16; 4] = [
    (29440 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (26112 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (21248 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (16384 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
];
static beta_coef: [celt_word16; 4] = [
    (30147 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (22282 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (12124 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
    (6554 as ::core::ffi::c_int as ::core::ffi::c_double / 32768.0f64) as celt_word16,
];
static beta_intra: celt_word16 = (4915 as ::core::ffi::c_int as ::core::ffi::c_double
    / 32768.0f64) as celt_word16;
static e_prob_model: [[[::core::ffi::c_uchar; 42]; 2]; 4] = [
    [
        [
            72 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            127 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            65 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            129 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            65 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            64 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            62 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            64 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            64 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            128 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            78 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            79 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            78 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            90 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            79 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            116 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            41 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            115 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            114 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            26 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            26 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            145 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            17 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            161 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            12 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            176 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            177 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            11 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
        [
            24 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            179 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            48 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            138 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            54 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            135 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            54 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            53 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            134 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            56 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            133 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            55 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            55 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            61 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            114 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            70 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            96 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            75 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            87 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            89 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            91 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            67 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            100 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            59 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            108 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            50 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            120 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            122 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            37 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            97 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            43 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            78 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            50 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
    ],
    [
        [
            83 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            78 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            84 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            81 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            75 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            86 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            87 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            71 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            90 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            73 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            93 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            93 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            109 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            114 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            36 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            117 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            34 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            117 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            34 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            143 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            17 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            145 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            18 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            146 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            19 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            162 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            12 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            165 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            178 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            7 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            189 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            6 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            190 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            177 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            9 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
        [
            23 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            178 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            54 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            115 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            63 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            102 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            98 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            69 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            99 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            89 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            71 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            91 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            73 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            91 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            78 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            89 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            86 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            80 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            93 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            64 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            102 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            59 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            103 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            60 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            104 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            60 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            117 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            52 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            123 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            44 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            138 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            35 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            133 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            31 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            97 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            38 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            77 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            45 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
    ],
    [
        [
            61 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            90 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            93 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            60 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            105 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            42 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            107 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            41 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            110 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            45 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            116 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            38 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            113 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            38 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            112 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            38 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            124 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            26 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            27 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            136 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            19 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            140 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            20 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            155 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            14 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            159 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            16 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            158 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            18 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            170 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            13 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            177 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            187 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            192 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            6 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            175 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            9 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            159 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
        [
            21 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            178 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            59 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            110 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            71 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            86 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            75 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            85 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            84 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            83 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            91 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            73 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            87 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            72 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            75 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            98 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            72 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            105 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            58 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            107 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            54 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            115 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            52 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            114 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            55 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            112 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            56 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            129 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            51 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            132 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            150 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            140 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            29 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            98 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            35 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            77 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            42 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
    ],
    [
        [
            42 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            121 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            96 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            66 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            108 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            43 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            111 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            117 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            44 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            123 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            32 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            120 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            36 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            119 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            127 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            134 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            34 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            139 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            21 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            147 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            23 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            152 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            20 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            158 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            25 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            154 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            26 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            166 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            21 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            173 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            16 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            184 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            13 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            184 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            150 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            13 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            139 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            15 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
        [
            22 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            178 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            63 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            114 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            74 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            82 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            84 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            83 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            92 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            82 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            103 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            62 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            96 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            72 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            96 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            67 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            101 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            73 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            107 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            72 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            113 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            55 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            118 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            52 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            125 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            52 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            118 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            52 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            117 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            55 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            135 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            49 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            137 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            39 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            157 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            32 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            145 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            29 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            97 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            33 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            77 as ::core::ffi::c_int as ::core::ffi::c_uchar,
            40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
        ],
    ],
];
static small_energy_icdf: [::core::ffi::c_uchar; 3] = [
    2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    1 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
fn loss_distortion(
    eBands: &[celt_word16],
    oldEBands: &[celt_word16],
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    len: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
) -> celt_word32 {
    let mut c: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut dist: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    c = 0 as ::core::ffi::c_int;
    loop {
        i = start;
        while i < end {
            let d: celt_word16 = eBands[(i + c * len) as usize]
                - oldEBands[(i + c * len) as usize];
            dist = dist + d * d;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    return if (200 as ::core::ffi::c_int as celt_word32) < dist {
        200 as ::core::ffi::c_int as celt_word32
    } else {
        dist
    };
}
fn quant_coarse_energy_impl(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    eBands: &[celt_word16],
    oldEBands: &mut [celt_word16],
    budget: celt_int32,
    mut tell: celt_int32,
    prob_model: &[::core::ffi::c_uchar],
    error: &mut [celt_word16],
    enc: &mut ec_enc,
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    intra: ::core::ffi::c_int,
    max_decay: celt_word16,
) -> ::core::ffi::c_int {
    let C: ::core::ffi::c_int = _C;
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut badness: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut prev: [celt_word32; 2] = [
        0 as ::core::ffi::c_int as celt_word32,
        0 as ::core::ffi::c_int as celt_word32,
    ];
    let mut coef: celt_word16 = 0.;
    let mut beta: celt_word16 = 0.;
    if tell + 3 as celt_int32 <= budget {
        ec_enc_bit_logp(enc, intra, 3 as ::core::ffi::c_uint);
    }
    if intra != 0 {
        coef = 0 as ::core::ffi::c_int as celt_word16;
        beta = beta_intra;
    } else {
        beta = beta_coef[LM as usize];
        coef = pred_coef[LM as usize];
    }
    i = start;
    while i < end {
        c = 0 as ::core::ffi::c_int;
        loop {
            let mut bits_left: ::core::ffi::c_int = 0;
            let mut qi: ::core::ffi::c_int = 0;
            let mut qi0: ::core::ffi::c_int = 0;
            let mut q: celt_word32 = 0.;
            let mut f: celt_word32 = 0.;
            let mut tmp: celt_word32 = 0.;
            let mut oldE: celt_word16 = 0.;
            let mut decay_bound: celt_word16 = 0.;
            let idx = (i + c * m.nbEBands) as usize;
            let x: celt_word16 = eBands[idx];
            oldE = (if -9.0f32 > oldEBands[idx] {
                -9.0f32
            } else {
                oldEBands[idx] as ::core::ffi::c_float
            }) as celt_word16;
            f = x as celt_word32 - coef as celt_word32 * oldE as celt_word32
                - prev[c as usize];
            qi = crate::sys::rt::floor((0.5f32 + f) as ::core::ffi::c_double) as ::core::ffi::c_int;
            decay_bound = (if -28.0f32 > oldEBands[idx] {
                -28.0f32
            } else {
                oldEBands[idx]
            }) - max_decay;
            if qi < 0 as ::core::ffi::c_int && x < decay_bound {
                qi += (decay_bound - x) as ::core::ffi::c_int;
                if qi > 0 as ::core::ffi::c_int {
                    qi = 0 as ::core::ffi::c_int;
                }
            }
            qi0 = qi;
            tell = ec_tell(&*enc) as celt_int32;
            bits_left = (budget - tell
                - 3 as celt_int32 * C as celt_int32
                    * (end as celt_int32 - i as celt_int32)) as ::core::ffi::c_int;
            if i != start && bits_left < 30 as ::core::ffi::c_int {
                if bits_left < 24 as ::core::ffi::c_int {
                    qi = if (1 as ::core::ffi::c_int) < qi {
                        1 as ::core::ffi::c_int
                    } else {
                        qi
                    };
                }
                if bits_left < 16 as ::core::ffi::c_int {
                    qi = if -(1 as ::core::ffi::c_int) > qi {
                        -(1 as ::core::ffi::c_int)
                    } else {
                        qi
                    };
                }
            }
            if budget - tell >= 15 as celt_int32 {
                let mut pi: ::core::ffi::c_int = 0;
                pi = 2 as ::core::ffi::c_int
                    * (if i < 20 as ::core::ffi::c_int {
                        i
                    } else {
                        20 as ::core::ffi::c_int
                    });
                ec_laplace_encode(
                    enc,
                    &mut qi,
                    (prob_model[pi as usize] as ::core::ffi::c_int)
                        << 7 as ::core::ffi::c_int,
                    (prob_model[(pi + 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_int) << 6 as ::core::ffi::c_int,
                );
            } else if budget - tell >= 2 as celt_int32 {
                qi = if -(1 as ::core::ffi::c_int)
                    > (if qi < 1 as ::core::ffi::c_int {
                        qi
                    } else {
                        1 as ::core::ffi::c_int
                    })
                {
                    -(1 as ::core::ffi::c_int)
                } else if qi < 1 as ::core::ffi::c_int {
                    qi
                } else {
                    1 as ::core::ffi::c_int
                };
                ec_enc_icdf(
                    enc,
                    2 as ::core::ffi::c_int * qi
                        ^ -((qi < 0 as ::core::ffi::c_int) as ::core::ffi::c_int),
                    &small_energy_icdf,
                    2 as ::core::ffi::c_uint,
                );
            } else if budget - tell >= 1 as celt_int32 {
                qi = if (0 as ::core::ffi::c_int) < qi {
                    0 as ::core::ffi::c_int
                } else {
                    qi
                };
                ec_enc_bit_logp(enc, -qi, 1 as ::core::ffi::c_uint);
            } else {
                qi = -(1 as ::core::ffi::c_int);
            }
            error[idx] = (f - qi as celt_word32) as celt_word16;
            badness += crate::sys::rt::abs(qi0 - qi);
            q = qi as celt_word32;
            tmp = coef * oldE + prev[c as usize] + q;
            oldEBands[idx] = tmp as celt_word16;
            prev[c as usize] = prev[c as usize] + q - beta * q;
            c += 1;
            if !(c < C) {
                break;
            }
        }
        i += 1;
    }
    return badness;
}
pub fn quant_coarse_energy(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    effEnd: ::core::ffi::c_int,
    eBands: &[celt_word16],
    oldEBands: &mut [celt_word16],
    budget: celt_uint32,
    error: &mut [celt_word16],
    enc: &mut ec_enc,
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    nbAvailableBytes: ::core::ffi::c_int,
    force_intra: ::core::ffi::c_int,
    delayedIntra: &mut celt_word32,
    mut two_pass: ::core::ffi::c_int,
    loss_rate: ::core::ffi::c_int,
) {
    let C: ::core::ffi::c_int = _C;
    let mut intra: ::core::ffi::c_int = 0;
    let mut max_decay: celt_word16 = 0.;
    let mut tell: celt_uint32 = 0;
    let mut badness1: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut intra_bias: celt_int32 = 0;
    let mut new_distortion: celt_word32 = 0.;
    intra = (force_intra != 0
        || two_pass == 0
            && *delayedIntra
                > (2 as ::core::ffi::c_int * C * (end - start)) as celt_word32
            && nbAvailableBytes > (end - start) * C) as ::core::ffi::c_int;
    intra_bias = (budget as celt_word32 * *delayedIntra * loss_rate as celt_word32
        / (C * 512 as ::core::ffi::c_int) as celt_word32) as celt_int32;
    new_distortion = loss_distortion(eBands, oldEBands, start, effEnd, m.nbEBands, C);
    tell = ec_tell(&*enc) as celt_uint32;
    if tell.wrapping_add(3 as celt_uint32) > budget {
        intra = 0 as ::core::ffi::c_int;
        two_pass = intra;
    }
    max_decay = (if 16.0f32 < 0.125f32 * nbAvailableBytes as ::core::ffi::c_float {
        16.0f32
    } else {
        0.125f32 * nbAvailableBytes as ::core::ffi::c_float
    }) as celt_word16;
    let enc_start_state: ec_enc = enc.clone();
    let vla = (C * m.nbEBands) as usize;
    let mut oldEBands_intra: Vec<celt_word16> = ::std::vec::from_elem(0., vla);
    let mut error_intra: Vec<celt_word16> = ::std::vec::from_elem(0., vla);
    oldEBands_intra.copy_from_slice(&oldEBands[..vla]);
    if two_pass != 0 || intra != 0 {
        badness1 = quant_coarse_energy_impl(
            m,
            start,
            end,
            eBands,
            &mut oldEBands_intra[..],
            budget as celt_int32,
            tell as celt_int32,
            &e_prob_model[LM as usize][1],
            &mut error_intra[..],
            enc,
            C,
            LM,
            1 as ::core::ffi::c_int,
            max_decay,
        );
    }
    if intra == 0 {
        let mut tell_intra: ::core::ffi::c_int = 0;
        let mut nstart_bytes: celt_uint32 = 0;
        let mut nintra_bytes: celt_uint32 = 0;
        let badness2: ::core::ffi::c_int;
        tell_intra = ec_tell_frac(&*enc) as ::core::ffi::c_int;
        let enc_intra_state: ec_enc = enc.clone();
        nstart_bytes = ec_range_bytes(&enc_start_state);
        nintra_bytes = ec_range_bytes(&enc_intra_state);
        let vla_1 = nintra_bytes.wrapping_sub(nstart_bytes) as usize;
        let nstart = nstart_bytes as usize;
        let nintra = nintra_bytes as usize;
        let mut intra_bits: Vec<::core::ffi::c_uchar> = ::std::vec::from_elem(0, vla_1);
        intra_bits.copy_from_slice(&enc_intra_state.buf[nstart..nintra]);
        *enc = enc_start_state.clone();
        badness2 = quant_coarse_energy_impl(
            m,
            start,
            end,
            eBands,
            oldEBands,
            budget as celt_int32,
            tell as celt_int32,
            &e_prob_model[LM as usize][intra as usize],
            error,
            enc,
            C,
            LM,
            0 as ::core::ffi::c_int,
            max_decay,
        );
        if two_pass != 0
            && (badness1 < badness2
                || badness1 == badness2
                    && ec_tell_frac(&*enc)
                        .wrapping_add(intra_bias as celt_uint32)
                        > tell_intra as celt_uint32)
        {
            *enc = enc_intra_state.clone();
            enc.buf[nstart..nintra].copy_from_slice(&intra_bits);
            oldEBands[..vla].copy_from_slice(&oldEBands_intra);
            error[..vla].copy_from_slice(&error_intra);
            intra = 1 as ::core::ffi::c_int;
        }
    } else {
        oldEBands[..vla].copy_from_slice(&oldEBands_intra);
        error[..vla].copy_from_slice(&error_intra);
    }
    if intra != 0 {
        *delayedIntra = new_distortion;
    } else {
        *delayedIntra = pred_coef[LM as usize] * pred_coef[LM as usize] * *delayedIntra
            + new_distortion;
    };
}
pub fn quant_fine_energy(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    oldEBands: &mut [celt_word16],
    error: &mut [celt_word16],
    fine_quant: &[::core::ffi::c_int],
    enc: &mut ec_enc,
    _C: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    i = start;
    while i < end {
        let frac: celt_int16 = ((1 as ::core::ffi::c_int)
            << fine_quant[i as usize]) as celt_int16;
        if !(fine_quant[i as usize] <= 0 as ::core::ffi::c_int) {
            c = 0 as ::core::ffi::c_int;
            loop {
                let mut q2: ::core::ffi::c_int = 0;
                let mut offset: celt_word16 = 0.;
                let idx = (i + c * m.nbEBands) as usize;
                q2 = crate::sys::rt::floor(
                    ((error[idx] as ::core::ffi::c_float + 0.5f32)
                        * frac as ::core::ffi::c_int as ::core::ffi::c_float)
                        as ::core::ffi::c_double,
                ) as ::core::ffi::c_int;
                if q2 > frac as ::core::ffi::c_int - 1 as ::core::ffi::c_int {
                    q2 = frac as ::core::ffi::c_int - 1 as ::core::ffi::c_int;
                }
                if q2 < 0 as ::core::ffi::c_int {
                    q2 = 0 as ::core::ffi::c_int;
                }
                ec_enc_bits(
                    enc,
                    q2 as celt_uint32,
                    fine_quant[i as usize] as ::core::ffi::c_uint,
                );
                offset = ((q2 as ::core::ffi::c_float + 0.5f32)
                    * ((1 as ::core::ffi::c_int)
                        << 14 as ::core::ffi::c_int - fine_quant[i as usize])
                        as ::core::ffi::c_float
                    * (1.0f32 / 16384 as ::core::ffi::c_int as ::core::ffi::c_float)
                    - 0.5f32) as celt_word16;
                oldEBands[idx] += offset;
                error[idx] -= offset;
                c += 1;
                if !(c < C) {
                    break;
                }
            }
        }
        i += 1;
    }
}
pub fn quant_energy_finalise(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    oldEBands: &mut [celt_word16],
    error: &mut [celt_word16],
    fine_quant: &[::core::ffi::c_int],
    fine_priority: &[::core::ffi::c_int],
    mut bits_left: ::core::ffi::c_int,
    enc: &mut ec_enc,
    _C: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut prio: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    prio = 0 as ::core::ffi::c_int;
    while prio < 2 as ::core::ffi::c_int {
        i = start;
        while i < end && bits_left >= C {
            if !(fine_quant[i as usize] >= MAX_FINE_BITS
                || fine_priority[i as usize] != prio)
            {
                c = 0 as ::core::ffi::c_int;
                loop {
                    let mut q2: ::core::ffi::c_int = 0;
                    let mut offset: celt_word16 = 0.;
                    let idx = (i + c * m.nbEBands) as usize;
                    q2 = if error[idx]
                        < 0 as ::core::ffi::c_int as celt_word16
                    {
                        0 as ::core::ffi::c_int
                    } else {
                        1 as ::core::ffi::c_int
                    };
                    ec_enc_bits(enc, q2 as celt_uint32, 1 as ::core::ffi::c_uint);
                    offset = ((q2 as ::core::ffi::c_float - 0.5f32)
                        * ((1 as ::core::ffi::c_int)
                            << 14 as ::core::ffi::c_int - fine_quant[i as usize]
                                - 1 as ::core::ffi::c_int) as ::core::ffi::c_float
                        * (1.0f32 / 16384 as ::core::ffi::c_int as ::core::ffi::c_float))
                        as celt_word16;
                    oldEBands[idx] += offset;
                    bits_left -= 1;
                    c += 1;
                    if !(c < C) {
                        break;
                    }
                }
            }
            i += 1;
        }
        prio += 1;
    }
}
pub fn unquant_coarse_energy(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    oldEBands: &mut [celt_word16],
    intra: ::core::ffi::c_int,
    dec: &mut ec_dec,
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
) {
    let prob_model: &[::core::ffi::c_uchar] = &e_prob_model[LM as usize][intra as usize];
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut prev: [celt_word32; 2] = [
        0 as ::core::ffi::c_int as celt_word32,
        0 as ::core::ffi::c_int as celt_word32,
    ];
    let mut coef: celt_word16 = 0.;
    let mut beta: celt_word16 = 0.;
    let C: ::core::ffi::c_int = _C;
    let mut budget: celt_int32 = 0;
    let mut tell: celt_int32 = 0;
    if intra != 0 {
        coef = 0 as ::core::ffi::c_int as celt_word16;
        beta = beta_intra;
    } else {
        beta = beta_coef[LM as usize];
        coef = pred_coef[LM as usize];
    }
    budget = dec.storage.wrapping_mul(8 as celt_uint32) as celt_int32;
    i = start;
    while i < end {
        c = 0 as ::core::ffi::c_int;
        loop {
            let mut qi: ::core::ffi::c_int = 0;
            let mut q: celt_word32 = 0.;
            let mut tmp: celt_word32 = 0.;
            let idx = (i + c * m.nbEBands) as usize;
            tell = ec_tell(&*dec) as celt_int32;
            if budget - tell >= 15 as celt_int32 {
                let mut pi: ::core::ffi::c_int = 0;
                pi = 2 as ::core::ffi::c_int
                    * (if i < 20 as ::core::ffi::c_int {
                        i
                    } else {
                        20 as ::core::ffi::c_int
                    });
                qi = ec_laplace_decode(
                    dec,
                    (prob_model[pi as usize] as ::core::ffi::c_int)
                        << 7 as ::core::ffi::c_int,
                    (prob_model[(pi + 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_int) << 6 as ::core::ffi::c_int,
                );
            } else if budget - tell >= 2 as celt_int32 {
                qi = ec_dec_icdf(
                    dec,
                    &small_energy_icdf,
                    2 as ::core::ffi::c_uint,
                );
                qi = qi >> 1 as ::core::ffi::c_int ^ -(qi & 1 as ::core::ffi::c_int);
            } else if budget - tell >= 1 as celt_int32 {
                qi = -ec_dec_bit_logp(dec, 1 as ::core::ffi::c_uint);
            } else {
                qi = -(1 as ::core::ffi::c_int);
            }
            q = qi as celt_word32;
            oldEBands[idx] = (if -9.0f32
                > oldEBands[idx]
            {
                -9.0f32
            } else {
                oldEBands[idx] as ::core::ffi::c_float
            }) as celt_word16;
            tmp = coef * oldEBands[idx]
                + prev[c as usize] + q;
            oldEBands[idx] = tmp as celt_word16;
            prev[c as usize] = prev[c as usize] + q - beta * q;
            c += 1;
            if !(c < C) {
                break;
            }
        }
        i += 1;
    }
}
pub fn unquant_fine_energy(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    oldEBands: &mut [celt_word16],
    fine_quant: &[::core::ffi::c_int],
    dec: &mut ec_dec,
    _C: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    i = start;
    while i < end {
        if !(fine_quant[i as usize] <= 0 as ::core::ffi::c_int) {
            c = 0 as ::core::ffi::c_int;
            loop {
                let mut q2: ::core::ffi::c_int = 0;
                let mut offset: celt_word16 = 0.;
                let idx = (i + c * m.nbEBands) as usize;
                q2 = ec_dec_bits(
                    dec,
                    fine_quant[i as usize] as ::core::ffi::c_uint,
                ) as ::core::ffi::c_int;
                offset = ((q2 as ::core::ffi::c_float + 0.5f32)
                    * ((1 as ::core::ffi::c_int)
                        << 14 as ::core::ffi::c_int - fine_quant[i as usize])
                        as ::core::ffi::c_float
                    * (1.0f32 / 16384 as ::core::ffi::c_int as ::core::ffi::c_float)
                    - 0.5f32) as celt_word16;
                oldEBands[idx] += offset;
                c += 1;
                if !(c < C) {
                    break;
                }
            }
        }
        i += 1;
    }
}
pub fn unquant_energy_finalise(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    oldEBands: &mut [celt_word16],
    fine_quant: &[::core::ffi::c_int],
    fine_priority: &[::core::ffi::c_int],
    mut bits_left: ::core::ffi::c_int,
    dec: &mut ec_dec,
    _C: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut prio: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    prio = 0 as ::core::ffi::c_int;
    while prio < 2 as ::core::ffi::c_int {
        i = start;
        while i < end && bits_left >= C {
            if !(fine_quant[i as usize] >= MAX_FINE_BITS
                || fine_priority[i as usize] != prio)
            {
                c = 0 as ::core::ffi::c_int;
                loop {
                    let mut q2: ::core::ffi::c_int = 0;
                    let mut offset: celt_word16 = 0.;
                    let idx = (i + c * m.nbEBands) as usize;
                    q2 = ec_dec_bits(dec, 1 as ::core::ffi::c_uint)
                        as ::core::ffi::c_int;
                    offset = ((q2 as ::core::ffi::c_float - 0.5f32)
                        * ((1 as ::core::ffi::c_int)
                            << 14 as ::core::ffi::c_int - fine_quant[i as usize]
                                - 1 as ::core::ffi::c_int) as ::core::ffi::c_float
                        * (1.0f32 / 16384 as ::core::ffi::c_int as ::core::ffi::c_float))
                        as celt_word16;
                    oldEBands[idx] += offset;
                    bits_left -= 1;
                    c += 1;
                    if !(c < C) {
                        break;
                    }
                }
            }
            i += 1;
        }
        prio += 1;
    }
}
pub fn log2Amp(
    m: &CELTMode,
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    eBands: &mut [celt_ener],
    oldEBands: &mut [celt_word16],
    _C: ::core::ffi::c_int,
) {
    let mut c: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < start {
            eBands[(i + c * m.nbEBands) as usize] = 0 as ::core::ffi::c_int
                as celt_ener;
            i += 1;
        }
        while i < end {
            let lg: celt_word16 = oldEBands[(i + c * m.nbEBands) as usize]
                + eMeans[i as usize];
            eBands[(i + c * m.nbEBands) as usize] = crate::sys::rt::exp(
                0.6931471805599453094f64 * lg as ::core::ffi::c_double,
            ) as ::core::ffi::c_float as celt_ener;
            i += 1;
        }
        while i < m.nbEBands {
            eBands[(i + c * m.nbEBands) as usize] = 0 as ::core::ffi::c_int
                as celt_ener;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
pub fn amp2Log2(
    m: &CELTMode,
    effEnd: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    bandE: &mut [celt_ener],
    bandLogE: &mut [celt_word16],
    _C: ::core::ffi::c_int,
) {
    let mut c: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < effEnd {
            bandLogE[(i + c * m.nbEBands) as usize] = (1.442695040888963387f64
                * crate::sys::rt::log(
                    bandE[(i + c * m.nbEBands) as usize]
                        as ::core::ffi::c_double,
                )) as celt_word16 - eMeans[i as usize];
            i += 1;
        }
        i = effEnd;
        while i < end {
            bandLogE[(c * m.nbEBands + i) as usize] = -14.0f32 as celt_word16;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
pub const CHAR_BIT: ::core::ffi::c_int = __CHAR_BIT__;
pub const EC_CLZ0: ::core::ffi::c_int = ::core::mem::size_of::<::core::ffi::c_uint>()
    as ::core::ffi::c_int * CHAR_BIT;
pub const MAX_FINE_BITS: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
pub const __CHAR_BIT__: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
