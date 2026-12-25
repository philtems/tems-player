// SPDX-License-Identifier: GPL-3.0-only

//! Entropy-operation records shared with balrogg's C hook layer.
//!
//! The C code tags every `ec_dec_*` call with an `OREC_S_*` site id; the
//! model uses it to select context. The values below are copied from
//! `src/opus/ent.h` and must not be renumbered.

/// Site ids (`OREC_S_*`).
pub mod site {
    /// `OREC_S_NONE`.
    pub const OREC_S_NONE: i32 = 0;
    /// `OREC_S_SILK_VAD`.
    pub const OREC_S_SILK_VAD: i32 = 1;
    /// `OREC_S_SILK_LBRR_FLAG`.
    pub const OREC_S_SILK_LBRR_FLAG: i32 = 2;
    /// `OREC_S_SILK_LBRR_SYM`.
    pub const OREC_S_SILK_LBRR_SYM: i32 = 3;
    /// `OREC_S_SILK_STEREO_PRED`.
    pub const OREC_S_SILK_STEREO_PRED: i32 = 4;
    /// `OREC_S_SILK_STEREO_IX0`.
    pub const OREC_S_SILK_STEREO_IX0: i32 = 5;
    /// `OREC_S_SILK_STEREO_IX1`.
    pub const OREC_S_SILK_STEREO_IX1: i32 = 6;
    /// `OREC_S_SILK_MID_ONLY`.
    pub const OREC_S_SILK_MID_ONLY: i32 = 7;
    /// `OREC_S_SILK_TYPE_VAD`.
    pub const OREC_S_SILK_TYPE_VAD: i32 = 8;
    /// `OREC_S_SILK_TYPE_NOVAD`.
    pub const OREC_S_SILK_TYPE_NOVAD: i32 = 9;
    /// `OREC_S_SILK_GAIN_DELTA0`.
    pub const OREC_S_SILK_GAIN_DELTA0: i32 = 10;
    /// `OREC_S_SILK_GAIN_MSB`.
    pub const OREC_S_SILK_GAIN_MSB: i32 = 11;
    /// `OREC_S_SILK_GAIN_LSB`.
    pub const OREC_S_SILK_GAIN_LSB: i32 = 12;
    /// `OREC_S_SILK_GAIN_DELTA`.
    pub const OREC_S_SILK_GAIN_DELTA: i32 = 13;
    /// `OREC_S_SILK_NLSF_CB1`.
    pub const OREC_S_SILK_NLSF_CB1: i32 = 14;
    /// `OREC_S_SILK_NLSF_RES`.
    pub const OREC_S_SILK_NLSF_RES: i32 = 15;
    /// `OREC_S_SILK_NLSF_EXT_LO`.
    pub const OREC_S_SILK_NLSF_EXT_LO: i32 = 16;
    /// `OREC_S_SILK_NLSF_EXT_HI`.
    pub const OREC_S_SILK_NLSF_EXT_HI: i32 = 17;
    /// `OREC_S_SILK_NLSF_INTERP`.
    pub const OREC_S_SILK_NLSF_INTERP: i32 = 18;
    /// `OREC_S_SILK_LAG_DELTA`.
    pub const OREC_S_SILK_LAG_DELTA: i32 = 19;
    /// `OREC_S_SILK_LAG_ABS`.
    pub const OREC_S_SILK_LAG_ABS: i32 = 20;
    /// `OREC_S_SILK_LAG_LOW`.
    pub const OREC_S_SILK_LAG_LOW: i32 = 21;
    /// `OREC_S_SILK_CONTOUR`.
    pub const OREC_S_SILK_CONTOUR: i32 = 22;
    /// `OREC_S_SILK_PER_INDEX`.
    pub const OREC_S_SILK_PER_INDEX: i32 = 23;
    /// `OREC_S_SILK_LTP_GAIN`.
    pub const OREC_S_SILK_LTP_GAIN: i32 = 24;
    /// `OREC_S_SILK_LTP_SCALE`.
    pub const OREC_S_SILK_LTP_SCALE: i32 = 25;
    /// `OREC_S_SILK_SEED`.
    pub const OREC_S_SILK_SEED: i32 = 26;
    /// `OREC_S_SILK_RATE_LEVEL`.
    pub const OREC_S_SILK_RATE_LEVEL: i32 = 27;
    /// `OREC_S_SILK_PULSES`.
    pub const OREC_S_SILK_PULSES: i32 = 28;
    /// `OREC_S_SILK_PULSES_MORE`.
    pub const OREC_S_SILK_PULSES_MORE: i32 = 29;
    /// `OREC_S_SILK_LSB`.
    pub const OREC_S_SILK_LSB: i32 = 30;
    /// `OREC_S_SILK_SHELL`.
    pub const OREC_S_SILK_SHELL: i32 = 31;
    /// `OREC_S_SILK_SIGN`.
    pub const OREC_S_SILK_SIGN: i32 = 32;
    /// `OREC_S_CELT_SILENCE`.
    pub const OREC_S_CELT_SILENCE: i32 = 40;
    /// `OREC_S_CELT_PF_FLAG`.
    pub const OREC_S_CELT_PF_FLAG: i32 = 41;
    /// `OREC_S_CELT_PF_OCTAVE`.
    pub const OREC_S_CELT_PF_OCTAVE: i32 = 42;
    /// `OREC_S_CELT_PF_PITCH`.
    pub const OREC_S_CELT_PF_PITCH: i32 = 43;
    /// `OREC_S_CELT_PF_GAIN`.
    pub const OREC_S_CELT_PF_GAIN: i32 = 44;
    /// `OREC_S_CELT_PF_TAPSET`.
    pub const OREC_S_CELT_PF_TAPSET: i32 = 45;
    /// `OREC_S_CELT_TRANSIENT`.
    pub const OREC_S_CELT_TRANSIENT: i32 = 46;
    /// `OREC_S_CELT_INTRA`.
    pub const OREC_S_CELT_INTRA: i32 = 47;
    /// `OREC_S_CELT_COARSE`.
    pub const OREC_S_CELT_COARSE: i32 = 48;
    /// `OREC_S_CELT_COARSE_SMALL`.
    pub const OREC_S_CELT_COARSE_SMALL: i32 = 49;
    /// `OREC_S_CELT_COARSE_BIT`.
    pub const OREC_S_CELT_COARSE_BIT: i32 = 50;
    /// `OREC_S_CELT_TF`.
    pub const OREC_S_CELT_TF: i32 = 51;
    /// `OREC_S_CELT_TF_SELECT`.
    pub const OREC_S_CELT_TF_SELECT: i32 = 52;
    /// `OREC_S_CELT_SPREAD`.
    pub const OREC_S_CELT_SPREAD: i32 = 53;
    /// `OREC_S_CELT_DYNALLOC`.
    pub const OREC_S_CELT_DYNALLOC: i32 = 54;
    /// `OREC_S_CELT_TRIM`.
    pub const OREC_S_CELT_TRIM: i32 = 55;
    /// `OREC_S_CELT_SKIP`.
    pub const OREC_S_CELT_SKIP: i32 = 56;
    /// `OREC_S_CELT_INTENSITY`.
    pub const OREC_S_CELT_INTENSITY: i32 = 57;
    /// `OREC_S_CELT_DUAL`.
    pub const OREC_S_CELT_DUAL: i32 = 58;
    /// `OREC_S_CELT_FINE`.
    pub const OREC_S_CELT_FINE: i32 = 59;
    /// `OREC_S_CELT_THETA`.
    pub const OREC_S_CELT_THETA: i32 = 60;
    /// `OREC_S_CELT_INV`.
    pub const OREC_S_CELT_INV: i32 = 61;
    /// `OREC_S_CELT_SIGN1`.
    pub const OREC_S_CELT_SIGN1: i32 = 62;
    /// `OREC_S_CELT_SIDE_SIGN`.
    pub const OREC_S_CELT_SIDE_SIGN: i32 = 63;
    /// `OREC_S_CELT_PVQ`.
    pub const OREC_S_CELT_PVQ: i32 = 64;
    /// `OREC_S_CELT_ANTICOLLAPSE`.
    pub const OREC_S_CELT_ANTICOLLAPSE: i32 = 65;
    /// `OREC_S_CELT_FINALISE`.
    pub const OREC_S_CELT_FINALISE: i32 = 66;
    /// `OREC_S_OPUS_REDUNDANCY`.
    pub const OREC_S_OPUS_REDUNDANCY: i32 = 70;
    /// `OREC_S_OPUS_CELT_TO_SILK`.
    pub const OREC_S_OPUS_CELT_TO_SILK: i32 = 71;
    /// `OREC_S_OPUS_RED_BYTES`.
    pub const OREC_S_OPUS_RED_BYTES: i32 = 72;
}

