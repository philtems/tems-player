// SPDX-License-Identifier: GPL-3.0-only

//! SILK parser stages, ported from `silk_indices.c`, `silk_pulses.c`,
//! `silk_shell.c`, `silk_signs.c`, `silk_stereo.c`, `silk_nlsf_unpack.c`
//! and `silk_dec.c`.
#![allow(clippy::needless_range_loop)]
#![allow(clippy::unnecessary_cast)]

use crate::hooks::{Hook, Model};
use crate::silk::tables;
use crate::silk::*;
use crate::trace::site;

const NLSF_EXT_MAX: i32 = 2 * NLSF_QUANT_MAX_AMPLITUDE;

/// `silk_NLSF_unpack`.
pub fn nlsf_unpack(
    ec_ix: &mut [i16; MAX_LPC_ORDER],
    pred_q8: &mut [u8; MAX_LPC_ORDER],
    cb: &NlsfCb,
    cb1_index: i32,
) {
    let base = (cb1_index * cb.order / 2) as usize;
    let order = cb.order as usize;
    for i in (0..order).step_by(2) {
        let entry = cb.ec_sel[base + i / 2];
        ec_ix[i] = (((entry >> 1) & 7) as i32 * (NLSF_EXT_MAX + 1)) as i16;
        pred_q8[i] = cb.pred_q8[i + (entry as usize & 1) * (order - 1)];
        ec_ix[i + 1] = (((entry >> 5) & 7) as i32 * (NLSF_EXT_MAX + 1)) as i16;
        pred_q8[i + 1] = cb.pred_q8[i + ((entry >> 4) as usize & 1) * (order - 1) + 1];
    }
}

