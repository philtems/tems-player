// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
use crate::sys::mdct::{clt_mdct_forward, clt_mdct_backward};
use crate::sys::modes::celt_mode_create;
use crate::sys::entcode::ec_tell_frac;
use crate::sys::entdec::{ec_dec_init, ec_dec_bit_logp, ec_dec_icdf, ec_dec_uint, ec_dec_bits};
use crate::sys::pitch::{pitch_downsample, pitch_search, remove_doubling};
use crate::sys::rate::compute_allocation;
use crate::sys::bands::{compute_band_energies, normalise_bands, denormalise_bands, spreading_decision, haar1, quant_all_bands, anti_collapse, lcg_rand};
use crate::sys::entenc::{ec_enc_init, ec_enc_bit_logp, ec_enc_icdf, ec_enc_uint, ec_enc_bits, ec_enc_shrink, ec_enc_done};
use crate::sys::quant_bands::{amp2Log2, log2Amp, quant_coarse_energy, quant_fine_energy, quant_energy_finalise, unquant_coarse_energy, unquant_fine_energy, unquant_energy_finalise};
use crate::sys::plc::{_celt_lpc, fir, iir, _celt_autocorr};
use crate::sys::vq::renormalise_vector;
pub use crate::sys::types::{kiss_twiddle_cpx, kiss_fft_state, mdct_lookup, CELTMode, PulseCache, ec_ctx};
pub type size_t = usize;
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
pub type celt_sig = ::core::ffi::c_float;
pub type celt_norm = ::core::ffi::c_float;
pub type celt_ener = ::core::ffi::c_float;
pub struct CELTEncoder {
    pub mode: CELTMode,
    pub overlap: ::core::ffi::c_int,
    pub channels: ::core::ffi::c_int,
    pub stream_channels: ::core::ffi::c_int,
    pub force_intra: ::core::ffi::c_int,
    pub clip: ::core::ffi::c_int,
    pub disable_pf: ::core::ffi::c_int,
    pub complexity: ::core::ffi::c_int,
    pub upsample: ::core::ffi::c_int,
    pub start: ::core::ffi::c_int,
    pub end: ::core::ffi::c_int,
    pub bitrate: celt_int32,
    pub vbr: ::core::ffi::c_int,
    pub signalling: ::core::ffi::c_int,
    pub constrained_vbr: ::core::ffi::c_int,
    pub loss_rate: ::core::ffi::c_int,
    pub rng: celt_uint32,
    pub spread_decision: ::core::ffi::c_int,
    pub delayedIntra: celt_word32,
    pub tonal_average: ::core::ffi::c_int,
    pub lastCodedBands: ::core::ffi::c_int,
    pub hf_average: ::core::ffi::c_int,
    pub tapset_decision: ::core::ffi::c_int,
    pub prefilter_period: ::core::ffi::c_int,
    pub prefilter_gain: celt_word16,
    pub prefilter_tapset: ::core::ffi::c_int,
    pub consec_transient: ::core::ffi::c_int,
    pub vbr_reservoir: celt_int32,
    pub vbr_drift: celt_int32,
    pub vbr_offset: celt_int32,
    pub vbr_count: celt_int32,
    pub preemph_memE: [celt_word32; 2],
    pub preemph_memD: [celt_word32; 2],
    pub in_mem: Vec<celt_sig>,
}
pub struct CELTDecoder {
    pub mode: CELTMode,
    pub overlap: ::core::ffi::c_int,
    pub channels: ::core::ffi::c_int,
    pub stream_channels: ::core::ffi::c_int,
    pub downsample: ::core::ffi::c_int,
    pub start: ::core::ffi::c_int,
    pub end: ::core::ffi::c_int,
    pub signalling: ::core::ffi::c_int,
    pub rng: celt_uint32,
    pub error: ::core::ffi::c_int,
    pub last_pitch_index: ::core::ffi::c_int,
    pub loss_count: ::core::ffi::c_int,
    pub postfilter_period: ::core::ffi::c_int,
    pub postfilter_period_old: ::core::ffi::c_int,
    pub postfilter_gain: celt_word16,
    pub postfilter_gain_old: celt_word16,
    pub postfilter_tapset: ::core::ffi::c_int,
    pub postfilter_tapset_old: ::core::ffi::c_int,
    pub preemph_memD: [celt_sig; 2],
    pub _decode_mem: Vec<celt_sig>,
}
pub type ec_enc = ec_ctx;
pub type ec_window = celt_uint32;
pub type ec_dec = ec_ctx;
pub const CELT_SIG_SCALE: ::core::ffi::c_float = 32768.0f32;
pub const Q15ONE: ::core::ffi::c_float = 1.0f32;
pub const EPSILON: ::core::ffi::c_float = 1e-15f32;
static trim_icdf: [::core::ffi::c_uchar; 11] = [
    126 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    124 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    119 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    109 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    87 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    41 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    19 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    9 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    4 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
static spread_icdf: [::core::ffi::c_uchar; 4] = [
    25 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    23 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
static tapset_icdf: [::core::ffi::c_uchar; 3] = [
    2 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    1 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
static toOpusTable: [::core::ffi::c_uchar; 20] = [
    0xe0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xe8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xf0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xf8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xc0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xc8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xd0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xd8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xa0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xa8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xb0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0xb8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x80 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x90 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x98 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
static fromOpusTable: [::core::ffi::c_uchar; 16] = [
    0x80 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x88 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x90 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x98 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x40 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x48 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x50 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x58 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x20 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x28 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x30 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x38 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x8 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x10 as ::core::ffi::c_int as ::core::ffi::c_uchar,
    0x18 as ::core::ffi::c_int as ::core::ffi::c_uchar,
];
#[inline]
fn toOpus(c: ::core::ffi::c_uchar) -> ::core::ffi::c_int {
    let mut ret: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    if (c as ::core::ffi::c_int) < 0xa0 as ::core::ffi::c_int {
        ret = toOpusTable[(c as ::core::ffi::c_int >> 3 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int;
    }
    if ret == 0 as ::core::ffi::c_int {
        return -(1 as ::core::ffi::c_int)
    } else {
        return ret | c as ::core::ffi::c_int & 0x7 as ::core::ffi::c_int
    };
}
#[inline]
fn fromOpus(c: ::core::ffi::c_uchar) -> ::core::ffi::c_int {
    if (c as ::core::ffi::c_int) < 0x80 as ::core::ffi::c_int {
        return -(1 as ::core::ffi::c_int)
    } else {
        return fromOpusTable[((c as ::core::ffi::c_int >> 3 as ::core::ffi::c_int)
            - 16 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
            | c as ::core::ffi::c_int & 0x7 as ::core::ffi::c_int
    };
}
pub const COMBFILTER_MAXPERIOD: ::core::ffi::c_int = 1024 as ::core::ffi::c_int;
pub const COMBFILTER_MINPERIOD: ::core::ffi::c_int = 15 as ::core::ffi::c_int;
fn resampling_factor(rate: celt_int32) -> ::core::ffi::c_int {
    let ret: ::core::ffi::c_int;
    match rate {
        48000 => {
            ret = 1 as ::core::ffi::c_int;
        }
        24000 => {
            ret = 2 as ::core::ffi::c_int;
        }
        16000 => {
            ret = 3 as ::core::ffi::c_int;
        }
        12000 => {
            ret = 4 as ::core::ffi::c_int;
        }
        8000 => {
            ret = 6 as ::core::ffi::c_int;
        }
        _ => {
            ret = 0 as ::core::ffi::c_int;
        }
    }
    return ret;
}
fn celt_encoder_in_mem_size(mode: &CELTMode, channels: i32) -> usize {
    (2 * channels * mode.overlap
        + channels * COMBFILTER_MAXPERIOD
        + 3 * channels * mode.nbEBands)
        .max(0) as usize
}
fn new_encoder(mode: &CELTMode, channels: i32) -> CELTEncoder {
    CELTEncoder {
        mode: mode.clone(),
        overlap: mode.overlap,
        channels,
        stream_channels: channels,
        force_intra: 0 as ::core::ffi::c_int,
        clip: 1 as ::core::ffi::c_int,
        disable_pf: 0 as ::core::ffi::c_int,
        complexity: 5 as ::core::ffi::c_int,
        upsample: 1 as ::core::ffi::c_int,
        start: 0 as ::core::ffi::c_int,
        end: mode.effEBands,
        bitrate: (255000 as ::core::ffi::c_int * channels) as celt_int32,
        vbr: 0 as ::core::ffi::c_int,
        signalling: 1 as ::core::ffi::c_int,
        constrained_vbr: 1 as ::core::ffi::c_int,
        loss_rate: 0 as ::core::ffi::c_int,
        rng: 0 as celt_uint32,
        spread_decision: SPREAD_NORMAL,
        delayedIntra: 1 as ::core::ffi::c_int as celt_word32,
        tonal_average: 256 as ::core::ffi::c_int,
        lastCodedBands: 0 as ::core::ffi::c_int,
        hf_average: 0 as ::core::ffi::c_int,
        tapset_decision: 0 as ::core::ffi::c_int,
        prefilter_period: 0 as ::core::ffi::c_int,
        prefilter_gain: 0 as celt_word16,
        prefilter_tapset: 0 as ::core::ffi::c_int,
        consec_transient: 0 as ::core::ffi::c_int,
        vbr_reservoir: 0 as celt_int32,
        vbr_drift: 0 as celt_int32,
        vbr_offset: 0 as celt_int32,
        vbr_count: 0 as celt_int32,
        preemph_memE: [0.0; 2],
        preemph_memD: [0.0; 2],
        in_mem: vec![0.0; celt_encoder_in_mem_size(mode, channels)],
    }
}
pub fn celt_encoder_create_custom(
    mode: &CELTMode,
    channels: ::core::ffi::c_int,
) -> Option<CELTEncoder> {
    if channels < 0 as ::core::ffi::c_int || channels > 2 as ::core::ffi::c_int {
        return None;
    }
    Some(new_encoder(mode, channels))
}
pub fn celt_encoder_init_custom(
    st: &mut CELTEncoder,
    mode: &CELTMode,
    channels: ::core::ffi::c_int,
) -> bool {
    if channels < 0 as ::core::ffi::c_int || channels > 2 as ::core::ffi::c_int {
        return false;
    }
    *st = new_encoder(mode, channels);
    true
}
#[inline]
fn FLOAT2INT16(mut x: ::core::ffi::c_float) -> celt_int16 {
    x = x * CELT_SIG_SCALE;
    x = if x > -(32768 as ::core::ffi::c_int) as ::core::ffi::c_float {
        x
    } else {
        -(32768 as ::core::ffi::c_int) as ::core::ffi::c_float
    };
    x = if x < 32767 as ::core::ffi::c_int as ::core::ffi::c_float {
        x
    } else {
        32767 as ::core::ffi::c_int as ::core::ffi::c_float
    };
    return crate::sys::rt::floor(0.5f64 + x as ::core::ffi::c_double) as ::core::ffi::c_int
        as celt_int16;
}
#[inline]
fn SIG2WORD16(x: celt_sig) -> celt_word16 {
    return x;
}
fn transient_analysis(
    in_0: &[celt_word32],
    len: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
    overlap: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut mem0: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    let mut mem1: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    let mut is_transient: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut bins: [celt_word16; 50] = [0.; 50];
    let vla = len as usize;
    let mut tmp: Vec<celt_word16> = vec![0.; vla];
    let block: ::core::ffi::c_int = overlap / 2 as ::core::ffi::c_int;
    let N: ::core::ffi::c_int = len / block;
    if C == 1 as ::core::ffi::c_int {
        i = 0 as ::core::ffi::c_int;
        while i < len {
            tmp[i as usize] = in_0[i as usize] as celt_word16;
            i += 1;
        }
    } else {
        i = 0 as ::core::ffi::c_int;
        while i < len {
            tmp[i as usize] = (in_0[i as usize]
                + in_0[(i + len) as usize]) as celt_word16;
            i += 1;
        }
    }
    i = 0 as ::core::ffi::c_int;
    while i < len {
        let mut x: celt_word32 = 0.;
        let mut y: celt_word32 = 0.;
        x = tmp[i as usize] as celt_word32;
        y = mem0 + x;
        mem0 = mem1 + y - 2 as ::core::ffi::c_int as celt_word32 * x;
        mem1 = x - 0.5f32 * y;
        tmp[i as usize] = y as celt_word16;
        i += 1;
    }
    i = 0 as ::core::ffi::c_int;
    while i < 12 as ::core::ffi::c_int {
        tmp[i as usize] = 0 as ::core::ffi::c_int as celt_word16;
        i += 1;
    }
    i = 0 as ::core::ffi::c_int;
    while i < N {
        let mut max_abs: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
        let mut j: ::core::ffi::c_int = 0;
        while j < block {
            let v = tmp[(i * block + j) as usize];
            max_abs = if max_abs > (if v < 0 as ::core::ffi::c_int as celt_word16 {
                -v
            } else {
                v
            }) {
                max_abs
            } else if v < 0 as ::core::ffi::c_int as celt_word16 {
                -v
            } else {
                v
            };
            j += 1;
        }
        bins[i as usize] = max_abs;
        i += 1;
    }
    i = 0 as ::core::ffi::c_int;
    while i < N {
        let mut j_0: ::core::ffi::c_int = 0;
        let mut conseq: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let t1: celt_word16 = 0.15f32 * bins[i as usize];
        let t2: celt_word16 = 0.4f32 * bins[i as usize];
        let t3: celt_word16 = 0.15f32 * bins[i as usize];
        j_0 = 0 as ::core::ffi::c_int;
        while j_0 < i {
            if bins[j_0 as usize] < t1 {
                conseq += 1;
            }
            if bins[j_0 as usize] < t2 {
                conseq += 1;
            } else {
                conseq = 0 as ::core::ffi::c_int;
            }
            j_0 += 1;
        }
        if conseq >= 3 as ::core::ffi::c_int {
            is_transient = 1 as ::core::ffi::c_int;
        }
        conseq = 0 as ::core::ffi::c_int;
        j_0 = i + 1 as ::core::ffi::c_int;
        while j_0 < N {
            if bins[j_0 as usize] < t3 {
                conseq += 1;
            } else {
                conseq = 0 as ::core::ffi::c_int;
            }
            j_0 += 1;
        }
        if conseq >= 7 as ::core::ffi::c_int {
            is_transient = 1 as ::core::ffi::c_int;
        }
        i += 1;
    }
    return is_transient;
}
fn compute_mdcts(
    mode: &CELTMode,
    shortBlocks: ::core::ffi::c_int,
    in_0: &[celt_sig],
    out: &mut [celt_sig],
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
) {
    let C: ::core::ffi::c_int = _C;
    if C == 1 as ::core::ffi::c_int && shortBlocks == 0 {
        let overlap: ::core::ffi::c_int = mode.overlap;
        clt_mdct_forward(
            &mode.mdct,
            in_0,
            out,
            &mode.window,
            overlap,
            mode.maxLM - LM,
        );
    } else {
        let overlap_0: ::core::ffi::c_int = mode.overlap;
        let mut N: ::core::ffi::c_int = mode.shortMdctSize << LM;
        let mut B: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
        let mut c: ::core::ffi::c_int = 0;
        if shortBlocks != 0 {
            N = mode.shortMdctSize;
            B = shortBlocks;
        }
        let vla = N as usize;
        let mut tmp: Vec<celt_word32> = vec![0.; vla];
        c = 0 as ::core::ffi::c_int;
        loop {
            let mut b: ::core::ffi::c_int = 0;
            while b < B {
                let mut j: ::core::ffi::c_int = 0;
                let in_base = (c * (B * N + overlap_0) + b * N) as usize;
                clt_mdct_forward(
                    &mode.mdct,
                    &in_0[in_base..],
                    &mut tmp,
                    &mode.window,
                    overlap_0,
                    if shortBlocks != 0 { mode.maxLM } else { mode.maxLM - LM },
                );
                j = 0 as ::core::ffi::c_int;
                while j < N {
                    out[(j * B + b + c * N * B) as usize] = tmp[j as usize] as celt_sig;
                    j += 1;
                }
                b += 1;
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
    };
}
fn compute_inv_mdcts(
    mode: &CELTMode,
    shortBlocks: ::core::ffi::c_int,
    X: &[celt_sig],
    decode_mem: &mut [celt_sig],
    out_syn_offsets: [usize; 2],
    overlap_offsets: [usize; 2],
    _C: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
) {
    let mut c: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = _C;
    let N: ::core::ffi::c_int = mode.shortMdctSize << LM;
    let overlap: ::core::ffi::c_int = mode.overlap;
    c = 0 as ::core::ffi::c_int;
    loop {
        let mut j: ::core::ffi::c_int = 0;
        let mut b: ::core::ffi::c_int = 0;
        let mut N2: ::core::ffi::c_int = N;
        let mut B: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
        let vla = (N + overlap) as usize;
        let mut x: Vec<celt_word32> = vec![0.; vla];
        let vla_0 = N as usize;
        let mut tmp: Vec<celt_word32> = vec![0.; vla_0];
        if shortBlocks != 0 {
            N2 = mode.shortMdctSize;
            B = shortBlocks;
        }
        x[..overlap as usize].fill(0.);
        b = 0 as ::core::ffi::c_int;
        while b < B {
            j = 0 as ::core::ffi::c_int;
            while j < N2 {
                tmp[j as usize] = X[(j * B + b + c * N2 * B) as usize] as celt_word32;
                j += 1;
            }
            clt_mdct_backward(
                &mode.mdct,
                &tmp,
                &mut x[(N2 * b) as usize..],
                &mode.window,
                overlap,
                if shortBlocks != 0 { mode.maxLM } else { mode.maxLM - LM },
            );
            b += 1;
        }
        let out_base = out_syn_offsets[c as usize];
        let overlap_base = overlap_offsets[c as usize];
        j = 0 as ::core::ffi::c_int;
        while j < overlap {
            let ju = j as usize;
            decode_mem[out_base + ju] = x[ju] as celt_sig
                + decode_mem[overlap_base + ju] as celt_sig;
            j += 1;
        }
        while j < N {
            decode_mem[out_base + j as usize] = x[j as usize] as celt_sig;
            j += 1;
        }
        j = 0 as ::core::ffi::c_int;
        while j < overlap {
            decode_mem[overlap_base + j as usize] = x[(N + j) as usize] as celt_sig;
            j += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
fn deemphasis(
    in_mem: &[celt_sig],
    in_offsets: [usize; 2],
    pcm: &mut [celt_word16],
    N: ::core::ffi::c_int,
    _C: ::core::ffi::c_int,
    downsample: ::core::ffi::c_int,
    coef: &[celt_word16],
    mem: &mut [celt_sig],
) {
    let C: ::core::ffi::c_int = _C;
    let mut c: ::core::ffi::c_int = 0;
    let mut count: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    c = 0 as ::core::ffi::c_int;
    loop {
        let mut j: ::core::ffi::c_int = 0;
        let mut x_idx: usize = in_offsets[c as usize];
        let mut y_idx: usize = c as usize;
        let mut m: celt_sig = mem[c as usize];
        j = 0 as ::core::ffi::c_int;
        while j < N {
            let xv = in_mem[x_idx];
            let mut tmp: celt_sig = xv as celt_sig + m;
            m = coef[0 as ::core::ffi::c_int as usize] as celt_sig * tmp
                - coef[1 as ::core::ffi::c_int as usize] as celt_sig * xv as celt_sig;
            tmp = coef[3 as ::core::ffi::c_int as usize] as celt_sig * tmp;
            x_idx += 1;
            count += 1;
            if count == downsample {
                pcm[y_idx] = (SIG2WORD16(tmp) as ::core::ffi::c_float
                    * (1 as ::core::ffi::c_int as ::core::ffi::c_float / CELT_SIG_SCALE))
                    as celt_word16;
                y_idx += C as usize;
                count = 0 as ::core::ffi::c_int;
            }
            j += 1;
        }
        mem[c as usize] = m;
        c += 1;
        if !(c < C) {
            break;
        }
    };
}
fn comb_filter(
    y: &mut [celt_word32],
    y_base: usize,
    x: Option<&[celt_word32]>,
    x_base: usize,
    T0: ::core::ffi::c_int,
    T1: ::core::ffi::c_int,
    N: ::core::ffi::c_int,
    g0: celt_word16,
    g1: celt_word16,
    tapset0: ::core::ffi::c_int,
    tapset1: ::core::ffi::c_int,
    window: &[celt_word16],
    overlap: ::core::ffi::c_int,
) {
    macro_rules! xv {
        ($idx:expr) => {{
            let idx = ($idx) as usize;
            match x {
                Some(s) => s[idx],
                None => y[idx],
            }
        }};
    }
    let mut i: ::core::ffi::c_int = 0;
    let g00: celt_word16;
    let g01: celt_word16;
    let g02: celt_word16;
    let g10: celt_word16;
    let g11: celt_word16;
    let g12: celt_word16;
    static gains: [[celt_word16; 3]; 3] = [
        [0.3066406250f32, 0.2170410156f32, 0.1296386719f32],
        [0.4638671875f32, 0.2680664062f32, 0.0f32],
        [0.7998046875f32, 0.1000976562f32, 0.0f32],
    ];
    g00 = g0 * gains[tapset0 as usize][0 as ::core::ffi::c_int as usize];
    g01 = g0 * gains[tapset0 as usize][1 as ::core::ffi::c_int as usize];
    g02 = g0 * gains[tapset0 as usize][2 as ::core::ffi::c_int as usize];
    g10 = g1 * gains[tapset1 as usize][0 as ::core::ffi::c_int as usize];
    g11 = g1 * gains[tapset1 as usize][1 as ::core::ffi::c_int as usize];
    g12 = g1 * gains[tapset1 as usize][2 as ::core::ffi::c_int as usize];
    i = 0 as ::core::ffi::c_int;
    while i < overlap {
        let f: celt_word16 = window[i as usize] * window[i as usize];
        let xb = x_base as ::core::ffi::c_int;
        let val = xv!(xb + i)
            + (1.0f32 - f as celt_word32) * g00 as celt_word32 * xv!(xb + i - T0)
            + (1.0f32 - f as celt_word32) * g01 as celt_word32
                * xv!(xb + i - T0 - 1 as ::core::ffi::c_int)
            + (1.0f32 - f as celt_word32) * g01 as celt_word32
                * xv!(xb + i - T0 + 1 as ::core::ffi::c_int)
            + (1.0f32 - f as celt_word32) * g02 as celt_word32
                * xv!(xb + i - T0 - 2 as ::core::ffi::c_int)
            + (1.0f32 - f as celt_word32) * g02 as celt_word32
                * xv!(xb + i - T0 + 2 as ::core::ffi::c_int)
            + f as celt_word32 * g10 as celt_word32 * xv!(xb + i - T1)
            + f as celt_word32 * g11 as celt_word32
                * xv!(xb + i - T1 - 1 as ::core::ffi::c_int)
            + f as celt_word32 * g11 as celt_word32
                * xv!(xb + i - T1 + 1 as ::core::ffi::c_int)
            + f as celt_word32 * g12 as celt_word32
                * xv!(xb + i - T1 - 2 as ::core::ffi::c_int)
            + f as celt_word32 * g12 as celt_word32
                * xv!(xb + i - T1 + 2 as ::core::ffi::c_int);
        y[y_base + i as usize] = val;
        i += 1;
    }
    i = overlap;
    while i < N {
        let xb = x_base as ::core::ffi::c_int;
        let val = xv!(xb + i)
            + g10 as celt_word32 * xv!(xb + i - T1)
            + g11 as celt_word32 * xv!(xb + i - T1 - 1 as ::core::ffi::c_int)
            + g11 as celt_word32 * xv!(xb + i - T1 + 1 as ::core::ffi::c_int)
            + g12 as celt_word32 * xv!(xb + i - T1 - 2 as ::core::ffi::c_int)
            + g12 as celt_word32 * xv!(xb + i - T1 + 2 as ::core::ffi::c_int);
        y[y_base + i as usize] = val;
        i += 1;
    }
}

static tf_select_table: [[::core::ffi::c_schar; 8]; 4] = [
    [
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
    ],
    [
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(2 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        1 as ::core::ffi::c_int as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        1 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
    ],
    [
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(2 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(3 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        2 as ::core::ffi::c_int as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        1 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
    ],
    [
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(2 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(3 as ::core::ffi::c_int) as ::core::ffi::c_schar,
        3 as ::core::ffi::c_int as ::core::ffi::c_schar,
        0 as ::core::ffi::c_int as ::core::ffi::c_schar,
        1 as ::core::ffi::c_int as ::core::ffi::c_schar,
        -(1 as ::core::ffi::c_int) as ::core::ffi::c_schar,
    ],
];
fn l1_metric(
    tmp: &[celt_norm],
    N: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    width: ::core::ffi::c_int,
) -> celt_word32 {
    let mut i: ::core::ffi::c_int = 0;
    let mut j: ::core::ffi::c_int = 0;
    static sqrtM_1: [celt_word16; 4] = [
        Q15ONE,
        0.70710678f32,
        0.5f32,
        0.35355339f32,
    ];
    let mut L1: celt_word32 = 0.;
    let mut bias: celt_word16 = 0.;
    L1 = 0 as ::core::ffi::c_int as celt_word32;
    i = 0 as ::core::ffi::c_int;
    while i < (1 as ::core::ffi::c_int) << LM {
        let mut L2: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
        j = 0 as ::core::ffi::c_int;
        while j < N >> LM {
            let idx = ((j << LM) + i) as usize;
            L2 = L2 + tmp[idx] * tmp[idx];
            j += 1;
        }
        L1 += crate::sys::rt::sqrt(L2 as ::core::ffi::c_double) as ::core::ffi::c_float;
        i += 1;
    }
    L1 = sqrtM_1[LM as usize] * L1;
    if width == 1 as ::core::ffi::c_int {
        bias = (0.12f32 * LM as ::core::ffi::c_float) as celt_word16;
    } else if width == 2 as ::core::ffi::c_int {
        bias = (0.05f32 * LM as ::core::ffi::c_float) as celt_word16;
    } else {
        bias = (0.02f32 * LM as ::core::ffi::c_float) as celt_word16;
    }
    L1 = L1 + bias as celt_word32 * L1;
    return L1;
}
fn tf_analysis(
    m: &CELTMode,
    bandLogE: &[celt_word16],
    oldBandE: &[celt_word16],
    len: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
    isTransient: ::core::ffi::c_int,
    tf_res: &mut [::core::ffi::c_int],
    nbCompressedBytes: ::core::ffi::c_int,
    X: &[celt_norm],
    N0: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    tf_sum: &mut ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut cost0: ::core::ffi::c_int = 0;
    let mut cost1: ::core::ffi::c_int = 0;
    let mut lambda: ::core::ffi::c_int = 0;
    let mut tf_select: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    if nbCompressedBytes < 15 as ::core::ffi::c_int * C {
        *tf_sum = 0 as ::core::ffi::c_int;
        i = 0 as ::core::ffi::c_int;
        while i < len {
            tf_res[i as usize] = isTransient;
            i += 1;
        }
        return 0 as ::core::ffi::c_int;
    }
    if nbCompressedBytes < 40 as ::core::ffi::c_int {
        lambda = 12 as ::core::ffi::c_int;
    } else if nbCompressedBytes < 60 as ::core::ffi::c_int {
        lambda = 6 as ::core::ffi::c_int;
    } else if nbCompressedBytes < 100 as ::core::ffi::c_int {
        lambda = 4 as ::core::ffi::c_int;
    } else {
        lambda = 3 as ::core::ffi::c_int;
    }
    let vla = len as usize;
    let mut metric: Vec<::core::ffi::c_int> = vec![0; vla];
    let vla_0 = ((m.eBands[len as usize] as ::core::ffi::c_int
        - m.eBands[(len - 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int)
        << LM) as usize;
    let mut tmp: Vec<celt_norm> = vec![0.; vla_0];
    let vla_1 = len as usize;
    let mut path0: Vec<::core::ffi::c_int> = vec![0; vla_1];
    let vla_2 = len as usize;
    let mut path1: Vec<::core::ffi::c_int> = vec![0; vla_2];
    *tf_sum = 0 as ::core::ffi::c_int;
    i = 0 as ::core::ffi::c_int;
    while i < len {
        let mut j: ::core::ffi::c_int = 0;
        let mut k: ::core::ffi::c_int = 0;
        let mut best_level: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let N: ::core::ffi::c_int = (m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int
            - m.eBands[i as usize] as ::core::ffi::c_int) << LM;
        let ebase = (m.eBands[i as usize] as ::core::ffi::c_int) << LM;
        j = 0 as ::core::ffi::c_int;
        while j < N {
            tmp[j as usize] = X[(j + ebase) as usize];
            j += 1;
        }
        if C == 2 as ::core::ffi::c_int {
            j = 0 as ::core::ffi::c_int;
            while j < N {
                tmp[j as usize] = tmp[j as usize] + X[(N0 + j + ebase) as usize];
                j += 1;
            }
        }
        let mut L1: celt_word32 = l1_metric(
            &tmp,
            N,
            if isTransient != 0 { LM } else { 0 as ::core::ffi::c_int },
            N >> LM,
        );
        let mut best_L1: celt_word32 = L1;
        k = 0 as ::core::ffi::c_int;
        while k < LM {
            let B: ::core::ffi::c_int;
            if isTransient != 0 {
                B = LM - k - 1 as ::core::ffi::c_int;
                haar1(
                    &mut tmp,
                    N >> (LM - k),
                    (1 as ::core::ffi::c_int) << (LM - k),
                );
            } else {
                B = k + 1 as ::core::ffi::c_int;
                haar1(&mut tmp, N >> k, (1 as ::core::ffi::c_int) << k);
            }
            L1 = l1_metric(&tmp, N, B, N >> LM);
            if L1 < best_L1 {
                best_L1 = L1;
                best_level = k + 1 as ::core::ffi::c_int;
            }
            k += 1;
        }
        if isTransient != 0 {
            metric[i as usize] = best_level;
        } else {
            metric[i as usize] = -best_level;
        }
        *tf_sum += metric[i as usize];
        i += 1;
    }
    tf_select = 0 as ::core::ffi::c_int;
    cost0 = 0 as ::core::ffi::c_int;
    cost1 = if isTransient != 0 { 0 as ::core::ffi::c_int } else { lambda };
    i = 1 as ::core::ffi::c_int;
    while i < len {
        let mut curr0: ::core::ffi::c_int = 0;
        let mut curr1: ::core::ffi::c_int = 0;
        let from0: ::core::ffi::c_int = cost0;
        let from1: ::core::ffi::c_int = cost1 + lambda;
        if from0 < from1 {
            curr0 = from0;
            path0[i as usize] = 0 as ::core::ffi::c_int;
        } else {
            curr0 = from1;
            path0[i as usize] = 1 as ::core::ffi::c_int;
        }
        let from0 = cost0 + lambda;
        let from1 = cost1;
        if from0 < from1 {
            curr1 = from0;
            path1[i as usize] = 0 as ::core::ffi::c_int;
        } else {
            curr1 = from1;
            path1[i as usize] = 1 as ::core::ffi::c_int;
        }
        cost0 = curr0
            + crate::sys::rt::abs(
                metric[i as usize]
                    - tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
                        + 2 as ::core::ffi::c_int * tf_select
                        + 0 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int,
            );
        cost1 = curr1
            + crate::sys::rt::abs(
                metric[i as usize]
                    - tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
                        + 2 as ::core::ffi::c_int * tf_select
                        + 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int,
            );
        i += 1;
    }
    tf_res[(len - 1 as ::core::ffi::c_int) as usize] = if cost0 < cost1 {
        0 as ::core::ffi::c_int
    } else {
        1 as ::core::ffi::c_int
    };
    i = len - 2 as ::core::ffi::c_int;
    while i >= 0 as ::core::ffi::c_int {
        if tf_res[(i + 1 as ::core::ffi::c_int) as usize] == 1 as ::core::ffi::c_int {
            tf_res[i as usize] = path1[(i + 1 as ::core::ffi::c_int) as usize];
        } else {
            tf_res[i as usize] = path0[(i + 1 as ::core::ffi::c_int) as usize];
        }
        i -= 1;
    }
    return tf_select;
}
fn tf_encode(
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    isTransient: ::core::ffi::c_int,
    tf_res: &mut [::core::ffi::c_int],
    LM: ::core::ffi::c_int,
    mut tf_select: ::core::ffi::c_int,
    enc: &mut ec_enc,
) {
    let mut curr: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut tf_select_rsv: ::core::ffi::c_int = 0;
    let mut tf_changed: ::core::ffi::c_int = 0;
    let mut logp: ::core::ffi::c_int = 0;
    let mut budget: celt_uint32 = 0;
    let mut tell: celt_uint32 = 0;
    budget = enc.storage.wrapping_mul(8 as celt_uint32);
    tell = ec_tell(&*enc) as celt_uint32;
    logp = if isTransient != 0 {
        2 as ::core::ffi::c_int
    } else {
        4 as ::core::ffi::c_int
    };
    tf_select_rsv = (LM > 0 as ::core::ffi::c_int
        && tell.wrapping_add(logp as celt_uint32).wrapping_add(1 as celt_uint32)
            <= budget) as ::core::ffi::c_int;
    budget = budget.wrapping_sub(tf_select_rsv as celt_uint32);
    tf_changed = 0 as ::core::ffi::c_int;
    curr = tf_changed;
    i = start;
    while i < end {
        if tell.wrapping_add(logp as celt_uint32) <= budget {
            ec_enc_bit_logp(
                enc,
                tf_res[i as usize] ^ curr,
                logp as ::core::ffi::c_uint,
            );
            tell = ec_tell(&*enc) as celt_uint32;
            curr = tf_res[i as usize];
            tf_changed |= curr;
        } else {
            tf_res[i as usize] = curr;
        }
        logp = if isTransient != 0 {
            4 as ::core::ffi::c_int
        } else {
            5 as ::core::ffi::c_int
        };
        i += 1;
    }
    if tf_select_rsv != 0
        && tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
            + 0 as ::core::ffi::c_int + tf_changed) as usize] as ::core::ffi::c_int
            != tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
                + 2 as ::core::ffi::c_int + tf_changed) as usize] as ::core::ffi::c_int
    {
        ec_enc_bit_logp(enc, tf_select, 1 as ::core::ffi::c_uint);
    } else {
        tf_select = 0 as ::core::ffi::c_int;
    }
    i = start;
    while i < end {
        tf_res[i as usize] = tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
            + 2 as ::core::ffi::c_int * tf_select + tf_res[i as usize]) as usize]
            as ::core::ffi::c_int;
        i += 1;
    }
}
fn tf_decode(
    start: ::core::ffi::c_int,
    end: ::core::ffi::c_int,
    isTransient: ::core::ffi::c_int,
    tf_res: &mut [::core::ffi::c_int],
    LM: ::core::ffi::c_int,
    dec: &mut ec_dec,
) {
    let mut i: ::core::ffi::c_int = 0;
    let mut curr: ::core::ffi::c_int = 0;
    let mut tf_select: ::core::ffi::c_int = 0;
    let mut tf_select_rsv: ::core::ffi::c_int = 0;
    let mut tf_changed: ::core::ffi::c_int = 0;
    let mut logp: ::core::ffi::c_int = 0;
    let mut budget: celt_uint32 = 0;
    let mut tell: celt_uint32 = 0;
    budget = dec.storage.wrapping_mul(8 as celt_uint32);
    tell = ec_tell(&*dec) as celt_uint32;
    logp = if isTransient != 0 {
        2 as ::core::ffi::c_int
    } else {
        4 as ::core::ffi::c_int
    };
    tf_select_rsv = (LM > 0 as ::core::ffi::c_int
        && tell.wrapping_add(logp as celt_uint32).wrapping_add(1 as celt_uint32)
            <= budget) as ::core::ffi::c_int;
    budget = budget.wrapping_sub(tf_select_rsv as celt_uint32);
    curr = 0 as ::core::ffi::c_int;
    tf_changed = curr;
    i = start;
    while i < end {
        if tell.wrapping_add(logp as celt_uint32) <= budget {
            curr ^= ec_dec_bit_logp(dec, logp as ::core::ffi::c_uint);
            tell = ec_tell(&*dec) as celt_uint32;
            tf_changed |= curr;
        }
        tf_res[i as usize] = curr;
        logp = if isTransient != 0 {
            4 as ::core::ffi::c_int
        } else {
            5 as ::core::ffi::c_int
        };
        i += 1;
    }
    tf_select = 0 as ::core::ffi::c_int;
    if tf_select_rsv != 0
        && tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
            + 0 as ::core::ffi::c_int + tf_changed) as usize] as ::core::ffi::c_int
            != tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
                + 2 as ::core::ffi::c_int + tf_changed) as usize] as ::core::ffi::c_int
    {
        tf_select = ec_dec_bit_logp(dec, 1 as ::core::ffi::c_uint);
    }
    i = start;
    while i < end {
        tf_res[i as usize] = tf_select_table[LM as usize][(4 as ::core::ffi::c_int * isTransient
            + 2 as ::core::ffi::c_int * tf_select + tf_res[i as usize]) as usize]
            as ::core::ffi::c_int;
        i += 1;
    }
}
fn init_caps(
    m: &CELTMode,
    cap: &mut [::core::ffi::c_int],
    LM: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
) {
    let mut i: ::core::ffi::c_int = 0;
    i = 0 as ::core::ffi::c_int;
    while i < m.nbEBands {
        let N: ::core::ffi::c_int = (m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int
            - m.eBands[i as usize] as ::core::ffi::c_int) << LM;
        cap[i as usize] = (m.cache.caps[(m.nbEBands
            * (2 as ::core::ffi::c_int * LM + C - 1 as ::core::ffi::c_int)
            + i) as usize] as ::core::ffi::c_int
            + 64 as ::core::ffi::c_int) * C * N
            >> 2 as ::core::ffi::c_int;
        i += 1;
    }
}
fn alloc_trim_analysis(
    m: &CELTMode,
    X: &[celt_norm],
    bandLogE: &[celt_word16],
    end: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
    C: ::core::ffi::c_int,
    N0: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut diff: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
    let mut c: ::core::ffi::c_int = 0;
    let mut trim_index: ::core::ffi::c_int = 5 as ::core::ffi::c_int;
    if C == 2 as ::core::ffi::c_int {
        let mut sum: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
        i = 0 as ::core::ffi::c_int;
        while i < 8 as ::core::ffi::c_int {
            let mut partial: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
            let mut j: ::core::ffi::c_int =
                (m.eBands[i as usize] as ::core::ffi::c_int) << LM;
            while j < (m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
                as ::core::ffi::c_int) << LM
            {
                partial = partial
                    + X[j as usize] * X[(N0 + j) as usize];
                j += 1;
            }
            sum = (sum as celt_word32 + partial) as celt_word16;
            i += 1;
        }
        sum = 1.0f32 / 8 as ::core::ffi::c_int as celt_word16 * sum;
        if sum > 0.995f32 {
            trim_index -= 4 as ::core::ffi::c_int;
        } else if sum > 0.92f32 {
            trim_index -= 3 as ::core::ffi::c_int;
        } else if sum > 0.85f32 {
            trim_index -= 2 as ::core::ffi::c_int;
        } else if sum > 0.8f32 {
            trim_index -= 1 as ::core::ffi::c_int;
        }
    }
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < end - 1 as ::core::ffi::c_int {
            diff += (bandLogE[(i + c * m.nbEBands) as usize]
                * (2 as ::core::ffi::c_int + 2 as ::core::ffi::c_int * i - m.nbEBands)
                    as celt_int32 as celt_word16) as ::core::ffi::c_float;
            i += 1;
        }
        c += 1;
        if !(c < 0 as ::core::ffi::c_int) {
            break;
        }
    }
    diff /= (C * (end - 1 as ::core::ffi::c_int)) as celt_word32;
    if diff > 2.0f32 {
        trim_index -= 1;
    }
    if diff > 8.0f32 {
        trim_index -= 1;
    }
    if diff < -4.0f32 {
        trim_index += 1;
    }
    if diff < -10.0f32 {
        trim_index += 1;
    }
    if trim_index < 0 as ::core::ffi::c_int {
        trim_index = 0 as ::core::ffi::c_int;
    }
    if trim_index > 10 as ::core::ffi::c_int {
        trim_index = 10 as ::core::ffi::c_int;
    }
    return trim_index;
}
fn stereo_analysis(
    m: &CELTMode,
    X: &[celt_norm],
    LM: ::core::ffi::c_int,
    N0: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut i: ::core::ffi::c_int = 0;
    let mut thetas: ::core::ffi::c_int = 0;
    let mut sumLR: celt_word32 = EPSILON;
    let mut sumMS: celt_word32 = EPSILON;
    i = 0 as ::core::ffi::c_int;
    while i < 13 as ::core::ffi::c_int {
        let mut j: ::core::ffi::c_int =
            (m.eBands[i as usize] as ::core::ffi::c_int) << LM;
        while j < (m.eBands[(i + 1 as ::core::ffi::c_int) as usize]
            as ::core::ffi::c_int) << LM
        {
            let L: celt_word16 = X[j as usize] as celt_word16;
            let R: celt_word16 = X[(N0 + j) as usize] as celt_word16;
            let M: celt_word16 = L + R;
            let S: celt_word16 = L - R;
            sumLR += ((if L < 0 as ::core::ffi::c_int as celt_word16 { -L } else { L })
                + (if R < 0 as ::core::ffi::c_int as celt_word16 { -R } else { R }))
                as ::core::ffi::c_float;
            sumMS += ((if M < 0 as ::core::ffi::c_int as celt_word16 { -M } else { M })
                + (if S < 0 as ::core::ffi::c_int as celt_word16 { -S } else { S }))
                as ::core::ffi::c_float;
            j += 1;
        }
        i += 1;
    }
    sumMS = 0.707107f32 * sumMS;
    thetas = 13 as ::core::ffi::c_int;
    if LM <= 1 as ::core::ffi::c_int {
        thetas -= 8 as ::core::ffi::c_int;
    }
    return ((((m.eBands[13 as ::core::ffi::c_int as usize] as ::core::ffi::c_int)
        << (LM + 1 as ::core::ffi::c_int)) + thetas) as celt_word32 * sumMS
        > ((m.eBands[13 as ::core::ffi::c_int as usize] as ::core::ffi::c_int)
            << (LM + 1 as ::core::ffi::c_int)) as celt_word32 * sumLR)
        as ::core::ffi::c_int;
}
fn celt_encode_with_ec_float(
    st: &mut CELTEncoder,
    pcm: &[celt_sig],
    mut frame_size: ::core::ffi::c_int,
    mut compressed: &mut [u8],
    mut nbCompressedBytes: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let requested_bytes = nbCompressedBytes;
    let mode = &st.mode;
    let mut i: ::core::ffi::c_int = 0;
    let mut c: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    let mut bits: celt_int32 = 0;
    let mut _enc: ec_enc = ec_ctx {
        buf: Vec::new(),
        storage: 0,
        end_offs: 0,
        end_window: 0,
        nend_bits: 0,
        nbits_total: 0,
        offs: 0,
        rng: 0,
        val: 0,
        ext: 0,
        rem: 0,
        error: 0,
    };
    let mut shortBlocks: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut isTransient: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let resynth: ::core::ffi::c_int = 0;
    let CC: ::core::ffi::c_int = st.channels;
    let C: ::core::ffi::c_int = st.stream_channels;
    let mut LM: ::core::ffi::c_int = 0;
    let mut M: ::core::ffi::c_int = 0;
    let mut tf_select: ::core::ffi::c_int = 0;
    let mut nbFilledBytes: ::core::ffi::c_int = 0;
    let mut nbAvailableBytes: ::core::ffi::c_int = 0;
    let mut effEnd: ::core::ffi::c_int = 0;
    let mut codedBands: ::core::ffi::c_int = 0;
    let mut tf_sum: ::core::ffi::c_int = 0;
    let mut alloc_trim: ::core::ffi::c_int = 0;
    let mut pitch_index: ::core::ffi::c_int = COMBFILTER_MINPERIOD;
    let mut gain1: celt_word16 = 0 as ::core::ffi::c_int as celt_word16;
    let mut intensity: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut dual_stereo: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut effectiveBytes: ::core::ffi::c_int = 0;
    let mut pf_threshold: celt_word16 = 0.;
    let mut dynalloc_logp: ::core::ffi::c_int = 0;
    let mut vbr_rate: celt_int32 = 0;
    let mut total_bits: celt_int32 = 0;
    let mut total_boost: celt_int32 = 0;
    let mut balance: celt_int32 = 0;
    let mut tell: celt_int32 = 0;
    let mut prefilter_tapset: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut pf_on: ::core::ffi::c_int = 0;
    let mut anti_collapse_rsv: ::core::ffi::c_int = 0;
    let mut anti_collapse_on: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut silence: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    if nbCompressedBytes < 2 as ::core::ffi::c_int
        || (st.channels > 0
            && frame_size > 0
            && pcm.len() < (st.channels as usize).saturating_mul(frame_size as usize))
    {
        return CELT_BAD_ARG;
    }
    frame_size *= st.upsample;
    LM = 0 as ::core::ffi::c_int;
    while LM <= mode.maxLM {
        if mode.shortMdctSize << LM == frame_size {
            break;
        }
        LM += 1;
    }
    if LM > mode.maxLM {
        return CELT_BAD_ARG;
    }
    M = (1 as ::core::ffi::c_int) << LM;
    N = M * mode.shortMdctSize;
    let overlap = st.overlap;
    let prefilter_base = (CC * overlap) as usize;
    let oldband_base = (CC * (2 as ::core::ffi::c_int * overlap + COMBFILTER_MAXPERIOD))
        as usize;
    let nb_ebands = mode.nbEBands;
    let oldband_len = (CC * nb_ebands) as usize;
    let oldlog_base = oldband_base + oldband_len;
    let oldlog2_base = oldlog_base + oldband_len;
    tell = 1 as ::core::ffi::c_int as celt_int32;
    nbFilledBytes = 0 as ::core::ffi::c_int;
    if st.signalling != 0 {
        let tmp: ::core::ffi::c_int = (mode.effEBands - st.end) >> 1 as ::core::ffi::c_int;
        st.end = if 1 as ::core::ffi::c_int > mode.effEBands - tmp {
            1 as ::core::ffi::c_int
        } else {
            mode.effEBands - tmp
        };
        compressed[0] = (tmp << 5 as ::core::ffi::c_int) as ::core::ffi::c_uchar;
        compressed[0] = (compressed[0] as ::core::ffi::c_int
            | LM << 3 as ::core::ffi::c_int) as ::core::ffi::c_uchar;
        compressed[0] = (compressed[0] as ::core::ffi::c_int
            | ((C == 2 as ::core::ffi::c_int) as ::core::ffi::c_int)
                << 2 as ::core::ffi::c_int) as ::core::ffi::c_uchar;
        if mode.Fs == 48000 as celt_int32
            && mode.shortMdctSize == 120 as ::core::ffi::c_int
        {
            let c0: ::core::ffi::c_int = toOpus(compressed[0]);
            if c0 < 0 as ::core::ffi::c_int {
                return CELT_BAD_ARG;
            }
            compressed[0] = c0 as ::core::ffi::c_uchar;
        }
        compressed = &mut compressed[1..];
        nbCompressedBytes -= 1;
    }
    nbCompressedBytes = if nbCompressedBytes < 1275 as ::core::ffi::c_int {
        nbCompressedBytes
    } else {
        1275 as ::core::ffi::c_int
    };
    nbAvailableBytes = nbCompressedBytes - nbFilledBytes;
    if st.vbr != 0 {
        let den: celt_int32 = mode.Fs >> BITRES;
        vbr_rate = (st.bitrate * frame_size as celt_int32
            + (den >> 1 as ::core::ffi::c_int)) / den;
        if st.signalling != 0 {
            vbr_rate = (vbr_rate as ::core::ffi::c_int
                - ((8 as ::core::ffi::c_int) << BITRES)) as celt_int32;
        }
        effectiveBytes = (vbr_rate >> 3 as ::core::ffi::c_int + BITRES)
            as ::core::ffi::c_int;
    } else {
        let mut tmp_0: celt_int32 = 0;
        vbr_rate = 0 as ::core::ffi::c_int as celt_int32;
        tmp_0 = st.bitrate * frame_size as celt_int32;
        if tell > 1 as celt_int32 {
            tmp_0 += tell;
        }
        nbCompressedBytes = (if 2 as celt_int32
            > (if (nbCompressedBytes as celt_int32)
                < (tmp_0 + 4 as celt_int32 * mode.Fs) / (8 as celt_int32 * mode.Fs)
                    - ((st.signalling != 0) as ::core::ffi::c_int)
            {
                nbCompressedBytes as celt_int32
            } else {
                (tmp_0 + 4 as celt_int32 * mode.Fs) / (8 as celt_int32 * mode.Fs)
                    - ((st.signalling != 0) as ::core::ffi::c_int)
            })
        {
            2 as celt_int32
        } else if (nbCompressedBytes as celt_int32)
            < (tmp_0 + 4 as celt_int32 * mode.Fs) / (8 as celt_int32 * mode.Fs)
                - ((st.signalling != 0) as ::core::ffi::c_int)
        {
            nbCompressedBytes as celt_int32
        } else {
            (tmp_0 + 4 as celt_int32 * mode.Fs) / (8 as celt_int32 * mode.Fs)
                - ((st.signalling != 0) as ::core::ffi::c_int)
        }) as ::core::ffi::c_int;
        effectiveBytes = nbCompressedBytes;
    }
    if nbCompressedBytes < 0
        || nbCompressedBytes as usize > compressed.len()
        || nbCompressedBytes + ((st.signalling != 0) as ::core::ffi::c_int) > requested_bytes
    {
        return CELT_BUFFER_TOO_SMALL;
    }
    ec_enc_init(&mut _enc, nbCompressedBytes as celt_uint32);
    if vbr_rate > 0 as celt_int32 {
        if st.constrained_vbr != 0 {
            let mut vbr_bound: celt_int32 = 0;
            let mut max_allowed: celt_int32 = 0;
            vbr_bound = vbr_rate;
            max_allowed = if (if (if tell == 1 as celt_int32 {
                2 as celt_int32
            } else {
                0 as celt_int32
            })
                > vbr_rate + vbr_bound - st.vbr_reservoir
                    >> 3 as ::core::ffi::c_int + 3 as ::core::ffi::c_int
            {
                (if tell == 1 as celt_int32 { 2 as celt_int32 } else { 0 as celt_int32 })
            } else {
                vbr_rate + vbr_bound - st.vbr_reservoir
                    >> 3 as ::core::ffi::c_int + 3 as ::core::ffi::c_int
            }) < nbAvailableBytes as celt_int32
            {
                if (if tell == 1 as celt_int32 {
                    2 as celt_int32
                } else {
                    0 as celt_int32
                })
                    > vbr_rate + vbr_bound - st.vbr_reservoir
                        >> 3 as ::core::ffi::c_int + 3 as ::core::ffi::c_int
                {
                    if tell == 1 as celt_int32 {
                        2 as celt_int32
                    } else {
                        0 as celt_int32
                    }
                } else {
                    vbr_rate + vbr_bound - st.vbr_reservoir
                        >> 3 as ::core::ffi::c_int + 3 as ::core::ffi::c_int
                }
            } else {
                nbAvailableBytes as celt_int32
            };
            if max_allowed < nbAvailableBytes as celt_int32 {
                nbCompressedBytes = (nbFilledBytes as celt_int32 + max_allowed)
                    as ::core::ffi::c_int;
                nbAvailableBytes = max_allowed as ::core::ffi::c_int;
                ec_enc_shrink(&mut _enc, nbCompressedBytes as celt_uint32);
            }
        }
    }
    total_bits = (nbCompressedBytes * 8 as ::core::ffi::c_int) as celt_int32;
    effEnd = st.end;
    if effEnd > mode.effEBands {
        effEnd = mode.effEBands;
    }
    let vla = (CC * (N + overlap)) as usize;
    let mut in_0: Vec<celt_sig> = vec![0.; vla];
    let vla_0 = (CC * (N + 1024 as ::core::ffi::c_int)) as usize;
    let mut _pre: Vec<celt_sig> = vec![0.; vla_0];
    silence = 1 as ::core::ffi::c_int;
    c = 0 as ::core::ffi::c_int;
    loop {
        let mut count: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
        let mut pcmp_idx: usize = c as usize;
        let ch_in_base = (c * (N + overlap)) as usize;
        i = 0 as ::core::ffi::c_int;
        while i < N {
            let mut x: celt_sig = 0.;
            x = (pcm[pcmp_idx] * CELT_SIG_SCALE) as celt_sig;
            if st.clip != 0 {
                x = (if -65536.0f32
                    > (if 65536.0f32 < x {
                        65536.0f32
                    } else {
                        x as ::core::ffi::c_float
                    })
                {
                    -65536.0f32
                } else if 65536.0f32 < x {
                    65536.0f32
                } else {
                    x as ::core::ffi::c_float
                }) as celt_sig;
            }
            count += 1;
            if count == st.upsample {
                count = 0 as ::core::ffi::c_int;
                pcmp_idx += CC as usize;
            } else {
                x = 0 as ::core::ffi::c_int as celt_sig;
            }
            let tmp_1: celt_sig = (mode.preemph[2 as ::core::ffi::c_int as usize] * x)
                as celt_sig;
            let inp_idx = ch_in_base + overlap as usize + i as usize;
            in_0[inp_idx] =
                (tmp_1 as celt_word32 + st.preemph_memE[c as usize]) as celt_sig;
            st.preemph_memE[c as usize] = (mode.preemph[1 as ::core::ffi::c_int as usize]
                * in_0[inp_idx]
                - mode.preemph[0 as ::core::ffi::c_int as usize] * tmp_1)
                as celt_word32;
            silence = (silence != 0 && in_0[inp_idx] == 0 as ::core::ffi::c_int as celt_sig)
                as ::core::ffi::c_int;
            i += 1;
        }
        let pre_ch_base = (c * (N + COMBFILTER_MAXPERIOD)) as usize;
        let pre_ch_len = (N + COMBFILTER_MAXPERIOD) as usize;
        _pre[pre_ch_base..pre_ch_base + 1024 as usize].copy_from_slice(
            &st.in_mem[prefilter_base + (c * 1024 as ::core::ffi::c_int) as usize
                .. prefilter_base + (c * 1024 as ::core::ffi::c_int) as usize + 1024 as usize],
        );
        _pre[pre_ch_base + 1024 as usize
            .. pre_ch_base + 1024 as usize + N as usize]
            .copy_from_slice(
                &in_0[ch_in_base + overlap as usize
                    .. ch_in_base + overlap as usize + N as usize],
            );
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    if tell == 1 as celt_int32 {
        ec_enc_bit_logp(&mut _enc, silence, 15 as ::core::ffi::c_uint);
    } else {
        silence = 0 as ::core::ffi::c_int;
    }
    if silence != 0 {
        if vbr_rate > 0 as celt_int32 {
            nbCompressedBytes = if nbCompressedBytes
                < nbFilledBytes + 2 as ::core::ffi::c_int
            {
                nbCompressedBytes
            } else {
                nbFilledBytes + 2 as ::core::ffi::c_int
            };
            effectiveBytes = nbCompressedBytes;
            total_bits = (nbCompressedBytes * 8 as ::core::ffi::c_int) as celt_int32;
            nbAvailableBytes = 2 as ::core::ffi::c_int;
            ec_enc_shrink(&mut _enc, nbCompressedBytes as celt_uint32);
        }
        tell = (nbCompressedBytes * 8 as ::core::ffi::c_int) as celt_int32;
        _enc.nbits_total +=
            (tell - ec_tell(&_enc) as celt_int32) as ::core::ffi::c_int;
    }
    if nbAvailableBytes > 12 as ::core::ffi::c_int * C
        && st.start == 0 as ::core::ffi::c_int && silence == 0
        && st.disable_pf == 0 && st.complexity >= 5 as ::core::ffi::c_int
    {
        let vla_1 = (1024 as ::core::ffi::c_int + N >> 1 as ::core::ffi::c_int) as usize;
        let mut pitch_buf: Vec<celt_word16> = vec![0.; vla_1];
        {
            let mut pre_slices: Vec<&[celt_sig]> = Vec::with_capacity(CC as usize);
            for ch in 0..CC {
                let b = (ch * (N + COMBFILTER_MAXPERIOD)) as usize;
                let l = (N + COMBFILTER_MAXPERIOD) as usize;
                pre_slices.push(&_pre[b..b + l]);
            }
            pitch_downsample(
                &pre_slices,
                &mut pitch_buf,
                COMBFILTER_MAXPERIOD + N,
                CC,
            );
        }
        pitch_search(
            &pitch_buf[(COMBFILTER_MAXPERIOD >> 1 as ::core::ffi::c_int) as usize..],
            &pitch_buf,
            N,
            COMBFILTER_MAXPERIOD - COMBFILTER_MINPERIOD,
            &mut pitch_index,
        );
        pitch_index = COMBFILTER_MAXPERIOD - pitch_index;
        gain1 = remove_doubling(
            &pitch_buf,
            COMBFILTER_MAXPERIOD,
            COMBFILTER_MINPERIOD,
            N,
            &mut pitch_index,
            st.prefilter_period,
            st.prefilter_gain,
        );
        if pitch_index > COMBFILTER_MAXPERIOD - 2 as ::core::ffi::c_int {
            pitch_index = COMBFILTER_MAXPERIOD - 2 as ::core::ffi::c_int;
        }
        gain1 = 0.7f32 * gain1;
        if st.loss_rate > 2 as ::core::ffi::c_int {
            gain1 = 0.5f32 * gain1;
        }
        if st.loss_rate > 4 as ::core::ffi::c_int {
            gain1 = 0.5f32 * gain1;
        }
        if st.loss_rate > 8 as ::core::ffi::c_int {
            gain1 = 0 as ::core::ffi::c_int as celt_word16;
        }
        prefilter_tapset = st.tapset_decision;
    } else {
        gain1 = 0 as ::core::ffi::c_int as celt_word16;
    }
    pf_threshold = 0.2f32 as celt_word16;
    if crate::sys::rt::abs(pitch_index - st.prefilter_period) * 10 as ::core::ffi::c_int > pitch_index
    {
        pf_threshold += 0.2f32;
    }
    if nbAvailableBytes < 25 as ::core::ffi::c_int {
        pf_threshold += 0.1f32;
    }
    if nbAvailableBytes < 35 as ::core::ffi::c_int {
        pf_threshold += 0.1f32;
    }
    if st.prefilter_gain > 0.4f32 {
        pf_threshold -= 0.1f32;
    }
    if st.prefilter_gain > 0.55f32 {
        pf_threshold -= 0.1f32;
    }
    pf_threshold = (if pf_threshold > 0.2f32 {
        pf_threshold as ::core::ffi::c_float
    } else {
        0.2f32
    }) as celt_word16;
    if gain1 < pf_threshold {
        if st.start == 0 as ::core::ffi::c_int
            && tell + 16 as celt_int32 <= total_bits
        {
            ec_enc_bit_logp(&mut _enc, 0 as ::core::ffi::c_int, 1 as ::core::ffi::c_uint);
        }
        gain1 = 0 as ::core::ffi::c_int as celt_word16;
        pf_on = 0 as ::core::ffi::c_int;
    } else {
        let mut qg: ::core::ffi::c_int = 0;
        let mut octave: ::core::ffi::c_int = 0;
        if (if gain1 - st.prefilter_gain < 0 as ::core::ffi::c_int as celt_word16 {
            -(gain1 - st.prefilter_gain)
        } else {
            gain1 - st.prefilter_gain
        }) < 0.1f32
        {
            gain1 = st.prefilter_gain;
        }
        qg = (crate::sys::rt::floor(
            0.5f64
                + (gain1 * 32 as ::core::ffi::c_int as celt_word16
                    / 3 as ::core::ffi::c_int as celt_word16) as ::core::ffi::c_double,
        ) - 1 as ::core::ffi::c_int as ::core::ffi::c_double) as ::core::ffi::c_int;
        qg = if 0 as ::core::ffi::c_int
            > (if (7 as ::core::ffi::c_int) < qg { 7 as ::core::ffi::c_int } else { qg })
        {
            0 as ::core::ffi::c_int
        } else if (7 as ::core::ffi::c_int) < qg {
            7 as ::core::ffi::c_int
        } else {
            qg
        };
        ec_enc_bit_logp(&mut _enc, 1 as ::core::ffi::c_int, 1 as ::core::ffi::c_uint);
        pitch_index += 1 as ::core::ffi::c_int;
        octave = EC_CLZ0 - (pitch_index as ::core::ffi::c_uint).leading_zeros() as i32
            - 5 as ::core::ffi::c_int;
        ec_enc_uint(&mut _enc, octave as celt_uint32, 6 as celt_uint32);
        ec_enc_bits(
            &mut _enc,
            (pitch_index - ((16 as ::core::ffi::c_int) << octave)) as celt_uint32,
            (4 as ::core::ffi::c_int + octave) as ::core::ffi::c_uint,
        );
        pitch_index -= 1 as ::core::ffi::c_int;
        ec_enc_bits(&mut _enc, qg as celt_uint32, 3 as ::core::ffi::c_uint);
        if ec_tell(&_enc) as celt_int32 + 2 as celt_int32 <= total_bits {
            ec_enc_icdf(
                &mut _enc,
                prefilter_tapset,
                &tapset_icdf,
                2 as ::core::ffi::c_uint,
            );
        } else {
            prefilter_tapset = 0 as ::core::ffi::c_int;
        }
        gain1 = (0.09375f32 * (qg + 1 as ::core::ffi::c_int) as ::core::ffi::c_float)
            as celt_word16;
        pf_on = 1 as ::core::ffi::c_int;
    }
    c = 0 as ::core::ffi::c_int;
    loop {
        let offset: ::core::ffi::c_int = mode.shortMdctSize - mode.overlap;
        st.prefilter_period = if st.prefilter_period > 15 as ::core::ffi::c_int {
            st.prefilter_period
        } else {
            15 as ::core::ffi::c_int
        };
        let ch_in_base = (c * (N + st.overlap)) as usize;
        let pre_ch_base = (c * (N + COMBFILTER_MAXPERIOD)) as usize;
        let pre_ch_len = (N + COMBFILTER_MAXPERIOD) as usize;
        in_0[ch_in_base..ch_in_base + st.overlap as usize].copy_from_slice(
            &st.in_mem[(c * st.overlap) as usize
                ..(c * st.overlap) as usize + st.overlap as usize],
        );
        let pre_ch = &_pre[pre_ch_base..pre_ch_base + pre_ch_len];
        if offset != 0 {
            let y_start = ch_in_base + st.overlap as usize;
            comb_filter(
                &mut in_0[y_start..],
                0,
                Some(pre_ch),
                COMBFILTER_MAXPERIOD as usize,
                st.prefilter_period,
                st.prefilter_period,
                offset,
                -st.prefilter_gain,
                -st.prefilter_gain,
                st.prefilter_tapset,
                st.prefilter_tapset,
                &[],
                0 as ::core::ffi::c_int,
            );
        }
        let y2_start = ch_in_base + st.overlap as usize + offset as usize;
        comb_filter(
            &mut in_0[y2_start..],
            0,
            Some(pre_ch),
            (COMBFILTER_MAXPERIOD + offset) as usize,
            st.prefilter_period,
            pitch_index,
            N - offset,
            -st.prefilter_gain,
            -gain1,
            st.prefilter_tapset,
            prefilter_tapset,
            &mode.window,
            mode.overlap,
        );
        st.in_mem[(c * st.overlap) as usize..(c * st.overlap) as usize + st.overlap as usize]
            .copy_from_slice(
                &in_0[ch_in_base + N as usize
                    .. ch_in_base + N as usize + st.overlap as usize],
            );
        let pbase = prefilter_base + (c * 1024 as ::core::ffi::c_int) as usize;
        if N > COMBFILTER_MAXPERIOD {
            st.in_mem[pbase..pbase + 1024 as usize].copy_from_slice(
                &_pre[pre_ch_base + N as usize..pre_ch_base + N as usize + 1024 as usize],
            );
        } else {
            let n = N as usize;
            st.in_mem.copy_within(pbase + n..pbase + 1024 as usize, pbase);
            st.in_mem[pbase + 1024 as usize - n..pbase + 1024 as usize].copy_from_slice(
                &_pre[pre_ch_base + 1024 as usize..pre_ch_base + 1024 as usize + n],
            );
        }
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    isTransient = 0 as ::core::ffi::c_int;
    shortBlocks = 0 as ::core::ffi::c_int;
    if LM > 0 as ::core::ffi::c_int
        && ec_tell(&_enc) as celt_int32 + 3 as celt_int32 <= total_bits
    {
        if st.complexity > 1 as ::core::ffi::c_int {
            isTransient = transient_analysis(
                &in_0,
                N + st.overlap,
                CC,
                st.overlap,
            );
            if isTransient != 0 {
                shortBlocks = M;
            }
        }
        ec_enc_bit_logp(&mut _enc, isTransient, 3 as ::core::ffi::c_uint);
    }
    let vla_2 = (CC * N) as usize;
    let mut freq: Vec<celt_sig> = vec![0.; vla_2];
    let vla_3 = (mode.nbEBands * CC) as usize;
    let mut bandE: Vec<celt_ener> = vec![0.; vla_3];
    let vla_4 = (mode.nbEBands * CC) as usize;
    let mut bandLogE: Vec<celt_word16> = vec![0.; vla_4];
    compute_mdcts(mode, shortBlocks, &in_0, &mut freq, CC, LM);
    if CC == 2 as ::core::ffi::c_int && C == 1 as ::core::ffi::c_int {
        i = 0 as ::core::ffi::c_int;
        while i < N {
            freq[i as usize] = 0.5f32 * freq[i as usize]
                + 0.5f32 * freq[(N + i) as usize];
            i += 1;
        }
    }
    if st.upsample != 1 as ::core::ffi::c_int {
        c = 0 as ::core::ffi::c_int;
        loop {
            let bound: ::core::ffi::c_int = N / st.upsample;
            i = 0 as ::core::ffi::c_int;
            while i < bound {
                freq[(c * N + i) as usize] *= st.upsample as celt_sig;
                i += 1;
            }
            while i < N {
                freq[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_sig;
                i += 1;
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
    }
    let vla_5 = (C * N) as usize;
    let mut X: Vec<celt_norm> = vec![0.; vla_5];
    compute_band_energies(mode, &freq, &mut bandE, effEnd, C, M);
    amp2Log2(mode, effEnd, st.end, &mut bandE, &mut bandLogE, C);
    normalise_bands(mode, &freq, &mut X, &bandE, effEnd, C, M);
    let vla_6 = mode.nbEBands as usize;
    let mut tf_res: Vec<::core::ffi::c_int> = vec![0; vla_6];
    tf_select = tf_analysis(
        mode,
        &bandLogE,
        &st.in_mem[oldband_base..oldband_base + oldband_len],
        effEnd,
        C,
        isTransient,
        &mut tf_res,
        effectiveBytes,
        &X,
        N,
        LM,
        &mut tf_sum,
    );
    i = effEnd;
    while i < st.end {
        tf_res[i as usize] = tf_res[(effEnd - 1 as ::core::ffi::c_int) as usize];
        i += 1;
    }
    let vla_7 = (C * mode.nbEBands) as usize;
    let mut error: Vec<celt_word16> = vec![0.; vla_7];
    let mut delayedIntra = st.delayedIntra;
    quant_coarse_energy(
        mode,
        st.start,
        st.end,
        effEnd,
        &bandLogE,
        &mut st.in_mem[oldband_base..oldband_base + oldband_len],
        total_bits as celt_uint32,
        &mut error,
        &mut _enc,
        C,
        LM,
        nbAvailableBytes,
        st.force_intra,
        &mut delayedIntra,
        ((st.complexity >= 4 as ::core::ffi::c_int) as ::core::ffi::c_int),
        st.loss_rate,
    );
    st.delayedIntra = delayedIntra;
    tf_encode(
        st.start,
        st.end,
        isTransient,
        &mut tf_res,
        LM,
        tf_select,
        &mut _enc,
    );
    st.spread_decision = SPREAD_NORMAL;
    if ec_tell(&_enc) as celt_int32 + 4 as celt_int32 <= total_bits {
        if shortBlocks != 0 || st.complexity < 3 as ::core::ffi::c_int
            || nbAvailableBytes < 10 as ::core::ffi::c_int * C
        {
            if st.complexity == 0 as ::core::ffi::c_int {
                st.spread_decision = SPREAD_NONE;
            }
        } else {
            let mut tonal_average = st.tonal_average;
            let mut hf_average = st.hf_average;
            let mut tapset_decision = st.tapset_decision;
            let sd = spreading_decision(
                mode,
                &mut X,
                &mut tonal_average,
                st.spread_decision,
                &mut hf_average,
                &mut tapset_decision,
                (pf_on != 0 && shortBlocks == 0) as ::core::ffi::c_int,
                effEnd,
                C,
                M,
            );
            st.tonal_average = tonal_average;
            st.hf_average = hf_average;
            st.tapset_decision = tapset_decision;
            st.spread_decision = sd;
        }
        ec_enc_icdf(
            &mut _enc,
            st.spread_decision,
            &spread_icdf,
            5 as ::core::ffi::c_uint,
        );
    }
    let vla_8 = mode.nbEBands as usize;
    let mut cap: Vec<::core::ffi::c_int> = vec![0; vla_8];
    let vla_9 = mode.nbEBands as usize;
    let mut offsets: Vec<::core::ffi::c_int> = vec![0; vla_9];
    init_caps(mode, &mut cap, LM, C);
    i = 0 as ::core::ffi::c_int;
    while i < mode.nbEBands {
        offsets[i as usize] = 0 as ::core::ffi::c_int;
        i += 1;
    }
    if effectiveBytes > 50 as ::core::ffi::c_int && LM >= 1 as ::core::ffi::c_int {
        let mut t1: ::core::ffi::c_int = 0;
        let mut t2: ::core::ffi::c_int = 0;
        if LM <= 1 as ::core::ffi::c_int {
            t1 = 3 as ::core::ffi::c_int;
            t2 = 5 as ::core::ffi::c_int;
        } else {
            t1 = 2 as ::core::ffi::c_int;
            t2 = 4 as ::core::ffi::c_int;
        }
        i = st.start + 1 as ::core::ffi::c_int;
        while i < st.end - 1 as ::core::ffi::c_int {
            let mut d2: celt_word32 = 0.;
            d2 = (2 as ::core::ffi::c_int as celt_word16
                * bandLogE[i as usize]
                - bandLogE[(i - 1 as ::core::ffi::c_int) as usize]
                - bandLogE[(i + 1 as ::core::ffi::c_int) as usize])
                as celt_word32;
            if C == 2 as ::core::ffi::c_int {
                d2 = (0.5f32
                    * (d2 as celt_word16
                        + 2 as ::core::ffi::c_int as celt_word16
                            * bandLogE[(i + mode.nbEBands) as usize]
                        - bandLogE[(i - 1 as ::core::ffi::c_int + mode.nbEBands) as usize]
                        - bandLogE[(i + 1 as ::core::ffi::c_int + mode.nbEBands) as usize]))
                    as celt_word32;
            }
            if d2 > t1 as celt_word32 {
                offsets[i as usize] += 1 as ::core::ffi::c_int;
            }
            if d2 > t2 as celt_word32 {
                offsets[i as usize] += 1 as ::core::ffi::c_int;
            }
            i += 1;
        }
    }
    dynalloc_logp = 6 as ::core::ffi::c_int;
    total_bits <<= BITRES;
    total_boost = 0 as ::core::ffi::c_int as celt_int32;
    tell = ec_tell_frac(&_enc) as celt_int32;
    i = st.start;
    while i < st.end {
        let mut width: ::core::ffi::c_int = 0;
        let mut quanta: ::core::ffi::c_int = 0;
        let mut dynalloc_loop_logp: ::core::ffi::c_int = 0;
        let mut boost: ::core::ffi::c_int = 0;
        let mut j: ::core::ffi::c_int = 0;
        width = C
            * (mode.eBands[(i + 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
                - mode.eBands[i as usize] as ::core::ffi::c_int) << LM;
        quanta = if (width << 3 as ::core::ffi::c_int)
            < (if (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int > width {
                (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int
            } else {
                width
            })
        {
            width << 3 as ::core::ffi::c_int
        } else if (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int > width {
            (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int
        } else {
            width
        };
        dynalloc_loop_logp = dynalloc_logp;
        boost = 0 as ::core::ffi::c_int;
        j = 0 as ::core::ffi::c_int;
        while tell + ((dynalloc_loop_logp as celt_int32) << BITRES)
            < total_bits - total_boost && boost < cap[i as usize]
        {
            let mut flag: ::core::ffi::c_int = 0;
            flag = (j < offsets[i as usize]) as ::core::ffi::c_int;
            ec_enc_bit_logp(&mut _enc, flag, dynalloc_loop_logp as ::core::ffi::c_uint);
            tell = ec_tell_frac(&_enc) as celt_int32;
            if flag == 0 {
                break;
            }
            boost += quanta;
            total_boost = (total_boost as ::core::ffi::c_int + quanta) as celt_int32;
            dynalloc_loop_logp = 1 as ::core::ffi::c_int;
            j += 1;
        }
        if j != 0 {
            dynalloc_logp = if 2 as ::core::ffi::c_int
                > dynalloc_logp - 1 as ::core::ffi::c_int
            {
                2 as ::core::ffi::c_int
            } else {
                dynalloc_logp - 1 as ::core::ffi::c_int
            };
        }
        offsets[i as usize] = boost;
        i += 1;
    }
    alloc_trim = 5 as ::core::ffi::c_int;
    if tell + ((6 as celt_int32) << BITRES) <= total_bits - total_boost {
        alloc_trim = alloc_trim_analysis(
            mode,
            &X,
            &bandLogE,
            st.end,
            LM,
            C,
            N,
        );
        ec_enc_icdf(
            &mut _enc,
            alloc_trim,
            &trim_icdf,
            7 as ::core::ffi::c_uint,
        );
        tell = ec_tell_frac(&_enc) as celt_int32;
    }
    if vbr_rate > 0 as celt_int32 {
        let mut alpha: celt_word16 = 0.;
        let mut delta: celt_int32 = 0;
        let mut target: celt_int32 = 0;
        let mut min_allowed: celt_int32 = 0;
        target = vbr_rate + st.vbr_offset
            - ((40 as celt_int32 * C as celt_int32 + 20 as celt_int32) << BITRES);
        if shortBlocks != 0
            || tf_sum < -(2 as ::core::ffi::c_int) * (st.end - st.start)
        {
            target = 7 as celt_int32 * target / 4 as celt_int32;
        } else if tf_sum < -(st.end - st.start) {
            target = 3 as celt_int32 * target / 2 as celt_int32;
        } else if M > 1 as ::core::ffi::c_int {
            target = (target as ::core::ffi::c_int
                - ((target + 14 as celt_int32) / 28 as celt_int32) as ::core::ffi::c_int)
                as celt_int32;
        }
        target = target + tell;
        min_allowed = (tell + total_boost
            + ((1 as celt_int32) << BITRES + 3 as ::core::ffi::c_int) - 1 as celt_int32
            >> BITRES + 3 as ::core::ffi::c_int) + 2 as celt_int32
            - nbFilledBytes as celt_int32;
        nbAvailableBytes = (target
            + ((1 as celt_int32) << BITRES + 2 as ::core::ffi::c_int)
            >> BITRES + 3 as ::core::ffi::c_int) as ::core::ffi::c_int;
        nbAvailableBytes = (if min_allowed > nbAvailableBytes as celt_int32 {
            min_allowed
        } else {
            nbAvailableBytes as celt_int32
        }) as ::core::ffi::c_int;
        nbAvailableBytes = (if nbCompressedBytes < nbAvailableBytes + nbFilledBytes {
            nbCompressedBytes
        } else {
            nbAvailableBytes + nbFilledBytes
        }) - nbFilledBytes;
        delta = target - vbr_rate;
        target = (nbAvailableBytes << BITRES + 3 as ::core::ffi::c_int) as celt_int32;
        if silence != 0 {
            nbAvailableBytes = 2 as ::core::ffi::c_int;
            target = ((2 as ::core::ffi::c_int * 8 as ::core::ffi::c_int) << BITRES)
                as celt_int32;
            delta = 0 as ::core::ffi::c_int as celt_int32;
        }
        if st.vbr_count < 970 as celt_int32 {
            st.vbr_count += 1;
            alpha = (1.0f32
                / (st.vbr_count + 20 as celt_int32) as ::core::ffi::c_float)
                as celt_word16;
        } else {
            alpha = 0.001f32 as celt_word16;
        }
        if st.constrained_vbr != 0 {
            st.vbr_reservoir += target - vbr_rate;
        }
        st.vbr_drift
            += (alpha * (delta - st.vbr_offset - st.vbr_drift) as celt_word16)
                as celt_int32;
        st.vbr_offset = -st.vbr_drift;
        if st.constrained_vbr != 0 && st.vbr_reservoir < 0 as celt_int32 {
            let adjust: ::core::ffi::c_int = -((st.vbr_reservoir
                as ::core::ffi::c_int) / ((8 as ::core::ffi::c_int) << BITRES));
            nbAvailableBytes
                += if silence != 0 { 0 as ::core::ffi::c_int } else { adjust };
            st.vbr_reservoir = 0 as ::core::ffi::c_int as celt_int32;
        }
        nbCompressedBytes = if nbCompressedBytes < nbAvailableBytes + nbFilledBytes {
            nbCompressedBytes
        } else {
            nbAvailableBytes + nbFilledBytes
        };
        ec_enc_shrink(&mut _enc, nbCompressedBytes as celt_uint32);
    }
    if C == 2 as ::core::ffi::c_int {
        let mut effectiveRate: ::core::ffi::c_int = 0;
        if LM != 0 as ::core::ffi::c_int {
            dual_stereo = stereo_analysis(mode, &X, LM, N);
        }
        effectiveRate = 8 as ::core::ffi::c_int * effectiveBytes
            - 80 as ::core::ffi::c_int >> LM;
        effectiveRate = 2 as ::core::ffi::c_int * effectiveRate
            / 5 as ::core::ffi::c_int;
        if effectiveRate < 35 as ::core::ffi::c_int {
            intensity = 8 as ::core::ffi::c_int;
        } else if effectiveRate < 50 as ::core::ffi::c_int {
            intensity = 12 as ::core::ffi::c_int;
        } else if effectiveRate < 68 as ::core::ffi::c_int {
            intensity = 16 as ::core::ffi::c_int;
        } else if effectiveRate < 84 as ::core::ffi::c_int {
            intensity = 18 as ::core::ffi::c_int;
        } else if effectiveRate < 102 as ::core::ffi::c_int {
            intensity = 19 as ::core::ffi::c_int;
        } else if effectiveRate < 130 as ::core::ffi::c_int {
            intensity = 20 as ::core::ffi::c_int;
        } else {
            intensity = 100 as ::core::ffi::c_int;
        }
        intensity = if st.end
            < (if st.start > intensity { st.start } else { intensity })
        {
            st.end
        } else if st.start > intensity {
            st.start
        } else {
            intensity
        };
    }
    let vla_10 = mode.nbEBands as usize;
    let mut fine_quant: Vec<::core::ffi::c_int> = vec![0; vla_10];
    let vla_11 = mode.nbEBands as usize;
    let mut pulses: Vec<::core::ffi::c_int> = vec![0; vla_11];
    let vla_12 = mode.nbEBands as usize;
    let mut fine_priority: Vec<::core::ffi::c_int> = vec![0; vla_12];
    bits = (((nbCompressedBytes as celt_int32 * 8 as celt_int32) << BITRES)
        as celt_uint32)
        .wrapping_sub(ec_tell_frac(&_enc))
        .wrapping_sub(1 as celt_uint32) as celt_int32;
    anti_collapse_rsv = if isTransient != 0 && LM >= 2 as ::core::ffi::c_int
        && bits >= (LM as celt_int32 + 2 as celt_int32) << BITRES
    {
        (1 as ::core::ffi::c_int) << BITRES
    } else {
        0 as ::core::ffi::c_int
    };
    bits = (bits as ::core::ffi::c_int - anti_collapse_rsv) as celt_int32;
    codedBands = compute_allocation(
        mode,
        st.start,
        st.end,
        &offsets,
        &cap,
        alloc_trim,
        &mut intensity,
        &mut dual_stereo,
        bits,
        &mut balance,
        &mut pulses,
        &mut fine_quant,
        &mut fine_priority,
        C,
        LM,
        &mut _enc,
        1 as ::core::ffi::c_int,
        st.lastCodedBands,
    );
    st.lastCodedBands = codedBands;
    quant_fine_energy(
        mode,
        st.start,
        st.end,
        &mut st.in_mem[oldband_base..oldband_base + oldband_len],
        &mut error,
        &fine_quant,
        &mut _enc,
        C,
    );
    let vla_13 = (C * mode.nbEBands) as usize;
    let mut collapse_masks: Vec<::core::ffi::c_uchar> = vec![0; vla_13];
    {
        let mut seed_rng = st.rng;
        let (x_main, x_side) = X.split_at_mut(N as usize);
        let y_opt = if C == 2 as ::core::ffi::c_int {
            Some(x_side)
        } else {
            None
        };
        quant_all_bands(
            1 as ::core::ffi::c_int,
            mode,
            st.start,
            st.end,
            x_main,
            y_opt,
            &mut collapse_masks,
            &bandE,
            &mut pulses,
            shortBlocks,
            st.spread_decision,
            dual_stereo,
            intensity,
            &mut tf_res,
            resynth,
            nbCompressedBytes as celt_int32 * ((8 as celt_int32) << BITRES)
                - anti_collapse_rsv as celt_int32,
            balance,
            &mut _enc,
            LM,
            codedBands,
            &mut seed_rng,
        );
        st.rng = seed_rng;
    }
    if anti_collapse_rsv > 0 as ::core::ffi::c_int {
        anti_collapse_on = ((st.consec_transient < 2 as ::core::ffi::c_int)
            as ::core::ffi::c_int);
        ec_enc_bits(&mut _enc, anti_collapse_on as celt_uint32, 1 as ::core::ffi::c_uint);
    }
    quant_energy_finalise(
        mode,
        st.start,
        st.end,
        &mut st.in_mem[oldband_base..oldband_base + oldband_len],
        &mut error,
        &fine_quant,
        &fine_priority,
        nbCompressedBytes * 8 as ::core::ffi::c_int - ec_tell(&_enc),
        &mut _enc,
        C,
    );
    if silence != 0 {
        i = 0 as ::core::ffi::c_int;
        while i < C * mode.nbEBands {
            st.in_mem[oldband_base + i as usize] = -28.0f32 as celt_word16;
            i += 1;
        }
    }
    st.prefilter_period = pitch_index;
    st.prefilter_gain = gain1;
    st.prefilter_tapset = prefilter_tapset;
    if CC == 2 as ::core::ffi::c_int && C == 1 as ::core::ffi::c_int {
        i = 0 as ::core::ffi::c_int;
        while i < mode.nbEBands {
            st.in_mem[oldband_base + (mode.nbEBands + i) as usize] =
                st.in_mem[oldband_base + i as usize];
            i += 1;
        }
    }
    c = 0 as ::core::ffi::c_int;
    loop {
        i = 0 as ::core::ffi::c_int;
        while i < st.start {
            st.in_mem[oldband_base + (c * mode.nbEBands + i) as usize] =
                0 as ::core::ffi::c_int as celt_word16;
            i += 1;
        }
        i = st.end;
        while i < mode.nbEBands {
            st.in_mem[oldband_base + (c * mode.nbEBands + i) as usize] =
                0 as ::core::ffi::c_int as celt_word16;
            i += 1;
        }
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    if isTransient == 0 {
        i = 0 as ::core::ffi::c_int;
        while i < CC * mode.nbEBands {
            st.in_mem[oldlog2_base + i as usize] = st.in_mem[oldlog_base + i as usize];
            i += 1;
        }
        i = 0 as ::core::ffi::c_int;
        while i < CC * mode.nbEBands {
            st.in_mem[oldlog_base + i as usize] = st.in_mem[oldband_base + i as usize];
            i += 1;
        }
    } else {
        i = 0 as ::core::ffi::c_int;
        while i < CC * mode.nbEBands {
            let cur = st.in_mem[oldlog_base + i as usize];
            let new = st.in_mem[oldband_base + i as usize];
            st.in_mem[oldlog_base + i as usize] = if cur < new { cur } else { new };
            i += 1;
        }
    }
    if isTransient != 0 {
        st.consec_transient += 1;
    } else {
        st.consec_transient = 0 as ::core::ffi::c_int;
    }
    st.rng = _enc.rng;
    ec_enc_done(&mut _enc);
    let ncopy = nbCompressedBytes as usize;
    if ncopy > compressed.len() || ncopy > _enc.buf.len() {
        return CELT_INTERNAL_ERROR;
    }
    compressed[..ncopy].copy_from_slice(&_enc.buf[..ncopy]);
    if st.signalling != 0 {
        nbCompressedBytes += 1;
    }
    if _enc.error != 0 {
        return CELT_INTERNAL_ERROR
    } else {
        return nbCompressedBytes
    };
}
pub fn celt_encode_float(
    st: &mut CELTEncoder,
    pcm: &[::core::ffi::c_float],
    frame_size: ::core::ffi::c_int,
    compressed: &mut [::core::ffi::c_uchar],
    nbCompressedBytes: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    return celt_encode_with_ec_float(st, pcm, frame_size, compressed, nbCompressedBytes);
}
pub fn celt_encode(
    st: &mut CELTEncoder,
    pcm: &[celt_int16],
    frame_size: ::core::ffi::c_int,
    compressed: &mut [::core::ffi::c_uchar],
    nbCompressedBytes: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let C: ::core::ffi::c_int = st.channels;
    let N: ::core::ffi::c_int = frame_size;
    let len = (C * N).max(0) as usize;
    if len > 0 && pcm.len() < len {
        return CELT_BAD_ARG;
    }
    let mut in_0: Vec<celt_sig> = vec![0.; len];
    let mut j: ::core::ffi::c_int = 0;
    while j < C * N {
        in_0[j as usize] = (pcm[j as usize]
            as ::core::ffi::c_int as ::core::ffi::c_float
            * (1 as ::core::ffi::c_int as ::core::ffi::c_float / CELT_SIG_SCALE))
            as celt_sig;
        j += 1;
    }
    return celt_encode_with_ec_float(st, &in_0, frame_size, compressed, nbCompressedBytes);
}

pub const DECODE_BUFFER_SIZE: ::core::ffi::c_int = 2048 as ::core::ffi::c_int;
fn celt_decoder_decode_mem_size(mode: &CELTMode, channels: i32) -> usize {
    (channels * (DECODE_BUFFER_SIZE + mode.overlap)
        + channels * LPC_ORDER
        + 4 * 2 * mode.nbEBands)
        .max(0) as usize
}
fn new_decoder(mode: &CELTMode, channels: i32) -> CELTDecoder {
    CELTDecoder {
        mode: mode.clone(),
        overlap: mode.overlap,
        channels,
        stream_channels: channels,
        downsample: 1 as ::core::ffi::c_int,
        start: 0 as ::core::ffi::c_int,
        end: mode.effEBands,
        signalling: 1 as ::core::ffi::c_int,
        rng: 0 as celt_uint32,
        error: 0 as ::core::ffi::c_int,
        last_pitch_index: 0 as ::core::ffi::c_int,
        loss_count: 0 as ::core::ffi::c_int,
        postfilter_period: 0 as ::core::ffi::c_int,
        postfilter_period_old: 0 as ::core::ffi::c_int,
        postfilter_gain: 0 as celt_word16,
        postfilter_gain_old: 0 as celt_word16,
        postfilter_tapset: 0 as ::core::ffi::c_int,
        postfilter_tapset_old: 0 as ::core::ffi::c_int,
        preemph_memD: [0.0; 2],
        _decode_mem: vec![0.0; celt_decoder_decode_mem_size(mode, channels)],
    }
}
pub fn celt_decoder_create_custom(
    mode: &CELTMode,
    channels: ::core::ffi::c_int,
) -> Option<CELTDecoder> {
    if channels < 0 as ::core::ffi::c_int || channels > 2 as ::core::ffi::c_int {
        return None;
    }
    Some(new_decoder(mode, channels))
}
pub fn celt_decoder_init_custom(
    st: &mut CELTDecoder,
    mode: &CELTMode,
    channels: ::core::ffi::c_int,
) -> bool {
    if channels < 0 as ::core::ffi::c_int || channels > 2 as ::core::ffi::c_int {
        return false;
    }
    *st = new_decoder(mode, channels);
    true
}
fn celt_decode_lost(
    st: &mut CELTDecoder,
    pcm: &mut [celt_word16],
    N: ::core::ffi::c_int,
    LM: ::core::ffi::c_int,
) {
    let mode = &st.mode;
    let mut c: ::core::ffi::c_int = 0;
    let mut pitch_index: ::core::ffi::c_int = 0;
    let overlap: ::core::ffi::c_int = mode.overlap;
    let mut fade: celt_word16 = Q15ONE;
    let mut i: ::core::ffi::c_int = 0;
    let mut len: ::core::ffi::c_int = 0;
    let C: ::core::ffi::c_int = st.channels;
    let mut offset: ::core::ffi::c_int = 0;
    let nbEBands = mode.nbEBands;
    let stride = (DECODE_BUFFER_SIZE + st.overlap) as usize;
    let mut out_base: [usize; 2] = [0; 2];
    let mut overlap_base: [usize; 2] = [0; 2];
    let mut out_syn_base: [usize; 2] = [0; 2];
    c = 0;
    loop {
        let cbase = c as usize * stride;
        out_base[c as usize] = cbase + (DECODE_BUFFER_SIZE - MAX_PERIOD) as usize;
        overlap_base[c as usize] = cbase + DECODE_BUFFER_SIZE as usize;
        out_syn_base[c as usize] = out_base[c as usize] + (MAX_PERIOD - N) as usize;
        c += 1;
        if !(c < C) {
            break;
        }
    }
    let lpc_base = ((DECODE_BUFFER_SIZE + st.overlap) * C) as usize;
    let oldBandE_base = lpc_base + (C * LPC_ORDER) as usize;
    let oldLogE2_base = oldBandE_base + (C * nbEBands) as usize;
    let backgroundLogE_base = oldLogE2_base + (C * nbEBands) as usize;
    let mut plc: ::core::ffi::c_int = 1 as ::core::ffi::c_int;
    len = N + overlap;
    if st.loss_count >= 5 as ::core::ffi::c_int {
        let mut seed: celt_uint32 = 0;
        let mut effEnd: ::core::ffi::c_int = 0;
        effEnd = st.end;
        if effEnd > mode.effEBands {
            effEnd = mode.effEBands;
        }
        let vla = (C * N) as usize;
        let mut freq: Vec<celt_sig> = vec![0.; vla];
        let vla_0 = (C * N) as usize;
        let mut X: Vec<celt_norm> = vec![0.; vla_0];
        let vla_1 = (nbEBands * C) as usize;
        let mut bandE: Vec<celt_ener> = vec![0.; vla_1];
        log2Amp(
            mode,
            st.start,
            st.end,
            &mut bandE,
            &mut st._decode_mem[backgroundLogE_base
                ..backgroundLogE_base + (C * nbEBands) as usize],
            C,
        );
        seed = st.rng;
        c = 0;
        while c < C {
            i = 0;
            while i < (mode.eBands[st.start as usize] as ::core::ffi::c_int) << LM {
                X[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_norm;
                i += 1;
            }
            i = 0;
            while i < mode.effEBands {
                let boffs: ::core::ffi::c_int =
                    N * c + ((mode.eBands[i as usize] as ::core::ffi::c_int) << LM);
                let blen: ::core::ffi::c_int =
                    (mode.eBands[(i + 1 as ::core::ffi::c_int) as usize]
                        as ::core::ffi::c_int
                        - mode.eBands[i as usize] as ::core::ffi::c_int) << LM;
                let mut j: ::core::ffi::c_int = 0;
                while j < blen {
                    seed = lcg_rand(seed);
                    X[(boffs + j) as usize] =
                        (seed as celt_int32 >> 20 as ::core::ffi::c_int) as celt_norm;
                    j += 1;
                }
                renormalise_vector(
                    &mut X[boffs as usize..(boffs + blen) as usize],
                    blen,
                    Q15ONE,
                );
                i += 1;
            }
            i = (mode.eBands[st.end as usize] as ::core::ffi::c_int) << LM;
            while i < N {
                X[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_norm;
                i += 1;
            }
            c += 1;
        }
        st.rng = seed;
        denormalise_bands(
            mode,
            &X,
            &mut freq,
            &bandE,
            mode.effEBands,
            C,
            (1 as ::core::ffi::c_int) << LM,
        );
        c = 0;
        loop {
            i = 0;
            while i < (mode.eBands[st.start as usize] as ::core::ffi::c_int) << LM {
                freq[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_sig;
                i += 1;
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
        c = 0;
        loop {
            let mut bound: ::core::ffi::c_int =
                (mode.eBands[effEnd as usize] as ::core::ffi::c_int) << LM;
            if st.downsample != 1 as ::core::ffi::c_int {
                bound = if bound < N / st.downsample {
                    bound
                } else {
                    N / st.downsample
                };
            }
            i = bound;
            while i < N {
                freq[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_sig;
                i += 1;
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
        compute_inv_mdcts(
            mode,
            0 as ::core::ffi::c_int,
            &freq,
            &mut st._decode_mem,
            out_syn_base,
            overlap_base,
            C,
            LM,
        );
        plc = 0 as ::core::ffi::c_int;
    } else if st.loss_count == 0 as ::core::ffi::c_int {
        let mut pitch_buf: [celt_word16; 512] = [0.; 512];
        let mut len2: ::core::ffi::c_int = len;
        if len2 > MAX_PERIOD >> 1 as ::core::ffi::c_int {
            len2 = MAX_PERIOD >> 1 as ::core::ffi::c_int;
        }
        {
            let mut out_slices: Vec<&[celt_sig]> = Vec::with_capacity(C as usize);
            for ch in 0..C {
                let b = out_base[ch as usize];
                out_slices.push(&st._decode_mem[b..b + MAX_PERIOD as usize]);
            }
            pitch_downsample(&out_slices, &mut pitch_buf, MAX_PERIOD, C);
        }
        pitch_search(
            &pitch_buf[(MAX_PERIOD - len2 >> 1 as ::core::ffi::c_int) as usize..],
            &pitch_buf,
            len2,
            MAX_PERIOD - len2 - 100 as ::core::ffi::c_int,
            &mut pitch_index,
        );
        pitch_index = MAX_PERIOD - len2 - pitch_index;
        st.last_pitch_index = pitch_index;
    } else {
        pitch_index = st.last_pitch_index;
        fade = 0.8f32 as celt_word16;
    }
    let postfilter_period = st.postfilter_period;
    let postfilter_gain = st.postfilter_gain;
    let postfilter_tapset = st.postfilter_tapset;
    if plc != 0 {
        c = 0;
        loop {
            let mut e: [celt_word32; 2048] = [0.; 2048];
            let mut exc: [celt_word16; 2048] = [0.; 2048];
            let mut ac: [celt_word32; 25] = [0.; 25];
            let mut decay: celt_word16 = 1 as ::core::ffi::c_int as celt_word16;
            let mut S1: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
            let mut mem: [celt_word16; 24] = [0.; 24];
            offset = MAX_PERIOD - pitch_index;
            i = 0;
            while i < MAX_PERIOD {
                exc[i as usize] =
                    st._decode_mem[out_base[c as usize] + i as usize] as celt_word16;
                i += 1;
            }
            let mut lpc_ch: [celt_word16; LPC_ORDER as usize] = [0.; LPC_ORDER as usize];
            if st.loss_count == 0 as ::core::ffi::c_int {
                _celt_autocorr(
                    &exc,
                    &mut ac,
                    &mode.window,
                    mode.overlap,
                    LPC_ORDER,
                    MAX_PERIOD,
                );
                ac[0 as ::core::ffi::c_int as usize] *= 1.0001f32;
                i = 1;
                while i <= LPC_ORDER {
                    ac[i as usize] -=
                        ac[i as usize] * (0.008f32 * i as ::core::ffi::c_float)
                            * (0.008f32 * i as ::core::ffi::c_float);
                    i += 1;
                }
                _celt_lpc(&mut lpc_ch, &ac, LPC_ORDER);
                st._decode_mem[lpc_base + (c * LPC_ORDER) as usize
                    .. lpc_base + (c * LPC_ORDER) as usize + LPC_ORDER as usize]
                    .copy_from_slice(&lpc_ch);
            } else {
                lpc_ch.copy_from_slice(
                    &st._decode_mem[lpc_base + (c * LPC_ORDER) as usize
                        .. lpc_base + (c * LPC_ORDER) as usize + LPC_ORDER as usize],
                );
            }
            i = 0;
            while i < LPC_ORDER {
                mem[i as usize] = st._decode_mem[out_base[c as usize]
                    + (1024 as ::core::ffi::c_int - 1 as ::core::ffi::c_int - i) as usize]
                    as celt_word16;
                i += 1;
            }
            fir(
                &mut exc[..],
                &lpc_ch,
                MAX_PERIOD,
                LPC_ORDER,
                &mut mem[..],
            );
            let mut E1: celt_word32 = 1 as ::core::ffi::c_int as celt_word32;
            let mut E2: celt_word32 = 1 as ::core::ffi::c_int as celt_word32;
            let period: ::core::ffi::c_int;
            if pitch_index <= MAX_PERIOD / 2 as ::core::ffi::c_int {
                period = pitch_index;
            } else {
                period = MAX_PERIOD / 2 as ::core::ffi::c_int;
            }
            i = 0;
            while i < period {
                E1 += exc[(1024 as ::core::ffi::c_int - period + i) as usize]
                    * exc[(1024 as ::core::ffi::c_int - period + i) as usize];
                E2 += exc[(1024 as ::core::ffi::c_int
                    - 2 as ::core::ffi::c_int * period + i) as usize]
                    * exc[(1024 as ::core::ffi::c_int
                        - 2 as ::core::ffi::c_int * period + i) as usize];
                i += 1;
            }
            if E1 > E2 {
                E1 = E2;
            }
            decay = crate::sys::rt::sqrt((E1 / E2) as ::core::ffi::c_double)
                as ::core::ffi::c_float as celt_word16;
            i = 0;
            while i < len + overlap {
                let mut tmp: celt_word16 = 0.;
                if offset + i >= MAX_PERIOD {
                    offset -= pitch_index;
                    decay = decay * decay;
                }
                e[i as usize] = (decay * exc[(offset + i) as usize]) as celt_word32;
                tmp = st._decode_mem[out_base[c as usize] + (offset + i) as usize]
                    as celt_word16;
                S1 += tmp * tmp;
                i += 1;
            }
            i = 0;
            while i < LPC_ORDER {
                mem[i as usize] = st._decode_mem[out_base[c as usize]
                    + (1024 as ::core::ffi::c_int - 1 as ::core::ffi::c_int - i) as usize]
                    as celt_word16;
                i += 1;
            }
            i = 0;
            while i < len + overlap {
                e[i as usize] = fade as celt_word32 * e[i as usize];
                i += 1;
            }
            iir(
                &mut e[..],
                &lpc_ch,
                len + overlap,
                LPC_ORDER,
                &mut mem[..],
            );
            let mut S2: celt_word32 = 0 as ::core::ffi::c_int as celt_word32;
            i = 0;
            while i < len + overlap {
                let tmp_0: celt_word16 = e[i as usize];
                S2 += tmp_0 * tmp_0;
                i += 1;
            }
            if !(S1 > 0.2f32 * S2) {
                i = 0;
                while i < len + overlap {
                    e[i as usize] = 0 as ::core::ffi::c_int as celt_word32;
                    i += 1;
                }
            } else if S1 < S2 {
                let ratio: celt_word16 = crate::sys::rt::sqrt(
                    ((S1 + 1 as ::core::ffi::c_int as celt_word32)
                        / (S2 + 1 as ::core::ffi::c_int as celt_word32))
                        as ::core::ffi::c_double,
                ) as celt_word16;
                i = 0;
                while i < len + overlap {
                    e[i as usize] = ratio as celt_word32 * e[i as usize];
                    i += 1;
                }
            }
            let ob = out_base[c as usize];
            let ybase = ob + MAX_PERIOD as usize;
            comb_filter(
                &mut st._decode_mem,
                ybase,
                None,
                ybase,
                postfilter_period,
                postfilter_period,
                overlap,
                postfilter_gain,
                postfilter_gain,
                postfilter_tapset,
                postfilter_tapset,
                &[],
                0 as ::core::ffi::c_int,
            );
            i = 0;
            while i < MAX_PERIOD + overlap - N {
                st._decode_mem[ob + i as usize] =
                    st._decode_mem[ob + (N + i) as usize];
                i += 1;
            }
            i = 0;
            while i < overlap / 2 as ::core::ffi::c_int {
                let tmp_1: celt_word32 = mode.window[i as usize] as celt_word32
                    * e[(N + overlap - 1 as ::core::ffi::c_int - i) as usize]
                    + mode.window[(overlap - i - 1 as ::core::ffi::c_int) as usize]
                        as celt_word32 * e[(N + i) as usize];
                st._decode_mem[ybase + i as usize] = (mode.window
                    [(overlap - i - 1 as ::core::ffi::c_int) as usize]
                    as celt_word32 * tmp_1) as celt_sig;
                st._decode_mem[ybase + (overlap - i - 1 as ::core::ffi::c_int) as usize] =
                    (mode.window[i as usize] as celt_word32 * tmp_1) as celt_sig;
                i += 1;
            }
            i = 0;
            while i < N {
                st._decode_mem[ob + (MAX_PERIOD - N + i) as usize] =
                    e[i as usize] as celt_sig;
                i += 1;
            }
            comb_filter(
                &mut e[..],
                0,
                Some(&st._decode_mem),
                ob + MAX_PERIOD as usize,
                postfilter_period,
                postfilter_period,
                overlap,
                -postfilter_gain,
                -postfilter_gain,
                postfilter_tapset,
                postfilter_tapset,
                &[],
                0 as ::core::ffi::c_int,
            );
            i = 0;
            while i < overlap {
                st._decode_mem[ybase + i as usize] = e[i as usize] as celt_sig;
                i += 1;
            }
            c += 1;
            if !(c < C) {
                break;
            }
        }
    }
    let coef = mode.preemph;
    deemphasis(
        &st._decode_mem,
        out_syn_base,
        pcm,
        N,
        C,
        st.downsample,
        &coef,
        &mut st.preemph_memD,
    );
    st.loss_count += 1;
}

fn celt_decode_with_ec_float(
    st: &mut CELTDecoder,
    data: Option<&[u8]>,
    mut len: ::core::ffi::c_int,
    pcm: &mut [celt_sig],
    mut frame_size: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let mut c: ::core::ffi::c_int = 0;
    let mut i: ::core::ffi::c_int = 0;
    let mut N: ::core::ffi::c_int = 0;
    let mut spread_decision: ::core::ffi::c_int = 0;
    let mut bits: celt_int32 = 0;
    let mut _dec: ec_dec = ec_ctx {
        buf: Vec::new(),
        storage: 0,
        end_offs: 0,
        end_window: 0,
        nend_bits: 0,
        nbits_total: 0,
        offs: 0,
        rng: 0,
        val: 0,
        ext: 0,
        rem: 0,
        error: 0,
    };
    let mut lpc_base: usize = 0;
    let mut oldBandE_base: usize = 0;
    let mut oldLogE_base: usize = 0;
    let mut oldLogE2_base: usize = 0;
    let mut backgroundLogE_base: usize = 0;
    let mut shortBlocks: ::core::ffi::c_int = 0;
    let mut isTransient: ::core::ffi::c_int = 0;
    let mut intra_ener: ::core::ffi::c_int = 0;
    let CC: ::core::ffi::c_int = st.channels;
    let mut LM: ::core::ffi::c_int = 0;
    let mut M: ::core::ffi::c_int = 0;
    let mut effEnd: ::core::ffi::c_int = 0;
    let mut codedBands: ::core::ffi::c_int = 0;
    let mut alloc_trim: ::core::ffi::c_int = 0;
    let mut postfilter_pitch: ::core::ffi::c_int = 0;
    let mut postfilter_gain: celt_word16 = 0.;
    let mut intensity: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut dual_stereo: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut total_bits: celt_int32 = 0;
    let mut balance: celt_int32 = 0;
    let mut tell: celt_int32 = 0;
    let mut dynalloc_logp: ::core::ffi::c_int = 0;
    let mut postfilter_tapset: ::core::ffi::c_int = 0;
    let mut anti_collapse_rsv: ::core::ffi::c_int = 0;
    let mut anti_collapse_on: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
    let mut silence: ::core::ffi::c_int = 0;
    let mut C: ::core::ffi::c_int = st.stream_channels;
    let mut data_slice: Option<&[u8]> = data;
    let stride = (DECODE_BUFFER_SIZE + st.overlap) as usize;
    let mut out_base: [usize; 2] = [0; 2];
    let mut overlap_base: [usize; 2] = [0; 2];
    frame_size *= st.downsample;
    c = 0;
    loop {
        let cbase = c as usize * stride;
        out_base[c as usize] = cbase + (DECODE_BUFFER_SIZE - MAX_PERIOD) as usize;
        overlap_base[c as usize] = cbase + DECODE_BUFFER_SIZE as usize;
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    lpc_base = ((DECODE_BUFFER_SIZE + st.overlap) * CC) as usize;
    oldBandE_base = lpc_base + LPC_ORDER as usize;
    let nb_ebands = st.mode.nbEBands;
    let log_len = (2 as ::core::ffi::c_int * nb_ebands) as usize;
    oldLogE_base = oldBandE_base + log_len;
    oldLogE2_base = oldLogE_base + log_len;
    backgroundLogE_base = oldLogE2_base + log_len;
    if st.signalling != 0
        && data_slice.map_or(false, |d| !d.is_empty())
    {
        let d = data_slice.unwrap();
        let mut data0: ::core::ffi::c_int = d[0] as ::core::ffi::c_int;
        if st.mode.Fs == 48000 as celt_int32
            && st.mode.shortMdctSize == 120 as ::core::ffi::c_int
        {
            data0 = fromOpus(data0 as ::core::ffi::c_uchar);
            if data0 < 0 as ::core::ffi::c_int {
                return CELT_CORRUPTED_DATA;
            }
        }
        st.end = if 1 as ::core::ffi::c_int
            > st.mode.effEBands - 2 as ::core::ffi::c_int * (data0 >> 5 as ::core::ffi::c_int)
        {
            1 as ::core::ffi::c_int
        } else {
            st.mode.effEBands - 2 as ::core::ffi::c_int * (data0 >> 5 as ::core::ffi::c_int)
        };
        LM = data0 >> 3 as ::core::ffi::c_int & 0x3 as ::core::ffi::c_int;
        C = 1 as ::core::ffi::c_int
            + (data0 >> 2 as ::core::ffi::c_int & 0x1 as ::core::ffi::c_int);
        data_slice = Some(&d[1..]);
        len -= 1;
        if LM > st.mode.maxLM {
            return CELT_CORRUPTED_DATA;
        }
        if frame_size < st.mode.shortMdctSize << LM {
            return CELT_BUFFER_TOO_SMALL
        } else {
            frame_size = st.mode.shortMdctSize << LM;
        }
    } else {
        LM = 0 as ::core::ffi::c_int;
        while LM <= st.mode.maxLM {
            if st.mode.shortMdctSize << LM == frame_size {
                break;
            }
            LM += 1;
        }
        if LM > st.mode.maxLM {
            return CELT_BAD_ARG;
        }
    }
    M = (1 as ::core::ffi::c_int) << LM;
    if len < 0 as ::core::ffi::c_int || len > 1275 as ::core::ffi::c_int {
        return CELT_BAD_ARG;
    }
    N = M * st.mode.shortMdctSize;
    if pcm.len()
        < (CC as usize).saturating_mul((N / st.downsample.max(1)).max(0) as usize)
    {
        return CELT_BAD_ARG;
    }
    effEnd = st.end;
    if effEnd > st.mode.effEBands {
        effEnd = st.mode.effEBands;
    }
    let vla = ((if CC > C { CC } else { C }) * N) as usize;
    let mut freq: Vec<celt_sig> = vec![0.; vla];
    let vla_0 = (C * N) as usize;
    let mut X: Vec<celt_norm> = vec![0.; vla_0];
    let vla_1 = (nb_ebands * C) as usize;
    let mut bandE: Vec<celt_ener> = vec![0.; vla_1];
    c = 0;
    loop {
        i = 0;
        while i < M * st.mode.eBands[st.start as usize] as ::core::ffi::c_int {
            X[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_norm;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    c = 0;
    loop {
        i = M * st.mode.eBands[effEnd as usize] as ::core::ffi::c_int;
        while i < N {
            X[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_norm;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    if data_slice.is_none() || len <= 1 as ::core::ffi::c_int {
        celt_decode_lost(st, pcm, N, LM);
        return frame_size / st.downsample;
    }
    if len < 0 as ::core::ffi::c_int {
        return CELT_BAD_ARG;
    }
    {
        let d = data_slice.unwrap();
        if d.len() < len as usize {
            return CELT_BAD_ARG;
        }
        ec_dec_init(&mut _dec, &d[..len as usize], len as celt_uint32);
    }
    if C < CC {
        i = 0;
        while i < nb_ebands {
            let idx0 = oldBandE_base + i as usize;
            let idx1 = oldBandE_base + (nb_ebands + i) as usize;
            st._decode_mem[idx0] = if st._decode_mem[idx0] > st._decode_mem[idx1] {
                st._decode_mem[idx0]
            } else {
                st._decode_mem[idx1]
            };
            i += 1;
        }
    }
    total_bits = (len * 8 as ::core::ffi::c_int) as celt_int32;
    tell = ec_tell(&_dec) as celt_int32;
    if tell == 1 as celt_int32 {
        silence = ec_dec_bit_logp(&mut _dec, 15 as ::core::ffi::c_uint);
    } else {
        silence = 0 as ::core::ffi::c_int;
    }
    if silence != 0 {
        tell = (len * 8 as ::core::ffi::c_int) as celt_int32;
        _dec.nbits_total +=
            (tell - ec_tell(&_dec) as celt_int32) as ::core::ffi::c_int;
    }
    postfilter_gain = 0 as ::core::ffi::c_int as celt_word16;
    postfilter_pitch = 0 as ::core::ffi::c_int;
    postfilter_tapset = 0 as ::core::ffi::c_int;
    if st.start == 0 as ::core::ffi::c_int && tell + 16 as celt_int32 <= total_bits {
        if ec_dec_bit_logp(&mut _dec, 1 as ::core::ffi::c_uint) != 0 {
            let mut qg: ::core::ffi::c_int = 0;
            let octave: ::core::ffi::c_int =
                ec_dec_uint(&mut _dec, 6 as celt_uint32) as ::core::ffi::c_int;
            postfilter_pitch = (((16 as ::core::ffi::c_int) << octave) as celt_uint32)
                .wrapping_add(ec_dec_bits(
                    &mut _dec,
                    (4 as ::core::ffi::c_int + octave) as ::core::ffi::c_uint,
                ))
                .wrapping_sub(1 as celt_uint32) as ::core::ffi::c_int;
            qg = ec_dec_bits(&mut _dec, 3 as ::core::ffi::c_uint) as ::core::ffi::c_int;
            if ec_tell(&_dec) as celt_int32 + 2 as celt_int32 <= total_bits {
                postfilter_tapset = ec_dec_icdf(
                    &mut _dec,
                    &tapset_icdf,
                    2 as ::core::ffi::c_uint,
                );
            }
            postfilter_gain = (0.09375f32
                * (qg + 1 as ::core::ffi::c_int) as ::core::ffi::c_float) as celt_word16;
        }
        tell = ec_tell(&_dec) as celt_int32;
    }
    if LM > 0 as ::core::ffi::c_int && tell + 3 as celt_int32 <= total_bits {
        isTransient = ec_dec_bit_logp(&mut _dec, 3 as ::core::ffi::c_uint);
        tell = ec_tell(&_dec) as celt_int32;
    } else {
        isTransient = 0 as ::core::ffi::c_int;
    }
    if isTransient != 0 {
        shortBlocks = M;
    } else {
        shortBlocks = 0 as ::core::ffi::c_int;
    }
    intra_ener = if tell + 3 as celt_int32 <= total_bits {
        ec_dec_bit_logp(&mut _dec, 3 as ::core::ffi::c_uint)
    } else {
        0 as ::core::ffi::c_int
    };
    unquant_coarse_energy(
        &st.mode,
        st.start,
        st.end,
        &mut st._decode_mem[oldBandE_base..oldBandE_base + log_len],
        intra_ener,
        &mut _dec,
        C,
        LM,
    );
    let vla_2 = nb_ebands as usize;
    let mut tf_res: Vec<::core::ffi::c_int> = vec![0; vla_2];
    tf_decode(
        st.start,
        st.end,
        isTransient,
        &mut tf_res,
        LM,
        &mut _dec,
    );
    tell = ec_tell(&_dec) as celt_int32;
    spread_decision = SPREAD_NORMAL;
    if tell + 4 as celt_int32 <= total_bits {
        spread_decision = ec_dec_icdf(
            &mut _dec,
            &spread_icdf,
            5 as ::core::ffi::c_uint,
        );
    }
    let vla_3 = nb_ebands as usize;
    let mut pulses: Vec<::core::ffi::c_int> = vec![0; vla_3];
    let vla_4 = nb_ebands as usize;
    let mut cap: Vec<::core::ffi::c_int> = vec![0; vla_4];
    let vla_5 = nb_ebands as usize;
    let mut offsets: Vec<::core::ffi::c_int> = vec![0; vla_5];
    let vla_6 = nb_ebands as usize;
    let mut fine_priority: Vec<::core::ffi::c_int> = vec![0; vla_6];
    init_caps(&st.mode, &mut cap, LM, C);
    dynalloc_logp = 6 as ::core::ffi::c_int;
    total_bits <<= BITRES;
    tell = ec_tell_frac(&_dec) as celt_int32;
    i = st.start;
    while i < st.end {
        let mut width: ::core::ffi::c_int = 0;
        let mut quanta: ::core::ffi::c_int = 0;
        let mut dynalloc_loop_logp: ::core::ffi::c_int = 0;
        let mut boost: ::core::ffi::c_int = 0;
        width = C
            * (st.mode.eBands[(i + 1 as ::core::ffi::c_int) as usize] as ::core::ffi::c_int
                - st.mode.eBands[i as usize] as ::core::ffi::c_int) << LM;
        quanta = if (width << 3 as ::core::ffi::c_int)
            < (if (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int > width {
                (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int
            } else {
                width
            })
        {
            width << 3 as ::core::ffi::c_int
        } else if (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int > width {
            (6 as ::core::ffi::c_int) << 3 as ::core::ffi::c_int
        } else {
            width
        };
        dynalloc_loop_logp = dynalloc_logp;
        boost = 0 as ::core::ffi::c_int;
        while tell + ((dynalloc_loop_logp as celt_int32) << BITRES) < total_bits
            && boost < cap[i as usize]
        {
            let flag: ::core::ffi::c_int =
                ec_dec_bit_logp(&mut _dec, dynalloc_loop_logp as ::core::ffi::c_uint);
            tell = ec_tell_frac(&_dec) as celt_int32;
            if flag == 0 {
                break;
            }
            boost += quanta;
            total_bits = (total_bits as ::core::ffi::c_int - quanta) as celt_int32;
            dynalloc_loop_logp = 1 as ::core::ffi::c_int;
        }
        offsets[i as usize] = boost;
        if boost > 0 as ::core::ffi::c_int {
            dynalloc_logp = if 2 as ::core::ffi::c_int
                > dynalloc_logp - 1 as ::core::ffi::c_int
            {
                2 as ::core::ffi::c_int
            } else {
                dynalloc_logp - 1 as ::core::ffi::c_int
            };
        }
        i += 1;
    }
    let vla_7 = nb_ebands as usize;
    let mut fine_quant: Vec<::core::ffi::c_int> = vec![0; vla_7];
    alloc_trim = if tell + ((6 as celt_int32) << BITRES) <= total_bits {
        ec_dec_icdf(
            &mut _dec,
            &trim_icdf,
            7 as ::core::ffi::c_uint,
        )
    } else {
        5 as ::core::ffi::c_int
    };
    bits = (((len as celt_int32 * 8 as celt_int32) << BITRES) as celt_uint32)
        .wrapping_sub(ec_tell_frac(&_dec))
        .wrapping_sub(1 as celt_uint32) as celt_int32;
    anti_collapse_rsv = if isTransient != 0 && LM >= 2 as ::core::ffi::c_int
        && bits >= (LM as celt_int32 + 2 as celt_int32) << BITRES
    {
        (1 as ::core::ffi::c_int) << BITRES
    } else {
        0 as ::core::ffi::c_int
    };
    bits = (bits as ::core::ffi::c_int - anti_collapse_rsv) as celt_int32;
    codedBands = compute_allocation(
        &st.mode,
        st.start,
        st.end,
        &offsets,
        &cap,
        alloc_trim,
        &mut intensity,
        &mut dual_stereo,
        bits,
        &mut balance,
        &mut pulses,
        &mut fine_quant,
        &mut fine_priority,
        C,
        LM,
        &mut _dec,
        0 as ::core::ffi::c_int,
        0 as ::core::ffi::c_int,
    );
    unquant_fine_energy(
        &st.mode,
        st.start,
        st.end,
        &mut st._decode_mem[oldBandE_base..oldBandE_base + log_len],
        &fine_quant,
        &mut _dec,
        C,
    );
    let vla_8 = (C * nb_ebands) as usize;
    let mut collapse_masks: Vec<::core::ffi::c_uchar> = vec![0; vla_8];
    {
        let mut seed_rng = st.rng;
        let (x_main, x_side) = X.split_at_mut(N as usize);
        let y_opt = if C == 2 as ::core::ffi::c_int {
            Some(x_side)
        } else {
            None
        };
        quant_all_bands(
            0 as ::core::ffi::c_int,
            &st.mode,
            st.start,
            st.end,
            x_main,
            y_opt,
            &mut collapse_masks,
            &[],
            &mut pulses,
            shortBlocks,
            spread_decision,
            dual_stereo,
            intensity,
            &mut tf_res,
            1 as ::core::ffi::c_int,
            len as celt_int32 * ((8 as celt_int32) << BITRES)
                - anti_collapse_rsv as celt_int32,
            balance,
            &mut _dec,
            LM,
            codedBands,
            &mut seed_rng,
        );
        st.rng = seed_rng;
    }
    if anti_collapse_rsv > 0 as ::core::ffi::c_int {
        anti_collapse_on = ec_dec_bits(&mut _dec, 1 as ::core::ffi::c_uint)
            as ::core::ffi::c_int;
    }
    unquant_energy_finalise(
        &st.mode,
        st.start,
        st.end,
        &mut st._decode_mem[oldBandE_base..oldBandE_base + log_len],
        &fine_quant,
        &fine_priority,
        len * 8 as ::core::ffi::c_int - ec_tell(&_dec),
        &mut _dec,
        C,
    );
    if anti_collapse_on != 0 {
        let (before, after) = st._decode_mem.split_at_mut(oldLogE_base);
        let log_e = &mut before[oldBandE_base..oldLogE_base];
        let (oldloge, rest) = after.split_at(log_len);
        let oldloge2 = &rest[..log_len];
        anti_collapse(
            &st.mode,
            &mut X,
            &collapse_masks,
            LM,
            C,
            C,
            N,
            st.start,
            st.end,
            log_e,
            oldloge,
            oldloge2,
            &pulses,
            st.rng,
        );
    }
    log2Amp(
        &st.mode,
        st.start,
        st.end,
        &mut bandE,
        &mut st._decode_mem[oldBandE_base..oldBandE_base + log_len],
        C,
    );
    if silence != 0 {
        i = 0;
        while i < C * nb_ebands {
            bandE[i as usize] = 0 as ::core::ffi::c_int as celt_ener;
            st._decode_mem[oldBandE_base + i as usize] = -28.0f32 as celt_word16;
            i += 1;
        }
    }
    denormalise_bands(
        &st.mode,
        &X,
        &mut freq,
        &bandE,
        effEnd,
        C,
        M,
    );
    st._decode_mem.copy_within(N as usize..2048 as usize, 0);
    if CC == 2 as ::core::ffi::c_int {
        st._decode_mem.copy_within(
            stride + N as usize..stride + 2048 as usize,
            stride,
        );
    }
    c = 0;
    loop {
        i = 0;
        while i < M * st.mode.eBands[st.start as usize] as ::core::ffi::c_int {
            freq[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_sig;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    c = 0;
    loop {
        let mut bound: ::core::ffi::c_int =
            M * st.mode.eBands[effEnd as usize] as ::core::ffi::c_int;
        if st.downsample != 1 as ::core::ffi::c_int {
            bound = if bound < N / st.downsample {
                bound
            } else {
                N / st.downsample
            };
        }
        i = bound;
        while i < N {
            freq[(c * N + i) as usize] = 0 as ::core::ffi::c_int as celt_sig;
            i += 1;
        }
        c += 1;
        if !(c < C) {
            break;
        }
    }
    let mut out_syn_base: [usize; 2] = [0; 2];
    c = 0;
    loop {
        out_syn_base[c as usize] =
            out_base[c as usize] + (MAX_PERIOD - N) as usize;
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    if CC == 2 as ::core::ffi::c_int && C == 1 as ::core::ffi::c_int {
        i = 0;
        while i < N {
            freq[(N + i) as usize] = freq[i as usize];
            i += 1;
        }
    }
    if CC == 1 as ::core::ffi::c_int && C == 2 as ::core::ffi::c_int {
        i = 0;
        while i < N {
            freq[i as usize] =
                0.5f32 * (freq[i as usize] + freq[(N + i) as usize]);
            i += 1;
        }
    }
    compute_inv_mdcts(
        &st.mode,
        shortBlocks,
        &freq,
        &mut st._decode_mem,
        out_syn_base,
        overlap_base,
        CC,
        LM,
    );
    c = 0;
    loop {
        st.postfilter_period = if st.postfilter_period > 15 as ::core::ffi::c_int {
            st.postfilter_period
        } else {
            15 as ::core::ffi::c_int
        };
        st.postfilter_period_old = if st.postfilter_period_old > 15 as ::core::ffi::c_int
        {
            st.postfilter_period_old
        } else {
            15 as ::core::ffi::c_int
        };
        let base = out_syn_base[c as usize];
        comb_filter(
            &mut st._decode_mem,
            base,
            None,
            base,
            st.postfilter_period_old,
            st.postfilter_period,
            st.mode.shortMdctSize,
            st.postfilter_gain_old,
            st.postfilter_gain,
            st.postfilter_tapset_old,
            st.postfilter_tapset,
            &st.mode.window,
            st.overlap,
        );
        if LM != 0 as ::core::ffi::c_int {
            let base2 = base + st.mode.shortMdctSize as usize;
            comb_filter(
                &mut st._decode_mem,
                base2,
                None,
                base2,
                st.postfilter_period,
                postfilter_pitch,
                N - st.mode.shortMdctSize,
                st.postfilter_gain,
                postfilter_gain,
                st.postfilter_tapset,
                postfilter_tapset,
                &st.mode.window,
                st.mode.overlap,
            );
        }
        c += 1;
        if !(c < CC) {
            break;
        }
    }
    st.postfilter_period_old = st.postfilter_period;
    st.postfilter_gain_old = st.postfilter_gain;
    st.postfilter_tapset_old = st.postfilter_tapset;
    st.postfilter_period = postfilter_pitch;
    st.postfilter_gain = postfilter_gain;
    st.postfilter_tapset = postfilter_tapset;
    if LM != 0 as ::core::ffi::c_int {
        st.postfilter_period_old = st.postfilter_period;
        st.postfilter_gain_old = st.postfilter_gain;
        st.postfilter_tapset_old = st.postfilter_tapset;
    }
    if C == 1 as ::core::ffi::c_int {
        i = 0;
        while i < nb_ebands {
            st._decode_mem[oldBandE_base + (nb_ebands + i) as usize] =
                st._decode_mem[oldBandE_base + i as usize];
            i += 1;
        }
    }
    c = 0;
    loop {
        i = 0;
        while i < st.start {
            st._decode_mem[oldBandE_base + (c * nb_ebands + i) as usize] =
                0 as ::core::ffi::c_int as celt_word16;
            i += 1;
        }
        i = st.end;
        while i < nb_ebands {
            st._decode_mem[oldBandE_base + (c * nb_ebands + i) as usize] =
                0 as ::core::ffi::c_int as celt_word16;
            i += 1;
        }
        c += 1;
        if !(c < 2 as ::core::ffi::c_int) {
            break;
        }
    }
    if isTransient == 0 {
        i = 0;
        while i < 2 as ::core::ffi::c_int * nb_ebands {
            st._decode_mem[oldLogE2_base + i as usize] =
                st._decode_mem[oldLogE_base + i as usize];
            i += 1;
        }
        i = 0;
        while i < 2 as ::core::ffi::c_int * nb_ebands {
            st._decode_mem[oldLogE_base + i as usize] =
                st._decode_mem[oldBandE_base + i as usize];
            i += 1;
        }
        i = 0;
        while i < 2 as ::core::ffi::c_int * nb_ebands {
            let bg = st._decode_mem[backgroundLogE_base + i as usize]
                as ::core::ffi::c_float
                + M as ::core::ffi::c_float * 0.001f32;
            let be = st._decode_mem[oldBandE_base + i as usize] as ::core::ffi::c_float;
            st._decode_mem[backgroundLogE_base + i as usize] =
                (if bg < be { bg } else { be }) as celt_word16;
            i += 1;
        }
    } else {
        i = 0;
        while i < 2 as ::core::ffi::c_int * nb_ebands {
            let cur = st._decode_mem[oldLogE_base + i as usize];
            let new = st._decode_mem[oldBandE_base + i as usize];
            st._decode_mem[oldLogE_base + i as usize] =
                if cur < new { cur } else { new };
            i += 1;
        }
    }
    st.rng = _dec.rng;
    let coef = st.mode.preemph;
    let downsample = st.downsample;
    deemphasis(
        &st._decode_mem,
        out_syn_base,
        pcm,
        N,
        CC,
        downsample,
        &coef,
        &mut st.preemph_memD,
    );
    st.loss_count = 0 as ::core::ffi::c_int;
    if ec_tell(&_dec) > 8 as ::core::ffi::c_int * len {
        return CELT_INTERNAL_ERROR;
    }
    if _dec.error != 0 {
        st.error = 1 as ::core::ffi::c_int;
    }
    return frame_size / downsample;
}
pub fn celt_decode(
    st: &mut CELTDecoder,
    data: Option<&[u8]>,
    len: ::core::ffi::c_int,
    pcm: &mut [celt_int16],
    frame_size: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    let C: ::core::ffi::c_int = st.channels;
    let N: ::core::ffi::c_int = frame_size;
    let out_len = (C * N).max(0) as usize;
    if out_len > 0 && pcm.len() < out_len {
        return CELT_BAD_ARG;
    }
    let mut out: Vec<celt_sig> = vec![0.; out_len];
    let ret = celt_decode_with_ec_float(st, data, len, &mut out, frame_size);
    if ret > 0 as ::core::ffi::c_int {
        let mut j: ::core::ffi::c_int = 0;
        while j < C * ret {
            pcm[j as usize] = FLOAT2INT16(out[j as usize]);
            j += 1;
        }
    }
    return ret;
}
pub fn celt_decode_float(
    st: &mut CELTDecoder,
    data: Option<&[u8]>,
    len: ::core::ffi::c_int,
    pcm: &mut [::core::ffi::c_float],
    frame_size: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    return celt_decode_with_ec_float(st, data, len, pcm, frame_size);
}

pub fn celt_strerror(error: i32) -> &'static str {
    const ERROR_STRINGS: [&str; 8] = [
        "success",
        "invalid argument",
        "buffer too small",
        "internal error",
        "corrupted stream",
        "request not implemented",
        "invalid state",
        "memory allocation failed",
    ];
    if error > 0 || error < -7 {
        "unknown error"
    } else {
        ERROR_STRINGS[(-error) as usize]
    }
}
pub const CELT_OK: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
pub const CELT_BAD_ARG: ::core::ffi::c_int = -(1 as ::core::ffi::c_int);
pub const CELT_BUFFER_TOO_SMALL: ::core::ffi::c_int = -(2 as ::core::ffi::c_int);
pub const CELT_INTERNAL_ERROR: ::core::ffi::c_int = -(3 as ::core::ffi::c_int);
pub const CELT_CORRUPTED_DATA: ::core::ffi::c_int = -(4 as ::core::ffi::c_int);
pub const CELT_UNIMPLEMENTED: ::core::ffi::c_int = -(5 as ::core::ffi::c_int);
pub const CELT_ALLOC_FAIL: ::core::ffi::c_int = -(7 as ::core::ffi::c_int);
pub const CELT_SET_COMPLEXITY_REQUEST: ::core::ffi::c_int = 2;
pub const CELT_SET_PREDICTION_REQUEST: ::core::ffi::c_int = 4;
pub const CELT_SET_BITRATE_REQUEST: ::core::ffi::c_int = 6;
pub const CELT_RESET_STATE_REQUEST: ::core::ffi::c_int = 8;
pub const CELT_RESET_STATE: ::core::ffi::c_int = CELT_RESET_STATE_REQUEST;
pub const CELT_SET_VBR_CONSTRAINT_REQUEST: ::core::ffi::c_int = 10;
pub const CELT_SET_VBR_REQUEST: ::core::ffi::c_int = 12;
pub const CELT_SET_INPUT_CLIPPING_REQUEST: ::core::ffi::c_int = 14;
pub const CELT_GET_AND_CLEAR_ERROR_REQUEST: ::core::ffi::c_int = 15;
pub const CELT_GET_LOOKAHEAD_REQUEST: ::core::ffi::c_int = 17;
pub const CELT_SET_CHANNELS_REQUEST: ::core::ffi::c_int = 18;
pub const CELT_SET_LOSS_PERC_REQUEST: ::core::ffi::c_int = 20;
pub const CELT_SET_START_BAND_REQUEST: ::core::ffi::c_int = 10000;
pub const CELT_SET_END_BAND_REQUEST: ::core::ffi::c_int = 10001;
pub const MAX_PERIOD: ::core::ffi::c_int = 1024 as ::core::ffi::c_int;
pub const BITRES: ::core::ffi::c_int = 3 as ::core::ffi::c_int;
#[inline]
fn ec_get_error(_this: &ec_ctx) -> ::core::ffi::c_int {
    return _this.error;
}
#[inline]
fn ec_tell(_this: &ec_ctx) -> ::core::ffi::c_int {
    return _this.nbits_total - (EC_CLZ0 - _this.rng.leading_zeros() as i32);
}
pub const SPREAD_NONE: ::core::ffi::c_int = 0 as ::core::ffi::c_int;
pub const SPREAD_NORMAL: ::core::ffi::c_int = 2 as ::core::ffi::c_int;
pub const LPC_ORDER: ::core::ffi::c_int = 24 as ::core::ffi::c_int;
pub const CHAR_BIT: ::core::ffi::c_int = __CHAR_BIT__;
pub const __CHAR_BIT__: ::core::ffi::c_int = 8 as ::core::ffi::c_int;
pub const EC_CLZ0: ::core::ffi::c_int = ::core::mem::size_of::<::core::ffi::c_uint>()
    as ::core::ffi::c_int * CHAR_BIT;
