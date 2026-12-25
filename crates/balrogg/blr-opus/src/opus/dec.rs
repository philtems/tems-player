// SPDX-License-Identifier: GPL-3.0-only

//! Full Opus packet decoding, ported from `opus_dec.c`.
//!
//! SILK, CELT and hybrid modes are wired together, including redundancy and
//! the SILK/CELT transition frames.

use crate::celt::dec::{celt_decode_with_ec, CeltDecoder, OPUS_OK};
use crate::hooks::{Hook, Model};
use crate::opus::packet::{
    get_bandwidth, get_mode, get_nb_channels, get_samples_per_frame, parse_packet, Packet,
    MODE_CELT_ONLY, MODE_HYBRID, MODE_SILK_ONLY, OPUS_BANDWIDTH_FULLBAND,
    OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_SUPERWIDEBAND,
    OPUS_BANDWIDTH_WIDEBAND, OPUS_BUFFER_TOO_SMALL, OPUS_INTERNAL_ERROR,
};
use crate::silk::dec as silk;
use crate::silk::{SilkDecControl, SilkDecoder, FLAG_DECODE_NORMAL, SILK_NO_ERROR};
use crate::trace::site;

/// A deferred CELT sub-frame: destination offset within the packet and the
/// `(original, mirror)` pair handed to the model.
type SubFrame = (Option<usize>, (Vec<u8>, Option<Vec<u8>>));

/// Opus decoder state (`OpusDecoder`).
pub struct OpusDecoder {
    /// SILK decoder.
    pub silk: SilkDecoder,
    /// SILK control block.
    pub dec_control: SilkDecControl,
    /// CELT decoder.
    pub celt: CeltDecoder,
    /// API channels.
    pub channels: i32,
    /// Coded stream channels.
    pub stream_channels: i32,
    /// Bandwidth.
    pub bandwidth: i32,
    /// Current mode.
    pub mode: i32,
    /// Previous mode.
    pub prev_mode: i32,
    /// Samples per frame.
    pub frame_size: i32,
    /// Previous redundancy flag.
    pub prev_redundancy: i32,
    /// Silence packet for hybrid transitions.
    pub silence: [u8; 2],
}

impl OpusDecoder {
    /// `opus_decoder_create`.
    pub fn new(channels: i32) -> Self {
        Self {
            silk: SilkDecoder::default(),
            dec_control: SilkDecControl {
                n_channels_api: channels,
                n_channels_internal: channels,
                api_sample_rate: 48000,
                internal_sample_rate: 16000,
                payload_size_ms: 20,
            },
            celt: CeltDecoder::new(channels),
            channels,
            stream_channels: channels,
            bandwidth: 0,
            mode: 0,
            prev_mode: 0,
            frame_size: 48000 / 400,
            prev_redundancy: 0,
            silence: [0; 2],
        }
    }

    /// Decode one Opus packet.
    pub fn decode<M: Model>(&mut self, packet: &[u8], h: &mut Hook<M>) -> i32 {
        self.decode_to(packet, h, None)
    }

    /// Decode one Opus packet, optionally writing the synthesised packet.
    ///
    /// When `out` is `Some`, it must be the same length as `packet`; each
    /// frame's reconstructed payload is copied back at its original offset.
    pub fn decode_to<M: Model>(
        &mut self,
        packet: &[u8],
        h: &mut Hook<M>,
        mut out: Option<&mut [u8]>,
    ) -> i32 {
        if packet.is_empty() {
            return OPUS_OK;
        }
        let parsed: Packet<'_> = match parse_packet(packet) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let packet_mode = get_mode(packet);
        let packet_bandwidth = get_bandwidth(packet);
        let packet_frame_size = get_samples_per_frame(packet, 48000);
        let packet_stream_channels = get_nb_channels(packet);

        if parsed.frames.len() as i32 * packet_frame_size > 5760 {
            return OPUS_BUFFER_TOO_SMALL;
        }

        self.mode = packet_mode;
        self.bandwidth = packet_bandwidth;
        self.frame_size = packet_frame_size;
        self.stream_channels = packet_stream_channels;

        let mut off = parsed.payload_offset;
        for frame in &parsed.frames {
            h.begin_frame(frame, frame.len() as u32);
            let mut subs = Vec::new();
            let ret = self.decode_frame(frame, h, &mut subs);
            if ret < 0 {
                return ret;
            }
            let made = h.end_frame();
            if let Some(dst) = out.as_deref_mut() {
                let n = frame.len();
                if made.len() > n || off + made.len() > dst.len() {
                    return OPUS_INTERNAL_ERROR;
                }
                dst[off..off + made.len()].copy_from_slice(&made);
            }
            for (rel, item) in subs {
                let (mut b, mirror) = item;
                h.patch_frame(&mut b, mirror.as_deref());
                if let (Some(dst), Some(rel)) = (out.as_deref_mut(), rel) {
                    if off + rel + b.len() <= dst.len() {
                        dst[off + rel..off + rel + b.len()].copy_from_slice(&b);
                    }
                }
            }
            off += frame.len();
        }
        OPUS_OK
    }

    fn celt_subframe<M: Model>(
        &mut self,
        h: &mut Hook<M>,
        data: &[u8],
        frame_size: i32,
        subs: &mut Vec<SubFrame>,
        at: Option<usize>,
    ) -> i32 {
        let saved_ec = h.ec.clone();
        let saved_orig = h.orig.clone();
        let saved_storage = h.initial_storage;
        let saved_log = std::mem::take(&mut h.log);
        h.begin_frame(data, data.len() as u32);
        let ret = celt_decode_with_ec(&mut self.celt, data.len() as i32, frame_size, h);
        let item = h.finish_frame_ec();
        h.ec = saved_ec;
        h.orig = saved_orig;
        h.initial_storage = saved_storage;
        h.log = saved_log;
        if ret >= 0 {
            subs.push((at, item));
        }
        ret
    }