/// `silk_decode_indices`.
pub fn decode_indices<M: Model>(
    st: &mut SilkDecoderState,
    h: &mut Hook<M>,
    frame_index: i32,
    decode_lbrr: bool,
    cond_coding: i32,
) {
    let mut ec_ix = [0i16; MAX_LPC_ORDER];
    let mut pred_q8 = [0u8; MAX_LPC_ORDER];

    let ix = if decode_lbrr || st.vad_flags[frame_index as usize] != 0 {
        h.dec_icdf(
            &tables::silk_type_offset_VAD_iCDF,
            8,
            site::OREC_S_SILK_TYPE_VAD,
        ) + 2
    } else {
        h.dec_icdf(
            &tables::silk_type_offset_no_VAD_iCDF,
            8,
            site::OREC_S_SILK_TYPE_NOVAD,
        )
    };
    st.indices.signal_type = (ix >> 1) as i8;
    st.indices.quant_offset_type = (ix & 1) as i8;

    if cond_coding == CODE_CONDITIONALLY {
        st.indices.gains_indices[0] = h.dec_icdf(
            &tables::silk_delta_gain_iCDF,
            8,
            site::OREC_S_SILK_GAIN_DELTA0,
        ) as i8;
    } else {
        let msb = h.dec_icdf(
            &tables::silk_gain_iCDF[st.indices.signal_type as usize],
            8,
            site::OREC_S_SILK_GAIN_MSB,
        );
        st.indices.gains_indices[0] = ((msb << 3) as i8).wrapping_add(h.dec_icdf(
            &tables::silk_uniform8_iCDF,
            8,
            site::OREC_S_SILK_GAIN_LSB,
        ) as i8);
    }
    for i in 1..st.nb_subfr as usize {
        st.indices.gains_indices[i] = h.dec_icdf(
            &tables::silk_delta_gain_iCDF,
            8,
            site::OREC_S_SILK_GAIN_DELTA,
        ) as i8;
    }

    let cb = st.nlsf_cb;
    let cb1_off = ((st.indices.signal_type >> 1) as usize) * cb.n_vectors as usize;
    st.indices.nlsf_indices[0] =
        h.dec_icdf(&cb.cb1_icdf[cb1_off..], 8, site::OREC_S_SILK_NLSF_CB1) as i8;
    nlsf_unpack(
        &mut ec_ix,
        &mut pred_q8,
        cb,
        st.indices.nlsf_indices[0] as i32,
    );
    for i in 0..cb.order as usize {
        let mut ix = h.dec_icdf(
            &cb.ec_icdf[ec_ix[i] as usize..],
            8,
            site::OREC_S_SILK_NLSF_RES,
        );
        if ix == 0 {
            ix -= h.dec_icdf(
                &tables::silk_NLSF_EXT_iCDF,
                8,
                site::OREC_S_SILK_NLSF_EXT_LO,
            );
        } else if ix == NLSF_EXT_MAX {
            ix += h.dec_icdf(
                &tables::silk_NLSF_EXT_iCDF,
                8,
                site::OREC_S_SILK_NLSF_EXT_HI,
            );
        }
        st.indices.nlsf_indices[i + 1] = (ix - NLSF_QUANT_MAX_AMPLITUDE) as i8;
    }

    if st.nb_subfr as usize == MAX_NB_SUBFR {
        st.indices.nlsf_interp_coef_q2 = h.dec_icdf(
            &tables::silk_NLSF_interpolation_factor_iCDF,
            8,
            site::OREC_S_SILK_NLSF_INTERP,
        ) as i8;
    } else {
        st.indices.nlsf_interp_coef_q2 = 4;
    }

    if st.indices.signal_type as i32 == TYPE_VOICED {
        let mut decode_absolute_lag = true;
        if cond_coding == CODE_CONDITIONALLY && st.ec_prev_signal_type == TYPE_VOICED {
            let mut delta = h.dec_icdf(
                &tables::silk_pitch_delta_iCDF,
                8,
                site::OREC_S_SILK_LAG_DELTA,
            );
            if delta > 0 {
                delta -= 9;
                st.indices.lag_index = (st.ec_prev_lag_index as i32 + delta) as i16;
                decode_absolute_lag = false;
            }
        }
        if decode_absolute_lag {
            st.indices.lag_index =
                (h.dec_icdf(&tables::silk_pitch_lag_iCDF, 8, site::OREC_S_SILK_LAG_ABS)
                    * (st.fs_khz >> 1)) as i16;
            st.indices.lag_index +=
                h.dec_icdf(st.pitch_lag_low_bits_icdf, 8, site::OREC_S_SILK_LAG_LOW) as i16;
        }
        st.ec_prev_lag_index = st.indices.lag_index;

        st.indices.contour_index =
            h.dec_icdf(st.pitch_contour_icdf, 8, site::OREC_S_SILK_CONTOUR) as i8;
        st.indices.per_index = h.dec_icdf(
            &tables::silk_LTP_per_index_iCDF,
            8,
            site::OREC_S_SILK_PER_INDEX,
        ) as i8;
        let ltp = tables::ltp_gain_icdf(st.indices.per_index as i32);
        for k in 0..st.nb_subfr as usize {
            st.indices.ltp_index[k] = h.dec_icdf(ltp, 8, site::OREC_S_SILK_LTP_GAIN) as i8;
        }
        if cond_coding == CODE_INDEPENDENTLY {
            st.indices.ltp_scale_index =
                h.dec_icdf(&tables::silk_LTPscale_iCDF, 8, site::OREC_S_SILK_LTP_SCALE) as i8;
        } else {
            st.indices.ltp_scale_index = 0;
        }
    }
    st.ec_prev_signal_type = st.indices.signal_type as i32;

    st.indices.seed = h.dec_icdf(&tables::silk_uniform4_iCDF, 8, site::OREC_S_SILK_SEED) as i8;
}

fn decode_split<M: Model>(h: &mut Hook<M>, p: i32, table: &[u8]) -> (i16, i16) {
    if p > 0 {
        let off = tables::silk_shell_code_table_offsets[p as usize] as usize;
        let a = h.dec_icdf(&table[off..], 8, site::OREC_S_SILK_SHELL) as i16;
        (a, (p - a as i32) as i16)
    } else {
        (0, 0)
    }
}

