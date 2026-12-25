//! Shared data types used across the translated CELT modules.
//!
//! All buffers and tables are owned Rust collections; there are no raw
//! pointers in these types.

#![allow(non_snake_case)]

use core::ffi::c_int;

/// Entropy-coder state shared by the encoder and decoder.
#[derive(Clone)]
pub struct ec_ctx {
    pub buf: Vec<u8>,
    pub storage: u32,
    pub end_offs: u32,
    pub end_window: u32,
    pub nend_bits: c_int,
    pub nbits_total: c_int,
    pub offs: u32,
    pub rng: u32,
    pub val: u32,
    pub ext: u32,
    pub rem: c_int,
    pub error: c_int,
}

/// CELT mode description.
#[derive(Clone)]
pub struct CELTMode {
    pub Fs: i32,
    pub overlap: c_int,
    pub nbEBands: c_int,
    pub effEBands: c_int,
    pub preemph: [f32; 4],
    pub eBands: Vec<i16>,
    pub nbAllocVectors: c_int,
    pub allocVectors: Vec<u8>,
    pub mdct: mdct_lookup,
    pub window: Vec<f32>,
    pub maxLM: c_int,
    pub nbShortMdcts: c_int,
    pub shortMdctSize: c_int,
    pub logN: Vec<i16>,
    pub cache: PulseCache,
}

/// Pulse cache tables owned by a mode.
#[derive(Clone)]
pub struct PulseCache {
    pub size: c_int,
    pub index: Vec<i16>,
    pub bits: Vec<u8>,
    pub caps: Vec<u8>,
}

/// MDCT lookup tables.
#[derive(Clone)]
pub struct mdct_lookup {
    pub n: c_int,
    pub maxshift: c_int,
    pub kfft: Vec<kiss_fft_state>,
    pub trig: Vec<f32>,
}

/// FFT state.
#[derive(Clone)]
pub struct kiss_fft_state {
    pub nfft: c_int,
    pub scale: f32,
    pub shift: c_int,
    pub factors: [i16; 16],
    pub bitrev: Vec<i16>,
    pub twiddles: Vec<kiss_twiddle_cpx>,
}

/// Complex twiddle factor.
#[derive(Copy, Clone)]
#[repr(C)]
pub struct kiss_twiddle_cpx {
    pub r: f32,
    pub i: f32,
}

/// Complex FFT sample.
#[derive(Copy, Clone)]
#[repr(C)]
pub struct kiss_fft_cpx {
    pub r: f32,
    pub i: f32,
}
