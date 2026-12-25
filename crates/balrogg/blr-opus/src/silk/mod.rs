// SPDX-License-Identifier: GPL-3.0-only

//! SILK decoding (indices, pulses, signs), ported from `silk_*.c`.
//!
//! balrogg's SILK decoder is a parser: it drives the range decoder and the
//! model records the indices; no LPC/LTP synthesis is performed.

#![allow(non_upper_case_globals)]

pub mod dec;
pub mod tables;

/// Decoder channels.
pub const DECODER_NUM_CHANNELS: usize = 2;
/// Maximum frames per packet.
pub const MAX_FRAMES_PER_PACKET: usize = 3;
/// Maximum internal rate.
pub const MAX_FS_KHZ: i32 = 16;
/// Maximum API rate.
pub const MAX_API_FS_KHZ: i32 = 48;
/// Subframe duration in ms.
pub const SUB_FRAME_LENGTH_MS: i32 = 5;
/// Maximum subframes.
pub const MAX_NB_SUBFR: usize = 4;
/// Maximum frame length in samples.
pub const MAX_FRAME_LENGTH: usize = 320;
/// Shell-codec block length.
pub const SHELL_CODEC_FRAME_LENGTH: usize = 16;
/// log2 of the shell block length.
pub const LOG2_SHELL_CODEC_FRAME_LENGTH: i32 = 4;
/// Maximum shell blocks.
pub const MAX_NB_SHELL_BLOCKS: usize = 20;
/// Rate levels.
pub const N_RATE_LEVELS: usize = 10;
/// Maximum pulses in a block.
pub const SILK_MAX_PULSES: i32 = 16;
/// Maximum LPC order.
pub const MAX_LPC_ORDER: usize = 16;
/// Minimum LPC order.
pub const MIN_LPC_ORDER: usize = 10;
/// NLSF maximum amplitude.
pub const NLSF_QUANT_MAX_AMPLITUDE: i32 = 4;
/// Conditional coding.
pub const CODE_INDEPENDENTLY: i32 = 0;
/// Conditional coding without LTP scaling.
pub const CODE_INDEPENDENTLY_NO_LTP_SCALING: i32 = 1;
/// Conditional coding.
pub const CODE_CONDITIONALLY: i32 = 2;
/// Normal decode.
pub const FLAG_DECODE_NORMAL: i32 = 0;
/// Packet loss.
pub const FLAG_PACKET_LOST: i32 = 1;
/// LBRR decode.
pub const FLAG_DECODE_LBRR: i32 = 2;
/// No error.
pub const SILK_NO_ERROR: i32 = 0;
/// Invalid sampling frequency.
pub const SILK_DEC_INVALID_SAMPLING_FREQUENCY: i32 = -200;
/// Invalid frame size.
pub const SILK_DEC_INVALID_FRAME_SIZE: i32 = -203;
/// Signal type: no voice activity.
pub const TYPE_NO_VOICE_ACTIVITY: i32 = 0;
/// Signal type: unvoiced.
pub const TYPE_UNVOICED: i32 = 1;
/// Signal type: voiced.
pub const TYPE_VOICED: i32 = 2;

/// `silk_NLSF_CB_struct`.
pub struct NlsfCb {
    /// Number of codebook vectors.
    pub n_vectors: i32,
    /// LPC order.
    pub order: i32,
    /// Quantisation step in Q16.
    pub quant_step_size_q16: i32,
    /// Inverse quantisation step in Q6.
    pub inv_quant_step_size_q6: i32,
    /// CB1 NLSF values.
    pub cb1_nlsf_q8: &'static [u8],
    /// CB1 weights.
    pub cb1_wght_q9: &'static [i16],
    /// CB1 inverse CDF.
    pub cb1_icdf: &'static [u8],
    /// Prediction coefficients.
    pub pred_q8: &'static [u8],
    /// Entropy-coding selection.
    pub ec_sel: &'static [u8],
    /// Entropy-coding inverse CDF.
    pub ec_icdf: &'static [u8],
    /// Entropy-coding rates.
    pub ec_rates_q5: &'static [u8],
    /// Minimum deltas.
    pub delta_min_q15: &'static [i16],
}