/// `silk_shell_decoder`.
pub fn shell_decoder<M: Model>(pulses0: &mut [i16], h: &mut Hook<M>, pulses4: i32) {
    let mut pulses3 = [0i16; 2];
    let mut pulses2 = [0i16; 4];
    let mut pulses1 = [0i16; 8];

    macro_rules! split {
        ($arr:ident, $i:expr, $j:expr, $p:expr, $tab:expr) => {{
            let (a, b) = decode_split(h, $p, $tab);
            $arr[$i] = a;
            $arr[$j] = b;
        }};
    }

    split!(pulses3, 0, 1, pulses4, &tables::silk_shell_code_table3);
    split!(
        pulses2,
        0,
        1,
        pulses3[0] as i32,
        &tables::silk_shell_code_table2
    );
    split!(
        pulses1,
        0,
        1,
        pulses2[0] as i32,
        &tables::silk_shell_code_table1
    );
    split!(
        pulses0,
        0,
        1,
        pulses1[0] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses0,
        2,
        3,
        pulses1[1] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses1,
        2,
        3,
        pulses2[1] as i32,
        &tables::silk_shell_code_table1
    );
    split!(
        pulses0,
        4,
        5,
        pulses1[2] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses0,
        6,
        7,
        pulses1[3] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses2,
        2,
        3,
        pulses3[1] as i32,
        &tables::silk_shell_code_table2
    );
    split!(
        pulses1,
        4,
        5,
        pulses2[2] as i32,
        &tables::silk_shell_code_table1
    );
    split!(
        pulses0,
        8,
        9,
        pulses1[4] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses0,
        10,
        11,
        pulses1[5] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses1,
        6,
        7,
        pulses2[3] as i32,
        &tables::silk_shell_code_table1
    );
    split!(
        pulses0,
        12,
        13,
        pulses1[6] as i32,
        &tables::silk_shell_code_table0
    );
    split!(
        pulses0,
        14,
        15,
        pulses1[7] as i32,
        &tables::silk_shell_code_table0
    );
}

/// `silk_decode_signs`.
pub fn decode_signs<M: Model>(
    h: &mut Hook<M>,
    pulses: &mut [i16],
    length: i32,
    signal_type: i32,
    quant_offset_type: i32,
    sum_pulses: &[i32],
) {
    let off = 7 * (quant_offset_type + (signal_type << 1)) as usize;
    let icdf_ptr = &tables::silk_sign_iCDF[off..];
    let n =
        ((length + SHELL_CODEC_FRAME_LENGTH as i32 / 2) >> LOG2_SHELL_CODEC_FRAME_LENGTH) as usize;
    for i in 0..n {
        let p = sum_pulses[i];
        if p > 0 {
            let icdf = [icdf_ptr[(p & 0x1F).min(6) as usize], 0u8];
            for j in 0..SHELL_CODEC_FRAME_LENGTH {
                let idx = i * SHELL_CODEC_FRAME_LENGTH + j;
                if pulses[idx] > 0 {
                    let v = h.dec_icdf(&icdf, 8, site::OREC_S_SILK_SIGN);
                    pulses[idx] = ((pulses[idx] as i32) * ((v << 1) - 1)) as i16;
                }
            }
        }
    }
}

