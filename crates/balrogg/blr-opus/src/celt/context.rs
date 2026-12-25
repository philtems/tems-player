// SPDX-License-Identifier: GPL-3.0-only

//! Per-operation CELT context.
//!
//! The C model reads globals such as `orec_band`, `orec_ch` and `orec_pvqN`
//! that the decoder sets before each entropy operation. The Rust model gets
//! the same information through this struct.

/// Context attached to the next entropy operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CeltContext {
    /// Current band (`orec_band`).
    pub band: i32,
    /// Secondary band (`orec_band1`).
    pub band1: i32,
    /// Channel (`orec_ch`).
    pub ch: i32,
    /// Intra flag (`orec_intra`).
    pub intra: i32,
    /// LM (`orec_LM`).
    pub lm: i32,
    /// Band LM (`orec_bLM`).
    pub b_lm: i32,
    /// Fine-energy bit count (`orec_ftb`).
    pub ftb: i32,
    /// Spreading decision (`orec_spread`).
    pub spread: i32,
    /// Transient flag (`orec_trans`).
    pub trans: i32,
    /// Frame start (`orec_fstart`).
    pub fstart: i32,
    /// Frame length (`orec_flen`).
    pub flen: i32,
    /// Channel count (`orec_C`).
    pub c: i32,
    /// Allocation trim (`orec_trim`).
    pub trim: i32,
    /// Start band (`orec_bstart`).
    pub bstart: i32,
    /// End band (`orec_bend`).
    pub bend: i32,
    /// PVQ N (`orec_pvqN`).
    pub pvq_n: i32,
    /// PVQ K (`orec_pvqK`).
    pub pvq_k: i32,
    /// PVQ offset (`orec_pvqoff`).
    pub pvqoff: i32,
    /// PVQ role (`orec_pvqrole`).
    pub pvqrole: i32,
    /// Split depth (`orec_pdep`).
    pub pdep: i32,
    /// Split band (`orec_pb`).
    pub pb: i32,
    /// Split B (`orec_pB`).
    pub p_b: i32,
    /// TF change (`orec_tfc`).
    pub tfc: i32,
    /// Frame counter (`orec_frame`).
    pub frame: i32,
    /// CELT frame counter (`orec_cframe`).
    pub cframe: i32,
    /// Fine quantisation (`orec_fq`).
    pub fq: [i32; 32],
    /// Fine priority (`orec_fpri`).
    pub fpri: [i32; 32],
}