    fn decode_frame<M: Model>(
        &mut self,
        data: &[u8],
        h: &mut Hook<M>,
        subs: &mut Vec<SubFrame>,
    ) -> i32 {
        let len = data.len() as i32;
        let mode = self.mode;
        let bandwidth = self.bandwidth;
        let audiosize = self.frame_size;

        if len <= 1 {
            if len == 1 {
                h.model_mut().frame(data, Some(&[0]));
            }
            return OPUS_OK;
        }

        let frame_size = audiosize;
        let mut start_band = 0;

        if mode != MODE_CELT_ONLY {
            if self.prev_mode == MODE_CELT_ONLY {
                self.silk = SilkDecoder::default();
            }
            self.dec_control.payload_size_ms = 10.max(1000 * audiosize / 48000);
            self.dec_control.n_channels_internal = self.stream_channels;
            self.dec_control.internal_sample_rate = if mode == MODE_SILK_ONLY {
                match bandwidth {
                    OPUS_BANDWIDTH_NARROWBAND => 8000,
                    OPUS_BANDWIDTH_MEDIUMBAND => 12000,
                    OPUS_BANDWIDTH_WIDEBAND => 16000,
                    _ => 16000,
                }
            } else {
                16000
            };

            let mut decoded_samples = 0;
            loop {
                let first_frame = decoded_samples == 0;
                let ret = silk::decode(
                    &mut self.silk,
                    &self.dec_control,
                    FLAG_DECODE_NORMAL,
                    first_frame,
                    h,
                );
                if ret != SILK_NO_ERROR {
                    return OPUS_INTERNAL_ERROR;
                }
                let st = &self.silk.channel_state[0];
                let silk_frame_size = st.frame_length * 48000 / (st.fs_khz * 1000);
                decoded_samples += silk_frame_size;
                if decoded_samples >= frame_size {
                    break;
                }
            }
        }

        let mut redundancy = 0;
        let mut redundancy_bytes = 0;
        let mut celt_to_silk = 0;
        if mode != MODE_CELT_ONLY && h.tell() + 17 + 20 * i32::from(mode == MODE_HYBRID) <= 8 * len
        {
            if mode == MODE_HYBRID {
                h.sync_ctx();
                redundancy = i32::from(h.dec_bit_logp(12, site::OREC_S_OPUS_REDUNDANCY));
            } else {
                redundancy = 1;
            }
            if redundancy != 0 {
                h.sync_ctx();
                celt_to_silk = i32::from(h.dec_bit_logp(1, site::OREC_S_OPUS_CELT_TO_SILK));
                if mode == MODE_HYBRID {
                    h.sync_ctx();
                    redundancy_bytes = h.dec_uint(256, site::OREC_S_OPUS_RED_BYTES) as i32 + 2;
                } else {
                    redundancy_bytes = len - ((h.tell() + 7) >> 3);
                }
                let shortened = len - redundancy_bytes;
                if shortened * 8 < h.tell() {
                    redundancy_bytes = 0;
                    redundancy = 0;
                } else {
                    h.shrink(redundancy_bytes as u32);
                }
            }
        }
        let len = if redundancy != 0 {
            len - redundancy_bytes
        } else {
            len
        };

        if mode != MODE_CELT_ONLY {
            start_band = 17;
        }

        let endband = match bandwidth {
            OPUS_BANDWIDTH_NARROWBAND => 13,
            OPUS_BANDWIDTH_MEDIUMBAND | OPUS_BANDWIDTH_WIDEBAND => 17,
            OPUS_BANDWIDTH_SUPERWIDEBAND => 19,
            OPUS_BANDWIDTH_FULLBAND => 21,
            _ => 21,
        };
        self.celt.end = endband;
        self.celt.stream_channels = self.stream_channels;

        if redundancy != 0 && celt_to_silk != 0 {
            self.celt.start = 0;
            let red = &data[len as usize..len as usize + redundancy_bytes as usize];
            let ret = self.celt_subframe(h, red, 240, subs, Some(len as usize));
            if ret < 0 {
                return ret;
            }
        }

        self.celt.start = start_band;

        if mode != MODE_SILK_ONLY {
            let celt_frame_size = 960.min(frame_size);
            if mode != self.prev_mode && self.prev_mode > 0 && self.prev_redundancy == 0 {
                self.celt.reset();
            }
            let ret = celt_decode_with_ec(&mut self.celt, len, celt_frame_size, h);
            if ret < 0 {
                return ret;
            }
        } else if self.prev_mode == MODE_HYBRID
            && !(redundancy != 0 && celt_to_silk != 0 && self.prev_redundancy != 0)
        {
            self.silence = [0xFF; 2];
            self.celt.start = 0;
            let silence = self.silence;
            let ret = self.celt_subframe(h, &silence, 120, subs, None);
            if ret < 0 {
                return ret;
            }
        }

        if redundancy != 0 && celt_to_silk == 0 {
            self.celt.reset();
            self.celt.start = 0;
            let red = &data[len as usize..len as usize + redundancy_bytes as usize];
            let ret = self.celt_subframe(h, red, 240, subs, Some(len as usize));
            if ret < 0 {
                return ret;
            }
        }

        self.prev_mode = mode;
        self.prev_redundancy = i32::from(redundancy != 0 && celt_to_silk == 0);

        OPUS_OK
    }
}