/// `silk_decode_pulses`.
pub fn decode_pulses<M: Model>(
    h: &mut Hook<M>,
    pulses: &mut [i16],
    signal_type: i32,
    quant_offset_type: i32,
    frame_length: i32,
) {
    let rate_level = h.dec_icdf(
        &tables::silk_rate_levels_iCDF[(signal_type >> 1) as usize],
        8,
        site::OREC_S_SILK_RATE_LEVEL,
    ) as usize;
    let mut sum_pulses = [0i32; MAX_NB_SHELL_BLOCKS];
    let mut n_lshifts = [0i32; MAX_NB_SHELL_BLOCKS];

    let mut iter = frame_length >> LOG2_SHELL_CODEC_FRAME_LENGTH;
    if iter * (SHELL_CODEC_FRAME_LENGTH as i32) < frame_length {
        iter += 1;
    }
    let cdf = &tables::silk_pulses_per_block_iCDF[rate_level];
    for i in 0..iter as usize {
        sum_pulses[i] = h.dec_icdf(cdf, 8, site::OREC_S_SILK_PULSES);
        while sum_pulses[i] == SILK_MAX_PULSES + 1 {
            n_lshifts[i] += 1;
            let more = &tables::silk_pulses_per_block_iCDF[N_RATE_LEVELS - 1]
                [(n_lshifts[i] == 10) as usize..];
            sum_pulses[i] = h.dec_icdf(more, 8, site::OREC_S_SILK_PULSES_MORE);
        }
    }
    for i in 0..iter as usize {
        let at = i * SHELL_CODEC_FRAME_LENGTH;
        if sum_pulses[i] > 0 {
            let mut block = [0i16; SHELL_CODEC_FRAME_LENGTH];
            shell_decoder(&mut block, h, sum_pulses[i]);
            pulses[at..at + SHELL_CODEC_FRAME_LENGTH].copy_from_slice(&block);
        } else {
            pulses[at..at + SHELL_CODEC_FRAME_LENGTH].fill(0);
        }
    }
    for i in 0..iter as usize {
        if n_lshifts[i] > 0 {
            let nls = n_lshifts[i];
            for k in 0..SHELL_CODEC_FRAME_LENGTH {
                let idx = i * SHELL_CODEC_FRAME_LENGTH + k;
                let mut abs_q = pulses[idx] as i32;
                for _ in 0..nls {
                    abs_q <<= 1;
                    abs_q += h.dec_icdf(&tables::silk_lsb_iCDF, 8, site::OREC_S_SILK_LSB) as i32;
                }
                pulses[idx] = abs_q as i16;
            }
            sum_pulses[i] |= nls << 5;
        }
    }
    decode_signs(
        h,
        pulses,
        frame_length,
        signal_type,
        quant_offset_type,
        &sum_pulses,
    );
}

/// `silk_stereo_decode_pred`.
pub fn stereo_decode_pred<M: Model>(h: &mut Hook<M>) {
    let n = h.dec_icdf(
        &tables::silk_stereo_pred_joint_iCDF,
        8,
        site::OREC_S_SILK_STEREO_PRED,
    );
    let _ix0_2 = n / 5;
    let _ix1_2 = n - 5 * _ix0_2;
    for _ in 0..2 {
        h.dec_icdf(&tables::silk_uniform3_iCDF, 8, site::OREC_S_SILK_STEREO_IX0);
        h.dec_icdf(&tables::silk_uniform5_iCDF, 8, site::OREC_S_SILK_STEREO_IX1);
    }
}

/// `silk_stereo_decode_mid_only`.
pub fn stereo_decode_mid_only<M: Model>(h: &mut Hook<M>) -> i32 {
    h.dec_icdf(
        &tables::silk_stereo_only_code_mid_iCDF,
        8,
        site::OREC_S_SILK_MID_ONLY,
    )
}

fn decoder_set_fs(st: &mut SilkDecoderState, fs_khz: i32) {
    st.subfr_length = SUB_FRAME_LENGTH_MS * fs_khz;
    let frame_length = st.nb_subfr * st.subfr_length;
    if st.fs_khz != fs_khz || frame_length != st.frame_length {
        if fs_khz == 8 {
            st.pitch_contour_icdf = if st.nb_subfr as usize == MAX_NB_SUBFR {
                &tables::silk_pitch_contour_NB_iCDF
            } else {
                &tables::silk_pitch_contour_10_ms_NB_iCDF
            };
        } else {
            st.pitch_contour_icdf = if st.nb_subfr as usize == MAX_NB_SUBFR {
                &tables::silk_pitch_contour_iCDF
            } else {
                &tables::silk_pitch_contour_10_ms_iCDF
            };
        }
        if st.fs_khz != fs_khz {
            if fs_khz == 8 || fs_khz == 12 {
                st.lpc_order = MIN_LPC_ORDER as i32;
                st.nlsf_cb = &tables::NLSF_CB_NB_MB;
            } else {
                st.lpc_order = MAX_LPC_ORDER as i32;
                st.nlsf_cb = &tables::NLSF_CB_WB;
            }
            st.pitch_lag_low_bits_icdf = if fs_khz == 16 {
                &tables::silk_uniform8_iCDF
            } else if fs_khz == 12 {
                &tables::silk_uniform6_iCDF
            } else {
                &tables::silk_uniform4_iCDF
            };
        }
        st.fs_khz = fs_khz;
        st.frame_length = frame_length;
    }
}