/// Kind of entropy operation recorded by the hook layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OpKind {
    /// `ec_dec_icdf`.
    Icdf = 0,
    /// `ec_dec_icdf16`.
    Icdf16 = 1,
    /// `ec_dec_bit_logp`.
    Logp = 2,
    /// `ec_dec_bits`.
    Bits = 3,
    /// `ec_dec_uint`.
    Uint = 4,
    /// `ec_laplace_decode`.
    Laplace = 5,
    /// CELT theta.
    Theta = 6,
}

/// One recorded entropy operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Op {
    /// Operation kind.
    pub kind: OpKind,
    /// Recording site (`site::OREC_S_*`).
    pub site: i32,
    /// Decoded value (symbol index, bit, signed Laplace/theta value).
    pub v: i32,
    /// Table shift (`ftb`), or bit count for `Bits`, or mode for `Theta`.
    pub ftb: u32,
    /// Symbol count / interval top; `0` where unused.
    pub nsym: u32,
    /// Auxiliary interval value (`fs` for Laplace, N for theta).
    pub aux: u32,
    /// Theta stereo context (the C `orec_thst` global).
    pub stereo: bool,
}

impl Op {
    /// A blank record; callers fill in the operation fields.
    pub fn new(kind: OpKind, site: i32) -> Self {
        Self {
            kind,
            site,
            v: 0,
            ftb: 0,
            nsym: 0,
            aux: 0,
            stereo: false,
        }
    }
}

/// A logged operation plus the decoder storage at the time it was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoggedOp {
    /// The operation.
    pub op: Op,
    /// `ec_dec.storage` when the operation was recorded.
    pub storage: u32,
}