/// `SideInfoIndices`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SideInfoIndices {
    /// Gain indices.
    pub gains_indices: [i8; MAX_NB_SUBFR],
    /// LTP indices.
    pub ltp_index: [i8; MAX_NB_SUBFR],
    /// NLSF indices.
    pub nlsf_indices: [i8; MAX_LPC_ORDER + 1],
    /// Pitch lag.
    pub lag_index: i16,
    /// Pitch contour.
    pub contour_index: i8,
    /// Signal type.
    pub signal_type: i8,
    /// Quantisation offset type.
    pub quant_offset_type: i8,
    /// NLSF interpolation coefficient.
    pub nlsf_interp_coef_q2: i8,
    /// PER index.
    pub per_index: i8,
    /// LTP scale index.
    pub ltp_scale_index: i8,
    /// Seed.
    pub seed: i8,
}

/// `silk_decoder_state`.
#[derive(Clone)]
pub struct SilkDecoderState {
    /// Sampling rate in kHz.
    pub fs_khz: i32,
    /// Number of subframes.
    pub nb_subfr: i32,
    /// Frame length.
    pub frame_length: i32,
    /// Subframe length.
    pub subfr_length: i32,
    /// LPC order.
    pub lpc_order: i32,
    /// Pitch lag low-bits table.
    pub pitch_lag_low_bits_icdf: &'static [u8],
    /// Pitch contour table.
    pub pitch_contour_icdf: &'static [u8],
    /// NLSF codebook.
    pub nlsf_cb: &'static NlsfCb,
    /// Frames decoded.
    pub n_frames_decoded: i32,
    /// Frames per packet.
    pub n_frames_per_packet: i32,
    /// Previous signal type.
    pub ec_prev_signal_type: i32,
    /// Previous lag.
    pub ec_prev_lag_index: i16,
    /// VAD flags.
    pub vad_flags: [i32; MAX_FRAMES_PER_PACKET],
    /// LBRR flag.
    pub lbrr_flag: i32,
    /// LBRR flags.
    pub lbrr_flags: [i32; MAX_FRAMES_PER_PACKET],
    /// Side info.
    pub indices: SideInfoIndices,
}

impl Default for SilkDecoderState {
    fn default() -> Self {
        Self {
            fs_khz: 0,
            nb_subfr: 0,
            frame_length: 0,
            subfr_length: 0,
            lpc_order: 0,
            pitch_lag_low_bits_icdf: &tables::silk_uniform4_iCDF,
            pitch_contour_icdf: &tables::silk_pitch_contour_iCDF,
            nlsf_cb: &tables::NLSF_CB_NB_MB,
            n_frames_decoded: 0,
            n_frames_per_packet: 0,
            ec_prev_signal_type: 0,
            ec_prev_lag_index: 0,
            vad_flags: [0; MAX_FRAMES_PER_PACKET],
            lbrr_flag: 0,
            lbrr_flags: [0; MAX_FRAMES_PER_PACKET],
            indices: SideInfoIndices::default(),
        }
    }
}

/// `silk_decoder`.
#[derive(Clone, Default)]
pub struct SilkDecoder {
    /// Per-channel state.
    pub channel_state: [SilkDecoderState; DECODER_NUM_CHANNELS],
    /// API channels.
    pub n_channels_api: i32,
    /// Internal channels.
    pub n_channels_internal: i32,
    /// Previous mid-only flag.
    pub prev_decode_only_middle: i32,
}

/// `silk_DecControlStruct`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SilkDecControl {
    /// API channels.
    pub n_channels_api: i32,
    /// Internal channels.
    pub n_channels_internal: i32,
    /// API sample rate.
    pub api_sample_rate: i32,
    /// Internal sample rate.
    pub internal_sample_rate: i32,
    /// Payload size in ms.
    pub payload_size_ms: i32,
}