fn decode_frame<M: Model>(
    st: &mut SilkDecoderState,
    h: &mut Hook<M>,
    lost_flag: i32,
    cond_coding: i32,
) {
    if lost_flag == FLAG_DECODE_NORMAL
        || (lost_flag == FLAG_DECODE_LBRR && st.lbrr_flags[st.n_frames_decoded as usize] == 1)
    {
        decode_indices(
            st,
            h,
            st.n_frames_decoded,
            lost_flag != FLAG_DECODE_NORMAL,
            cond_coding,
        );
        let mut pulses = vec![0i16; st.frame_length as usize];
        decode_pulses(
            h,
            &mut pulses,
            st.indices.signal_type as i32,
            st.indices.quant_offset_type as i32,
            st.frame_length,
        );
    }
}

/// `silk_Decode`.
pub fn decode<M: Model>(
    dec: &mut SilkDecoder,
    ctrl: &SilkDecControl,
    lost_flag: i32,
    new_packet: bool,
    h: &mut Hook<M>,
) -> i32 {
    h.sync_ctx();
    let mut decode_only_middle = 0;
    if new_packet {
        for n in 0..ctrl.n_channels_internal as usize {
            dec.channel_state[n].n_frames_decoded = 0;
        }
    }
    if ctrl.n_channels_internal > dec.n_channels_internal {
        dec.channel_state[1] = SilkDecoderState::default();
    }
    if dec.channel_state[0].n_frames_decoded == 0 {
        for n in 0..ctrl.n_channels_internal as usize {
            let st = &mut dec.channel_state[n];
            match ctrl.payload_size_ms {
                0 | 10 => {
                    st.n_frames_per_packet = 1;
                    st.nb_subfr = 2;
                }
                20 => {
                    st.n_frames_per_packet = 1;
                    st.nb_subfr = 4;
                }
                40 => {
                    st.n_frames_per_packet = 2;
                    st.nb_subfr = 4;
                }
                60 => {
                    st.n_frames_per_packet = 3;
                    st.nb_subfr = 4;
                }
                _ => return SILK_DEC_INVALID_FRAME_SIZE,
            }
            let fs_khz = (ctrl.internal_sample_rate >> 10) + 1;
            if fs_khz != 8 && fs_khz != 12 && fs_khz != 16 {
                return SILK_DEC_INVALID_SAMPLING_FREQUENCY;
            }
            decoder_set_fs(st, fs_khz);
        }
    }
    dec.n_channels_api = ctrl.n_channels_api;
    dec.n_channels_internal = ctrl.n_channels_internal;

    if ctrl.api_sample_rate > MAX_API_FS_KHZ * 1000 || ctrl.api_sample_rate < 8000 {
        return SILK_DEC_INVALID_SAMPLING_FREQUENCY;
    }

    if lost_flag != FLAG_PACKET_LOST && dec.channel_state[0].n_frames_decoded == 0 {
        for n in 0..ctrl.n_channels_internal as usize {
            let st = &mut dec.channel_state[n];
            for i in 0..st.n_frames_per_packet as usize {
                st.vad_flags[i] = i32::from(h.dec_bit_logp(1, site::OREC_S_SILK_VAD));
            }
            st.lbrr_flag = i32::from(h.dec_bit_logp(1, site::OREC_S_SILK_LBRR_FLAG));
        }
        for n in 0..ctrl.n_channels_internal as usize {
            let st = &mut dec.channel_state[n];
            st.lbrr_flags = [0; MAX_FRAMES_PER_PACKET];
            if st.lbrr_flag != 0 {
                if st.n_frames_per_packet == 1 {
                    st.lbrr_flags[0] = 1;
                } else {
                    let sym = h.dec_icdf(
                        tables::lbrr_flags_icdf(st.n_frames_per_packet),
                        8,
                        site::OREC_S_SILK_LBRR_SYM,
                    ) + 1;
                    for i in 0..st.n_frames_per_packet as usize {
                        st.lbrr_flags[i] = (sym >> i) & 1;
                    }
                }
            }
        }

        if lost_flag == FLAG_DECODE_NORMAL {
            for i in 0..dec.channel_state[0].n_frames_per_packet as usize {
                for n in 0..ctrl.n_channels_internal as usize {
                    if dec.channel_state[n].lbrr_flags[i] != 0 {
                        if ctrl.n_channels_internal == 2 && n == 0 {
                            stereo_decode_pred(h);
                            if dec.channel_state[1].lbrr_flags[i] == 0 {
                                decode_only_middle = stereo_decode_mid_only(h);
                            }
                        }
                        let cond = if i > 0 && dec.channel_state[n].lbrr_flags[i - 1] != 0 {
                            CODE_CONDITIONALLY
                        } else {
                            CODE_INDEPENDENTLY
                        };
                        let st = &mut dec.channel_state[n];
                        decode_indices(st, h, i as i32, true, cond);
                        let mut pulses = vec![0i16; st.frame_length as usize];
                        decode_pulses(
                            h,
                            &mut pulses,
                            st.indices.signal_type as i32,
                            st.indices.quant_offset_type as i32,
                            st.frame_length,
                        );
                    }
                }
            }
        }
    }

    if ctrl.n_channels_internal == 2 {
        let frame = dec.channel_state[0].n_frames_decoded;
        if lost_flag == FLAG_DECODE_NORMAL
            || (lost_flag == FLAG_DECODE_LBRR
                && dec.channel_state[0].lbrr_flags[frame as usize] == 1)
        {
            stereo_decode_pred(h);
            let mid_only = if (lost_flag == FLAG_DECODE_NORMAL
                && dec.channel_state[1].vad_flags[frame as usize] == 0)
                || (lost_flag == FLAG_DECODE_LBRR
                    && dec.channel_state[1].lbrr_flags[frame as usize] == 0)
            {
                stereo_decode_mid_only(h)
            } else {
                0
            };
            decode_only_middle = mid_only;
        }
    }

    let has_side = if lost_flag == FLAG_DECODE_NORMAL {
        decode_only_middle == 0
    } else {
        dec.prev_decode_only_middle == 0
            || (ctrl.n_channels_internal == 2
                && lost_flag == FLAG_DECODE_LBRR
                && dec.channel_state[1].lbrr_flags[dec.channel_state[1].n_frames_decoded as usize]
                    == 1)
    };

    for n in 0..ctrl.n_channels_internal as usize {
        if n == 0 || has_side {
            let frame_index = dec.channel_state[0].n_frames_decoded - n as i32;
            let cond = if frame_index <= 0 {
                CODE_INDEPENDENTLY
            } else if lost_flag == FLAG_DECODE_LBRR {
                if dec.channel_state[n].lbrr_flags[(frame_index - 1) as usize] != 0 {
                    CODE_CONDITIONALLY
                } else {
                    CODE_INDEPENDENTLY
                }
            } else if n > 0 && dec.prev_decode_only_middle != 0 {
                CODE_INDEPENDENTLY_NO_LTP_SCALING
            } else {
                CODE_CONDITIONALLY
            };
            decode_frame(&mut dec.channel_state[n], h, lost_flag, cond);
        }
        dec.channel_state[n].n_frames_decoded += 1;
    }

    if lost_flag != FLAG_PACKET_LOST {
        dec.prev_decode_only_middle = decode_only_middle;
    }
    SILK_NO_ERROR
}
