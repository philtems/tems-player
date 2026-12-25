use std::f64::consts::PI;

use crate::bitreader::BitReader;
use crate::error::{Error, Result};
use crate::mdct::Imdct;
use crate::tables::*;

const PPC_SHAPE_CB_SIZE: usize = 64;
const PPC_SHAPE_LEN_MAX: usize = 60;
const SUB_AMP_MAX: f32 = 4500.0;
pub(crate) const MULAW_MU: f32 = 100.0;
pub(crate) const GAIN_BITS: u32 = 8;
pub(crate) const AMP_MAX: f32 = 13000.0;
const SUB_GAIN_BITS: u32 = 5;
const WINDOW_TYPE_BITS: u32 = 4;
const PGAIN_MU: f32 = 200.0;
// Two codebook indices per spectral division.  The standard modes need at
// most 592 bytes (296 divisions); the non-standard 44.1 kHz/80 kbit/s/channel
// mode needs 1034 bytes (517 divisions), so keep some headroom.
const MAIN_COEFFS_MAX: usize = 2048;
pub(crate) const LSP_COEFS_MAX: usize = 20;
const LSP_SPLIT_MAX: usize = 4;
const CHANNELS_MAX: usize = 2;
const SUBBLOCKS_MAX: usize = 16;
const BARK_N_COEF_MAX: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameType {
    Short = 0,
    Medium = 1,
    Long = 2,
    Ppc = 3,
}

const WINDOW_TO_FTYPE: [FrameType; 9] = [
    FrameType::Long,
    FrameType::Long,
    FrameType::Short,
    FrameType::Long,
    FrameType::Medium,
    FrameType::Long,
    FrameType::Long,
    FrameType::Medium,
    FrameType::Medium,
];

const WINDOW_TO_WSIZE: [usize; 9] = [0, 0, 2, 2, 2, 1, 0, 1, 1];

#[derive(Clone, Copy)]
pub(crate) struct FrameMode {
    pub(crate) sub: usize,
    pub(crate) bark_tab: &'static [u16],
    pub(crate) bark_env_size: usize,
    pub(crate) bark_cb: &'static [i16],
    pub(crate) bark_n_coef: usize,
    pub(crate) bark_n_bit: u32,
    pub(crate) cb0: &'static [i16],
    pub(crate) cb1: &'static [i16],
    pub(crate) cb_len_read: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct ModeTab {
    pub(crate) fmode: [FrameMode; 3],
    pub(crate) size: usize,
    pub(crate) n_lsp: usize,
    pub(crate) lspcodebook: &'static [f32],
    pub(crate) lsp_bit0: u32,
    pub(crate) lsp_bit1: u32,
    pub(crate) lsp_bit2: u32,
    pub(crate) lsp_split: usize,
    pub(crate) ppc_shape_cb: &'static [i16],
    pub(crate) ppc_period_bit: u32,
    pub(crate) ppc_shape_bit: u32,
    pub(crate) ppc_shape_len: usize,
    pub(crate) pgain_bit: u32,
    pub(crate) peak_per2wid: u16,
}

static MODE_08_08: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S08_64,
            bark_env_size: 10,
            bark_cb: &TAB_FCB08S,
            bark_n_coef: 1,
            bark_n_bit: 5,
            cb0: &TAB_CB0808S0,
            cb1: &TAB_CB0808S1,
            cb_len_read: 18,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M08_256,
            bark_env_size: 20,
            bark_cb: &TAB_FCB08M,
            bark_n_coef: 2,
            bark_n_bit: 5,
            cb0: &TAB_CB0808M0,
            cb1: &TAB_CB0808M1,
            cb_len_read: 16,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L08_512,
            bark_env_size: 30,
            bark_cb: &TAB_FCB08L,
            bark_n_coef: 3,
            bark_n_bit: 6,
            cb0: &TAB_CB0808L0,
            cb1: &TAB_CB0808L1,
            cb_len_read: 17,
        },
    ],
    size: 512,
    n_lsp: 12,
    lspcodebook: &LSP8,
    lsp_bit0: 1,
    lsp_bit1: 5,
    lsp_bit2: 3,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE08,
    ppc_period_bit: 8,
    ppc_shape_bit: 28,
    ppc_shape_len: 20,
    pgain_bit: 6,
    peak_per2wid: 40,
};

static MODE_11_08: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S11_64,
            bark_env_size: 10,
            bark_cb: &TAB_FCB11S,
            bark_n_coef: 1,
            bark_n_bit: 5,
            cb0: &TAB_CB1108S0,
            cb1: &TAB_CB1108S1,
            cb_len_read: 29,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M11_256,
            bark_env_size: 20,
            bark_cb: &TAB_FCB11M,
            bark_n_coef: 2,
            bark_n_bit: 5,
            cb0: &TAB_CB1108M0,
            cb1: &TAB_CB1108M1,
            cb_len_read: 24,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L11_512,
            bark_env_size: 30,
            bark_cb: &TAB_FCB11L,
            bark_n_coef: 3,
            bark_n_bit: 6,
            cb0: &TAB_CB1108L0,
            cb1: &TAB_CB1108L1,
            cb_len_read: 27,
        },
    ],
    size: 512,
    n_lsp: 16,
    lspcodebook: &LSP11,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE11,
    ppc_period_bit: 9,
    ppc_shape_bit: 36,
    ppc_shape_len: 30,
    pgain_bit: 7,
    peak_per2wid: 90,
};

static MODE_11_10: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S11_64,
            bark_env_size: 10,
            bark_cb: &TAB_FCB11S,
            bark_n_coef: 1,
            bark_n_bit: 5,
            cb0: &TAB_CB1110S0,
            cb1: &TAB_CB1110S1,
            cb_len_read: 21,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M11_256,
            bark_env_size: 20,
            bark_cb: &TAB_FCB11M,
            bark_n_coef: 2,
            bark_n_bit: 5,
            cb0: &TAB_CB1110M0,
            cb1: &TAB_CB1110M1,
            cb_len_read: 18,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L11_512,
            bark_env_size: 30,
            bark_cb: &TAB_FCB11L,
            bark_n_coef: 3,
            bark_n_bit: 6,
            cb0: &TAB_CB1110L0,
            cb1: &TAB_CB1110L1,
            cb_len_read: 20,
        },
    ],
    size: 512,
    n_lsp: 16,
    lspcodebook: &LSP11,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE11,
    ppc_period_bit: 9,
    ppc_shape_bit: 36,
    ppc_shape_len: 30,
    pgain_bit: 7,
    peak_per2wid: 90,
};

static MODE_16_16: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S16_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB16S,
            bark_n_coef: 1,
            bark_n_bit: 5,
            cb0: &TAB_CB1616S0,
            cb1: &TAB_CB1616S1,
            cb_len_read: 16,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M16_512,
            bark_env_size: 20,
            bark_cb: &TAB_FCB16M,
            bark_n_coef: 2,
            bark_n_bit: 5,
            cb0: &TAB_CB1616M0,
            cb1: &TAB_CB1616M1,
            cb_len_read: 15,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L16_1024,
            bark_env_size: 30,
            bark_cb: &TAB_FCB16L,
            bark_n_coef: 3,
            bark_n_bit: 6,
            cb0: &TAB_CB1616L0,
            cb1: &TAB_CB1616L1,
            cb_len_read: 16,
        },
    ],
    size: 1024,
    n_lsp: 16,
    lspcodebook: &LSP16,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE16,
    ppc_period_bit: 9,
    ppc_shape_bit: 56,
    ppc_shape_len: 60,
    pgain_bit: 7,
    peak_per2wid: 180,
};

static MODE_22_20: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S22_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB22S_1,
            bark_n_coef: 1,
            bark_n_bit: 6,
            cb0: &TAB_CB2220S0,
            cb1: &TAB_CB2220S1,
            cb_len_read: 18,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M22_512,
            bark_env_size: 20,
            bark_cb: &TAB_FCB22M_1,
            bark_n_coef: 2,
            bark_n_bit: 6,
            cb0: &TAB_CB2220M0,
            cb1: &TAB_CB2220M1,
            cb_len_read: 17,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L22_1024,
            bark_env_size: 32,
            bark_cb: &TAB_FCB22L_1,
            bark_n_coef: 4,
            bark_n_bit: 6,
            cb0: &TAB_CB2220L0,
            cb1: &TAB_CB2220L1,
            cb_len_read: 18,
        },
    ],
    size: 1024,
    n_lsp: 16,
    lspcodebook: &LSP22,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE22_1,
    ppc_period_bit: 9,
    ppc_shape_bit: 56,
    ppc_shape_len: 36,
    pgain_bit: 7,
    peak_per2wid: 144,
};

static MODE_22_24: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 8,
            bark_tab: &BARK_TAB_S22_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB22S_1,
            bark_n_coef: 1,
            bark_n_bit: 6,
            cb0: &TAB_CB2224S0,
            cb1: &TAB_CB2224S1,
            cb_len_read: 15,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M22_512,
            bark_env_size: 20,
            bark_cb: &TAB_FCB22M_1,
            bark_n_coef: 2,
            bark_n_bit: 6,
            cb0: &TAB_CB2224M0,
            cb1: &TAB_CB2224M1,
            cb_len_read: 14,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L22_1024,
            bark_env_size: 32,
            bark_cb: &TAB_FCB22L_1,
            bark_n_coef: 4,
            bark_n_bit: 6,
            cb0: &TAB_CB2224L0,
            cb1: &TAB_CB2224L1,
            cb_len_read: 15,
        },
    ],
    size: 1024,
    n_lsp: 16,
    lspcodebook: &LSP22,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 3,
    ppc_shape_cb: &TAB_SHAPE22_1,
    ppc_period_bit: 9,
    ppc_shape_bit: 56,
    ppc_shape_len: 36,
    pgain_bit: 7,
    peak_per2wid: 144,
};

static MODE_22_32: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 4,
            bark_tab: &BARK_TAB_S22_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB22S_2,
            bark_n_coef: 1,
            bark_n_bit: 6,
            cb0: &TAB_CB2232S0,
            cb1: &TAB_CB2232S1,
            cb_len_read: 11,
        },
        FrameMode {
            sub: 2,
            bark_tab: &BARK_TAB_M22_256,
            bark_env_size: 20,
            bark_cb: &TAB_FCB22M_2,
            bark_n_coef: 2,
            bark_n_bit: 6,
            cb0: &TAB_CB2232M0,
            cb1: &TAB_CB2232M1,
            cb_len_read: 11,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L22_512,
            bark_env_size: 32,
            bark_cb: &TAB_FCB22L_2,
            bark_n_coef: 4,
            bark_n_bit: 6,
            cb0: &TAB_CB2232L0,
            cb1: &TAB_CB2232L1,
            cb_len_read: 12,
        },
    ],
    size: 512,
    n_lsp: 16,
    lspcodebook: &TAB_LSP22_2,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 4,
    ppc_shape_cb: &TAB_SHAPE22_2,
    ppc_period_bit: 9,
    ppc_shape_bit: 56,
    ppc_shape_len: 36,
    pgain_bit: 7,
    peak_per2wid: 72,
};

static MODE_44_40: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 16,
            bark_tab: &BARK_TAB_S44_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB44S,
            bark_n_coef: 1,
            bark_n_bit: 6,
            cb0: &TAB_CB4440S0,
            cb1: &TAB_CB4440S1,
            cb_len_read: 18,
        },
        FrameMode {
            sub: 4,
            bark_tab: &BARK_TAB_M44_512,
            bark_env_size: 20,
            bark_cb: &TAB_FCB44M,
            bark_n_coef: 2,
            bark_n_bit: 6,
            cb0: &TAB_CB4440M0,
            cb1: &TAB_CB4440M1,
            cb_len_read: 17,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L44_2048,
            bark_env_size: 40,
            bark_cb: &TAB_FCB44L,
            bark_n_coef: 4,
            bark_n_bit: 6,
            cb0: &TAB_CB4440L0,
            cb1: &TAB_CB4440L1,
            cb_len_read: 17,
        },
    ],
    size: 2048,
    n_lsp: 20,
    lspcodebook: &LSP44,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 4,
    ppc_shape_cb: &TAB_SHAPE44,
    ppc_period_bit: 9,
    ppc_shape_bit: 84,
    ppc_shape_len: 54,
    pgain_bit: 7,
    peak_per2wid: 432,
};

static MODE_44_48: ModeTab = ModeTab {
    fmode: [
        FrameMode {
            sub: 16,
            bark_tab: &BARK_TAB_S44_128,
            bark_env_size: 10,
            bark_cb: &TAB_FCB44S,
            bark_n_coef: 1,
            bark_n_bit: 6,
            cb0: &TAB_CB4448S0,
            cb1: &TAB_CB4448S1,
            cb_len_read: 15,
        },
        FrameMode {
            sub: 4,
            bark_tab: &BARK_TAB_M44_512,
            bark_env_size: 20,
            bark_cb: &TAB_FCB44M,
            bark_n_coef: 2,
            bark_n_bit: 6,
            cb0: &TAB_CB4448M0,
            cb1: &TAB_CB4448M1,
            cb_len_read: 14,
        },
        FrameMode {
            sub: 1,
            bark_tab: &BARK_TAB_L44_2048,
            bark_env_size: 40,
            bark_cb: &TAB_FCB44L,
            bark_n_coef: 4,
            bark_n_bit: 6,
            cb0: &TAB_CB4448L0,
            cb1: &TAB_CB4448L1,
            cb_len_read: 14,
        },
    ],
    size: 2048,
    n_lsp: 20,
    lspcodebook: &LSP44,
    lsp_bit0: 1,
    lsp_bit1: 6,
    lsp_bit2: 4,
    lsp_split: 4,
    ppc_shape_cb: &TAB_SHAPE44,
    ppc_period_bit: 9,
    ppc_shape_bit: 84,
    ppc_shape_len: 54,
    pgain_bit: 7,
    peak_per2wid: 432,
};

// Non-standard high-bitrate extensions: 64 and 80 kbit/s per channel at
// 44.1 kHz (128 and 160 kbit/s in stereo).  They reuse the 44.1 kHz/48 kbit/s
// tables and codebooks; the larger frame simply produces more spectral
// divisions with shorter vectors.  Files using these modes are not standard
// VQF and are not decodable by FFmpeg or other VQF players.
static MODE_44_64: ModeTab = MODE_44_48;
static MODE_44_80: ModeTab = MODE_44_48;

fn select_mode(isampf: u32, ibps: u32) -> Option<&'static ModeTab> {
    // checked_* keeps malformed headers from overflowing the mode key.
    let key = isampf.checked_mul(256)?.checked_add(ibps)?;
    match key {
        0x0808 => Some(&MODE_08_08),
        0x0b08 => Some(&MODE_11_08),
        0x0b0a => Some(&MODE_11_10),
        0x1010 => Some(&MODE_16_16),
        0x1614 => Some(&MODE_22_20),
        0x1618 => Some(&MODE_22_24),
        0x1620 => Some(&MODE_22_32),
        0x2c28 => Some(&MODE_44_40),
        0x2c30 => Some(&MODE_44_48),
        0x2c40 => Some(&MODE_44_64),
        0x2c50 => Some(&MODE_44_80),
        _ => None,
    }
}

pub(crate) fn mode_size_for(isampf: u32, ibps: u32) -> Option<usize> {
    select_mode(isampf, ibps).map(|mode| mode.size)
}

/// Decoder configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TwinVqConfig {
    /// Output sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels (1 or 2).
    pub channels: u8,
    /// Total bitrate in bits per second (not per channel).
    ///
    /// Standard VQF modes are supported, plus the crate-specific 44.1 kHz
    /// extensions at 128 kbit/s (64 kbit/s/channel) and 160 kbit/s
    /// (80 kbit/s/channel).
    pub bit_rate: u32,
}

impl TwinVqConfig {
    pub fn new(sample_rate: u32, channels: u8, bit_rate: u32) -> Self {
        Self {
            sample_rate,
            channels,
            bit_rate,
        }
    }
}

/// Result of decoding one packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeStatus {
    /// The decoder consumed a priming frame.  No audible samples are produced.
    Priming,
    /// A frame was decoded; `samples` samples per channel were written.
    Decoded { samples: usize },
}

/// Planar floating point frame returned by [`TwinVqDecoder::decode_packet`].
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedFrame {
    pub channels: usize,
    pub samples: usize,
    /// Planar channel data: `data[ch * samples .. (ch + 1) * samples]`.
    pub data: Vec<f32>,
}

impl DecodedFrame {
    pub fn channel(&self, ch: usize) -> Option<&[f32]> {
        if ch >= self.channels {
            return None;
        }
        Some(&self.data[ch * self.samples..(ch + 1) * self.samples])
    }
}

#[derive(Clone)]
struct FrameData {
    window_type: usize,
    ftype: FrameType,
    main_coeffs: [u8; MAIN_COEFFS_MAX],
    ppc_coeffs: [u8; PPC_SHAPE_LEN_MAX],
    gain_bits: [u8; CHANNELS_MAX],
    sub_gain_bits: [u8; CHANNELS_MAX * SUBBLOCKS_MAX],
    bark1: [[[u8; BARK_N_COEF_MAX]; SUBBLOCKS_MAX]; CHANNELS_MAX],
    bark_use_hist: [[u8; SUBBLOCKS_MAX]; CHANNELS_MAX],
    lpc_idx1: [u8; CHANNELS_MAX],
    lpc_idx2: [[u8; LSP_SPLIT_MAX]; CHANNELS_MAX],
    lpc_hist_idx: [u8; CHANNELS_MAX],
    p_coef: [i32; CHANNELS_MAX],
    g_coef: [i32; CHANNELS_MAX],
}

impl Default for FrameData {
    fn default() -> Self {
        Self {
            window_type: 0,
            ftype: FrameType::Short,
            main_coeffs: [0; MAIN_COEFFS_MAX],
            ppc_coeffs: [0; PPC_SHAPE_LEN_MAX],
            gain_bits: [0; CHANNELS_MAX],
            sub_gain_bits: [0; CHANNELS_MAX * SUBBLOCKS_MAX],
            bark1: [[[0; BARK_N_COEF_MAX]; SUBBLOCKS_MAX]; CHANNELS_MAX],
            bark_use_hist: [[0; SUBBLOCKS_MAX]; CHANNELS_MAX],
            lpc_idx1: [0; CHANNELS_MAX],
            lpc_idx2: [[0; LSP_SPLIT_MAX]; CHANNELS_MAX],
            lpc_hist_idx: [0; CHANNELS_MAX],
            p_coef: [0; CHANNELS_MAX],
            g_coef: [0; CHANNELS_MAX],
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct BitstreamParams {
    pub(crate) length: [[usize; 2]; 4],
    pub(crate) length_change: [usize; 4],
    pub(crate) bits_main_spec: [[[u8; 2]; 4]; 2],
    pub(crate) bits_main_spec_change: [usize; 4],
    pub(crate) n_div: [usize; 4],
}

struct Tab {
    size: usize,
    data: &'static [u8],
}

static TABS: [Tab; 13] = [
    Tab { size: 0, data: &[] },
    Tab {
        size: 5,
        data: &TAB8_FLAT,
    },
    Tab {
        size: 5,
        data: &TAB8_FLAT,
    },
    Tab {
        size: 15,
        data: &TAB12_FLAT,
    },
    Tab {
        size: 5,
        data: &TAB8_FLAT,
    },
    Tab {
        size: 25,
        data: &TAB10_FLAT,
    },
    Tab {
        size: 15,
        data: &TAB12_FLAT,
    },
    Tab {
        size: 35,
        data: &TAB7_FLAT,
    },
    Tab {
        size: 5,
        data: &TAB8_FLAT,
    },
    Tab {
        size: 45,
        data: &TAB9_FLAT,
    },
    Tab {
        size: 25,
        data: &TAB10_FLAT,
    },
    Tab {
        size: 55,
        data: &TAB11_FLAT,
    },
    Tab {
        size: 15,
        data: &TAB12_FLAT,
    },
];

/// VQF/TwinVQ decoder.
///
/// Feed it the packets produced by [`crate::VqfReader`], or packets in the
/// same framing (a one-byte initial skip count, a one-byte carry from the
/// previous frame, then the packed frame bits).
pub struct TwinVqDecoder {
    config: TwinVqConfig,
    mode: &'static ModeTab,
    channels: usize,
    frames_per_packet: usize,
    block_align: usize,

    lsp_hist: [[f32; LSP_COEFS_MAX]; CHANNELS_MAX],
    bark_hist: [[[f32; 40]; CHANNELS_MAX]; 3],

    params: BitstreamParams,
    permut: [[i16; 4096]; 4],

    spectrum: Vec<f32>,
    curr_frame: Vec<f32>,
    prev_frame: Vec<f32>,
    tmp_buf: Vec<f32>,
    last_block_pos: [usize; CHANNELS_MAX],
    discarded_packets: u8,

    bits: FrameData,

    cos_tabs: [Vec<f32>; 3],
    imdct: [Imdct; 3],
    sine_windows: [Vec<f32>; 3],
}

impl TwinVqDecoder {
    /// Creates a decoder for a VQF stream.
    pub fn new(config: TwinVqConfig) -> Result<Self> {
        let channels = config.channels as usize;
        if channels == 0 || channels > CHANNELS_MAX {
            return Err(Error::UnsupportedMode(format!(
                "unsupported number of channels: {channels}"
            )));
        }
        if config.sample_rate == 0 {
            return Err(Error::InvalidData("sample rate is zero".into()));
        }

        let isampf = rate_flag(config.sample_rate);
        let ibps = config.bit_rate / (1000 * channels as u32);
        let mode = select_mode(isampf, ibps).ok_or_else(|| {
            Error::UnsupportedMode(format!(
                "{isampf} kHz - {ibps} kbit/s/ch is not a supported TwinVQ mode"
            ))
        })?;

        let total_fr_bits = config.bit_rate as u64 * mode.size as u64 / config.sample_rate as u64;
        let frame_size = total_fr_bits + 8;
        let block_align = ((frame_size + 7) / 8) as usize;
        let frames_per_packet = (block_align * 8).saturating_div(frame_size as usize);
        if frames_per_packet == 0 {
            return Err(Error::InvalidData(format!(
                "block alignment is {block_align} bytes, frame size is {frame_size} bits"
            )));
        }
        if frames_per_packet > 2 {
            return Err(Error::InvalidData(format!(
                "too many frames per packet ({frames_per_packet})"
            )));
        }
        if frames_per_packet != 1 {
            return Err(Error::UnsupportedMode(
                "VQF TwinVQ should have only one frame per packet".into(),
            ));
        }

        let mut decoder = Self {
            config,
            mode,
            channels,
            frames_per_packet,
            block_align,
            lsp_hist: [[0.0; LSP_COEFS_MAX]; CHANNELS_MAX],
            bark_hist: [[[0.0; 40]; CHANNELS_MAX]; 3],
            params: BitstreamParams::default(),
            permut: [[0; 4096]; 4],
            spectrum: vec![0.0; 0],
            curr_frame: vec![0.0; 0],
            prev_frame: vec![0.0; 0],
            tmp_buf: vec![0.0; 0],
            last_block_pos: [0; CHANNELS_MAX],
            discarded_packets: 0,
            bits: FrameData::default(),
            cos_tabs: [Vec::new(), Vec::new(), Vec::new()],
            imdct: [Imdct::new(2, 1.0), Imdct::new(2, 1.0), Imdct::new(2, 1.0)],
            sine_windows: [Vec::new(), Vec::new(), Vec::new()],
        };
        decoder.init_mdct_win()?;
        decoder.init_bitstream_params()?;

        // FFmpeg initialises only the first three floats here (the count is
        // FF_ARRAY_ELEMS(bark_hist), i.e. 3, rather than 3*2*40).  Keep the
        // same initial state for bit-exact output.
        for value in &mut decoder.bark_hist[0][0][..3] {
            *value = 0.1;
        }

        Ok(decoder)
    }

    /// Sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.config.sample_rate
    }

    /// Number of channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Samples per channel in one decoded frame.
    pub fn frame_size(&self) -> usize {
        self.mode.size
    }

    /// Packet size in bytes used by FFmpeg's decoder.
    pub fn block_align(&self) -> usize {
        self.block_align
    }

    /// Frames per packet (always 1 for VQF).
    pub fn frames_per_packet(&self) -> usize {
        self.frames_per_packet
    }

    /// Mode tables used by this decoder.  Kept crate-private; the encoder
    /// reuses them so that analysis and synthesis always agree.
    pub(crate) fn mode_tab(&self) -> &'static ModeTab {
        self.mode
    }

    /// Bit allocation and permutation tables derived from the mode.
    pub(crate) fn bitstream_params(&self) -> &BitstreamParams {
        &self.params
    }

    /// Permutation applied to the codebook values of one frame type.
    pub(crate) fn permutation(&self, ftype: FrameType) -> &[i16] {
        &self.permut[ftype as usize]
    }

    /// Evaluates the decoder's LPC envelope for `lsp_angles` (line spectral
    /// frequencies in radians).  `out` receives one gain per spectral bin.
    pub(crate) fn lpc_envelope(&self, lsp_angles: &[f32], ftype: FrameType, out: &mut [f32]) {
        let mut lsp = [0.0f32; LSP_COEFS_MAX];
        let n = self.mode.n_lsp;
        lsp[..n].copy_from_slice(&lsp_angles[..n]);
        dec_lpc_spectrum_inv(&self.cos_tabs, self.mode, &mut lsp, ftype, out);
    }

    /// Decodes a long-frame global gain code, exactly like `dec_gain`.
    pub(crate) fn long_gain_from_bits(bits: u8) -> f32 {
        let step = AMP_MAX / ((1 << GAIN_BITS) - 1) as f32;
        (1.0 / (1 << 13) as f32) * mulawinv(step * 0.5 + step * bits as f32, AMP_MAX, MULAW_MU)
    }

    /// Decodes a short-frame global gain code, exactly like `dec_gain`.
    pub(crate) fn short_gain_from_bits(bits: u8) -> f32 {
        let step = AMP_MAX / ((1 << GAIN_BITS) - 1) as f32;
        (1.0 / (1 << 23) as f32) * mulawinv(step * 0.5 + step * bits as f32, AMP_MAX, MULAW_MU)
    }

    /// Decodes a short-frame sub-block gain code, exactly like `dec_gain`.
    pub(crate) fn sub_gain_from_bits(bits: u8) -> f32 {
        let step = SUB_AMP_MAX / ((1 << SUB_GAIN_BITS) - 1) as f32;
        mulawinv(step * 0.5 + step * bits as f32, SUB_AMP_MAX, MULAW_MU)
    }

    /// Decodes a packet into a freshly allocated planar frame.
    ///
    /// Returns `Ok(None)` for the first two priming packets.
    pub fn decode_packet(&mut self, packet: &[u8]) -> Result<Option<DecodedFrame>> {
        let samples = self.mode.size;
        let mut data = vec![0.0; samples * self.channels];
        match self.decode_packet_into(packet, &mut data)? {
            DecodeStatus::Priming => Ok(None),
            DecodeStatus::Decoded { samples } => {
                data.truncate(samples * self.channels);
                Ok(Some(DecodedFrame {
                    channels: self.channels,
                    samples,
                    data,
                }))
            }
        }
    }

    /// Decodes a packet into a caller-provided planar buffer.
    ///
    /// The buffer must hold `channels() * frame_size()` floats.  For priming
    /// packets it is left untouched and [`DecodeStatus::Priming`] is returned.
    pub fn decode_packet_into(
        &mut self,
        packet: &[u8],
        output: &mut [f32],
    ) -> Result<DecodeStatus> {
        if packet.len() < self.block_align {
            return Err(Error::PacketTooSmall {
                size: packet.len(),
                expected: self.block_align,
            });
        }

        self.read_bitstream(packet)?;
        let ftype = self.bits.ftype;
        let wtype = self.bits.window_type;

        self.read_and_decode_spectrum()?;

        let priming = self.discarded_packets < 2;
        let samples = self.mode.size;

        if priming {
            self.imdct_output(ftype, wtype, None, 0);
        } else {
            let need = samples * self.channels;
            if output.len() < need {
                return Err(Error::OutputBufferTooSmall {
                    size: output.len(),
                    expected: need,
                });
            }
            self.imdct_output(ftype, wtype, Some(&mut output[..need]), 0);
        }

        std::mem::swap(&mut self.curr_frame, &mut self.prev_frame);

        if priming {
            self.discarded_packets += 1;
            Ok(DecodeStatus::Priming)
        } else {
            Ok(DecodeStatus::Decoded { samples })
        }
    }

    fn init_mdct_win(&mut self) -> Result<()> {
        let mode = self.mode;
        let norm = if self.channels == 1 { 2.0f32 } else { 1.0f32 };

        for i in 0..3 {
            let bsize = mode.size / mode.fmode[i].sub;
            let scale = -(norm / bsize as f32).sqrt() / (1 << 15) as f32;
            self.imdct[i] = Imdct::new(bsize, scale);
        }

        for i in 0..3 {
            let m = 4 * mode.size / mode.fmode[i].sub;
            let freq = 2.0 * PI / m as f64;
            let mut tab = vec![0.0f32; m / 4];
            for j in 0..=m / 8 {
                tab[j] = ((2 * j + 1) as f64 * freq).cos() as f32;
            }
            for j in 1..m / 8 {
                tab[m / 4 - j] = tab[j];
            }
            self.cos_tabs[i] = tab;
        }

        let types_sizes = mode_types_sizes(mode);
        for (i, &n) in types_sizes.iter().enumerate() {
            let mut window = vec![0.0f32; n];
            for (j, value) in window.iter_mut().enumerate() {
                *value = ((j as f32 + 0.5) * (std::f32::consts::PI / (2.0 * n as f32))).sin();
            }
            self.sine_windows[i] = window;
        }

        let table_size = 2 * mode.size * self.channels;
        self.spectrum = vec![0.0; table_size];
        self.curr_frame = vec![0.0; table_size];
        self.prev_frame = vec![0.0; table_size];
        self.tmp_buf = vec![0.0; mode.size];

        Ok(())
    }

    fn init_bitstream_params(&mut self) -> Result<()> {
        let mode = self.mode;
        let n_ch = self.channels;
        let total_fr_bits =
            self.config.bit_rate as u64 * mode.size as u64 / self.config.sample_rate as u64;

        let lsp_bits_per_block =
            n_ch * (mode.lsp_bit0 + mode.lsp_bit1 + mode.lsp_split as u32 * mode.lsp_bit2) as usize;

        let ppc_bits = n_ch * (mode.pgain_bit + mode.ppc_shape_bit + mode.ppc_period_bit) as usize;

        let mut bse_bits = [0usize; 3];
        for i in 0..3 {
            bse_bits[i] =
                n_ch * (mode.fmode[i].bark_n_coef * mode.fmode[i].bark_n_bit as usize + 1);
        }

        let mut bsize_no_main_cb = [0i64; 3];
        bsize_no_main_cb[2] = (bse_bits[2]
            + lsp_bits_per_block
            + ppc_bits
            + WINDOW_TYPE_BITS as usize
            + n_ch * GAIN_BITS as usize) as i64;

        for i in 0..2 {
            bsize_no_main_cb[i] = (lsp_bits_per_block
                + n_ch * GAIN_BITS as usize
                + WINDOW_TYPE_BITS as usize
                + mode.fmode[i].sub * (bse_bits[i] + n_ch * SUB_GAIN_BITS as usize))
                as i64;
        }

        let mut params = BitstreamParams::default();
        for i in 0..4 {
            let (bit_size, vect_size) = if i == 3 {
                (
                    (n_ch * mode.ppc_shape_bit as usize) as i64,
                    n_ch * mode.ppc_shape_len,
                )
            } else {
                (total_fr_bits as i64 - bsize_no_main_cb[i], n_ch * mode.size)
            };
            if bit_size < 0 {
                return Err(Error::InvalidData(
                    "bitrate is too low for this TwinVQ mode".into(),
                ));
            }
            let bit_size = bit_size as usize;

            let n_div = (bit_size + 13) / 14;
            if n_div == 0 {
                return Err(Error::InvalidData("empty division in TwinVQ mode".into()));
            }
            params.n_div[i] = n_div;

            let rounded_up = (bit_size + n_div - 1) / n_div;
            let rounded_down = bit_size / n_div;
            let num_rounded_down = rounded_up * n_div - bit_size;
            let num_rounded_up = n_div - num_rounded_down;

            params.bits_main_spec[0][i][0] = ((rounded_up + 1) / 2) as u8;
            params.bits_main_spec[1][i][0] = (rounded_up / 2) as u8;
            params.bits_main_spec[0][i][1] = ((rounded_down + 1) / 2) as u8;
            params.bits_main_spec[1][i][1] = (rounded_down / 2) as u8;
            params.bits_main_spec_change[i] = num_rounded_up;

            let rounded_up = (vect_size + n_div - 1) / n_div;
            let rounded_down = vect_size / n_div;
            let num_rounded_down = rounded_up * n_div - vect_size;
            let num_rounded_up = n_div - num_rounded_down;

            params.length[i][0] = rounded_up;
            params.length[i][1] = rounded_down;
            params.length_change[i] = num_rounded_up;
        }

        // Two indices are read per division.  Refuse a mode whose allocation
        // would not fit instead of silently truncating the main codebook data.
        if params
            .n_div
            .iter()
            .any(|&divisions| divisions * 2 > self.bits.main_coeffs.len())
        {
            return Err(Error::UnsupportedMode(
                "bitrate exceeds the decoder's main codebook buffer".into(),
            ));
        }
        self.params = params;

        for ftype in [
            FrameType::Short,
            FrameType::Medium,
            FrameType::Long,
            FrameType::Ppc,
        ] {
            self.construct_perm_table(ftype);
        }

        Ok(())
    }

    fn construct_perm_table(&mut self, ftype: FrameType) {
        let mode = self.mode;
        let (size, block_size) = if ftype == FrameType::Ppc {
            (self.channels, mode.ppc_shape_len)
        } else {
            let ft = ftype as usize;
            (
                self.channels * mode.fmode[ft].sub,
                mode.size / mode.fmode[ft].sub,
            )
        };

        let total = size * block_size;
        let mut tmp_perm = vec![0i16; total];
        let ft = ftype as usize;
        permutate_in_line(
            &mut tmp_perm,
            self.params.n_div[ft],
            size,
            block_size,
            self.params.length[ft],
            ftype,
        );
        transpose_perm(
            &mut self.permut[ft],
            &tmp_perm,
            self.params.n_div[ft],
            self.params.length[ft],
            self.params.length_change[ft],
        );
        linear_perm(&mut self.permut[ft], total, size);
    }
}

fn mode_types_sizes(mode: &ModeTab) -> [usize; 3] {
    [
        mode.size / mode.fmode[FrameType::Long as usize].sub,
        mode.size / mode.fmode[FrameType::Medium as usize].sub,
        mode.size / (mode.fmode[FrameType::Short as usize].sub * 2),
    ]
}

fn rate_flag(sample_rate: u32) -> u32 {
    match sample_rate {
        44_100 => 44,
        22_050 => 22,
        11_025 => 11,
        _ => sample_rate / 1000,
    }
}

fn rounded_div(a: i32, b: i32) -> i32 {
    if a >= 0 {
        (a + (b >> 1)) / b
    } else {
        (a - (b >> 1)) / b
    }
}

fn av_log2(value: u32) -> u32 {
    if value == 0 {
        0
    } else {
        31 - value.leading_zeros()
    }
}

fn very_broken_op(a: i32, b: i32) -> i32 {
    let x = a * b + 200;
    if x % 400 != 0 || b % 5 != 0 {
        return x / 400;
    }

    let x = x / 400;
    let idx = (b / 5) as usize;
    let Some(tab) = TABS.get(idx) else {
        return x;
    };
    let size = tab.size as i32;
    if size == 0 {
        return x;
    }
    let log = av_log2((2 * (x - 1) / size) as u32) as i32;
    let pos = (size * log + (x - 1) % size) as usize;
    x - tab.data.get(pos).copied().unwrap_or(0) as i32
}

fn add_peak(period: i32, width: i32, shape: &[f32], ppc_gain: f32, speech: &mut [f32], len: usize) {
    let mut shape_pos = 0usize;
    let shape_end = len;

    // First peak, centred around zero.
    for i in 0..width / 2 {
        if i >= 0 && (i as usize) < speech.len() && shape_pos < shape_end {
            speech[i as usize] += ppc_gain * shape[shape_pos];
        }
        shape_pos += 1;
    }

    let blocks = rounded_div(len as i32, width);
    let mut i = 1;
    while i < blocks {
        let center = very_broken_op(period, i);
        let mut j = -width / 2;
        while j < (width + 1) / 2 {
            let index = center + j;
            if index >= 0 && (index as usize) < speech.len() && shape_pos < shape_end {
                speech[index as usize] += ppc_gain * shape[shape_pos];
            }
            shape_pos += 1;
            j += 1;
        }
        i += 1;
    }

    // Last block: stop when the shape is exhausted.
    let center = very_broken_op(period, i);
    let mut j = -width / 2;
    while j < (width + 1) / 2 && shape_pos < shape_end {
        let index = center + j;
        if index >= 0 && (index as usize) < speech.len() {
            speech[index as usize] += ppc_gain * shape[shape_pos];
        }
        shape_pos += 1;
        j += 1;
    }
}

pub(crate) fn ppc_gain_from_bits(mode: &ModeTab, g_coef: i32) -> f32 {
    let pgain_step = 25000.0f32 / ((1 << mode.pgain_bit) - 1) as f32;
    1.0 / 8192.0
        * mulawinv(
            pgain_step * g_coef as f32 + pgain_step / 2.0,
            25000.0,
            PGAIN_MU,
        )
}

fn ppc_period_and_width(
    mode: &ModeTab,
    sample_rate: u32,
    bit_rate: u32,
    channels: usize,
    period_coef: i32,
) -> (i32, i32) {
    let isampf = (sample_rate / 1000) as i32;
    let ibps = (bit_rate / (1000 * channels as u32)) as i32;
    let size = mode.size as i32;
    let min_period = rounded_div(40 * 2 * size, isampf);
    let max_period = rounded_div(40 * 2 * size * 6, isampf);
    let period_range = max_period - min_period;

    let period =
        min_period + rounded_div(period_coef * period_range, (1 << mode.ppc_period_bit) - 1);

    let width = if isampf == 22 && ibps == 32 {
        rounded_div((period + 800) * mode.peak_per2wid as i32, 400 * size)
    } else {
        period * mode.peak_per2wid as i32 / (400 * size)
    };

    (period, width)
}

/// Fills `out` with the source-bin index used by each PPC shape position.
///
/// `-1` marks a shape position that has no source sample (the first peak can
/// extend before bin zero, and the last block is truncated).  The encoder
/// builds this table once per period code and then reuses it for every frame.
#[cfg(feature = "encode")]
pub(crate) fn ppc_shape_indices(
    mode: &ModeTab,
    sample_rate: u32,
    bit_rate: u32,
    channels: usize,
    period_coef: i32,
    out: &mut [i32],
) {
    for value in out.iter_mut() {
        *value = -1;
    }
    let len = out.len();
    if len == 0 {
        return;
    }
    let (period, width) = ppc_period_and_width(mode, sample_rate, bit_rate, channels, period_coef);
    if width <= 0 {
        return;
    }

    let mut shape_pos = 0usize;
    // First peak, centred around zero.
    for i in 0..width / 2 {
        if shape_pos < len {
            out[shape_pos] = i;
        }
        shape_pos += 1;
    }

    let blocks = rounded_div(len as i32, width);
    let mut i = 1;
    while i < blocks {
        let center = very_broken_op(period, i);
        let mut j = -width / 2;
        while j < (width + 1) / 2 {
            if shape_pos < len {
                out[shape_pos] = center + j;
            }
            shape_pos += 1;
            j += 1;
        }
        i += 1;
    }

    let center = very_broken_op(period, i);
    let mut j = -width / 2;
    while j < (width + 1) / 2 && shape_pos < len {
        out[shape_pos] = center + j;
        shape_pos += 1;
        j += 1;
    }
}

pub(crate) fn decode_ppc(
    mode: &ModeTab,
    sample_rate: u32,
    bit_rate: u32,
    channels: usize,
    period_coef: i32,
    g_coef: i32,
    shape: &[f32],
    speech: &mut [f32],
) {
    let (period, width) = ppc_period_and_width(mode, sample_rate, bit_rate, channels, period_coef);
    let ppc_gain = ppc_gain_from_bits(mode, g_coef);

    add_peak(period, width, shape, ppc_gain, speech, mode.ppc_shape_len);
}

fn dec_bark_env(
    hist: &mut [f32],
    codes: &[u8],
    use_hist: bool,
    out: &mut [f32],
    gain: f32,
    ftype: FrameType,
    fmode: &FrameMode,
) {
    let val = match ftype {
        FrameType::Short => 0.4,
        FrameType::Medium => 0.35,
        _ => 0.28,
    };
    let bark_n_coef = fmode.bark_n_coef;
    let fw_cb_len = fmode.bark_env_size / bark_n_coef;
    let mut idx = 0usize;
    let mut out_pos = 0usize;

    for i in 0..fw_cb_len {
        for j in 0..bark_n_coef {
            let cb_index = fw_cb_len * codes.get(j).copied().unwrap_or(0) as usize + i;
            let cb_val = fmode.bark_cb.get(cb_index).copied().unwrap_or(0) as f32;
            let tmp2 = cb_val * (1.0 / 4096.0);
            let st = if use_hist {
                (1.0 - val) * tmp2 + val * hist.get(idx).copied().unwrap_or(0.0) + 1.0
            } else {
                tmp2 + 1.0
            };
            if idx < hist.len() {
                hist[idx] = tmp2;
            }
            let st = if st < -1.0 { 1.0 } else { st };
            let count = fmode.bark_tab.get(idx).copied().unwrap_or(0) as usize;
            for k in 0..count {
                if out_pos + k < out.len() {
                    out[out_pos + k] = st * gain;
                }
            }
            out_pos += count;
            idx += 1;
        }
    }
}

pub(crate) fn mulawinv(y: f32, clip: f32, mu: f32) -> f32 {
    let y = (y / clip).clamp(-1.0, 1.0) as f64;
    let clip = clip as f64;
    let mu = mu as f64;
    let sign = if y > 0.0 { 1.0 } else { -1.0 };
    (clip * sign * (((1.0 + mu).ln() * y.abs()).exp() - 1.0) / mu) as f32
}

pub(crate) fn rearrange_lsp(order: usize, lsp: &mut [f32], min_dist: f32) {
    let min_dist2 = min_dist * 0.5;
    for i in 1..order {
        if lsp[i] - lsp[i - 1] < min_dist {
            let avg = (lsp[i] + lsp[i - 1]) * 0.5;
            lsp[i - 1] = avg - min_dist2;
            lsp[i] = avg + min_dist2;
        }
    }
}

pub(crate) fn sort_nearly_sorted_floats(vals: &mut [f32]) {
    for i in 0..vals.len().saturating_sub(1) {
        let mut j = i;
        while vals[j] > vals[j + 1] {
            vals.swap(j, j + 1);
            if j == 0 {
                break;
            }
            j -= 1;
        }
    }
}

pub(crate) fn dequant(
    cb_bits: &[u8],
    out: &mut [f32],
    ftype: FrameType,
    cb0: &[i16],
    cb1: &[i16],
    cb_len: usize,
    params: &BitstreamParams,
    permut: &[i16],
) -> Result<()> {
    let ft = ftype as usize;
    let mut pos = 0usize;

    for i in 0..params.n_div[ft] {
        let length = params.length[ft][usize::from(i >= params.length_change[ft])];
        let second = usize::from(i >= params.bits_main_spec_change[ft]);

        let bits0 = params.bits_main_spec[0][ft][second];
        let bits1 = params.bits_main_spec[1][ft][second];

        let mut tmp0 = cb_bits.get(i * 2).copied().unwrap_or(0) as usize;
        let mut tmp1 = cb_bits.get(i * 2 + 1).copied().unwrap_or(0) as usize;
        let mut sign0 = 1.0f32;
        let mut sign1 = 1.0f32;

        if bits0 == 7 {
            if tmp0 & 0x40 != 0 {
                sign0 = -1.0;
            }
            tmp0 &= 0x3f;
        }
        if bits1 == 7 {
            if tmp1 & 0x40 != 0 {
                sign1 = -1.0;
            }
            tmp1 &= 0x3f;
        }

        let tab0_start = tmp0
            .checked_mul(cb_len)
            .ok_or_else(|| Error::InvalidData("bad TwinVQ codebook index".into()))?;
        let tab1_start = tmp1
            .checked_mul(cb_len)
            .ok_or_else(|| Error::InvalidData("bad TwinVQ codebook index".into()))?;

        let tab0 = cb0
            .get(tab0_start..tab0_start + cb_len)
            .ok_or_else(|| Error::InvalidData("TwinVQ codebook index out of range".into()))?;
        let tab1 = cb1
            .get(tab1_start..tab1_start + cb_len)
            .ok_or_else(|| Error::InvalidData("TwinVQ codebook index out of range".into()))?;

        for j in 0..length {
            let dst = permut
                .get(pos + j)
                .copied()
                .ok_or_else(|| Error::InvalidData("TwinVQ permutation out of range".into()))?
                as usize;
            if dst >= out.len() {
                return Err(Error::InvalidData(
                    "TwinVQ permutation points outside the spectrum".into(),
                ));
            }
            out[dst] = sign0 * tab0[j] as f32 + sign1 * tab1[j] as f32;
        }
        pos += length;
    }

    Ok(())
}

fn vector_fmul(dst: &mut [f32], src: &[f32]) {
    for (d, &s) in dst.iter_mut().zip(src) {
        *d *= s;
    }
}

fn vector_fmul_window(dst: &mut [f32], src0: &[f32], src1: &[f32], win: &[f32], len: usize) {
    debug_assert!(dst.len() >= 2 * len);
    debug_assert!(src0.len() >= len);
    debug_assert!(src1.len() >= len);
    debug_assert!(win.len() >= 2 * len);

    for k in 0..len {
        let j = len - 1 - k;
        let s0 = src0[k];
        let s1 = src1[j];
        let wi = win[k];
        let wj = win[len + j];
        dst[k] = s0 * wj - s1 * wi;
        dst[len + j] = s0 * wi + s1 * wj;
    }
}

fn butterflies_float(v1: &mut [f32], v2: &mut [f32]) {
    for (a, b) in v1.iter_mut().zip(v2.iter_mut()) {
        let t = *a - *b;
        *a += *b;
        *b = t;
    }
}

fn interpolate(out: &mut [f32], v1: f32, v2: f32, size: usize) {
    if size == 0 {
        return;
    }
    let mut v2 = v2;
    let step = (v1 - v2) / (size + 1) as f32;
    for value in out.iter_mut().take(size) {
        v2 += step;
        *value = v2;
    }
}

fn eval_lpc_spectrum(lsp: &[f32], cos_val: f32, order: usize) -> f32 {
    let mut p = 0.5f32;
    let mut q = 0.5f32;
    let two_cos_w = 2.0f32 * cos_val;

    let mut j = 0;
    while j + 1 < order {
        q *= lsp[j] - two_cos_w;
        p *= lsp[j + 1] - two_cos_w;
        q *= lsp[j + 2] - two_cos_w;
        p *= lsp[j + 3] - two_cos_w;
        j += 4;
    }

    p = p * p * (2.0 - two_cos_w);
    q = q * q * (2.0 + two_cos_w);
    0.5 / (p + q)
}

fn eval_lpcenv(cos_tabs: &[Vec<f32>], lsp: &[f32], n_lsp: usize, size_s: usize, out: &mut [f32]) {
    for i in 0..size_s / 2 {
        let cos_i = cos_tabs[0][i];
        out[i] = eval_lpc_spectrum(lsp, cos_i, n_lsp);
        out[size_s - i - 1] = eval_lpc_spectrum(lsp, -cos_i, n_lsp);
    }
}

fn get_cos(idx: usize, part: usize, cos_tab: &[f32], size: usize) -> f32 {
    if part != 0 {
        -cos_tab[size - idx - 1]
    } else {
        cos_tab[idx]
    }
}

fn eval_lpcenv_or_interp(
    cos_tab: &[f32],
    lsp: &[f32],
    n_lsp: usize,
    out: &mut [f32],
    size: usize,
    step: usize,
    part: usize,
) {
    let mut i = 0;
    while i < size {
        out[i] = eval_lpc_spectrum(lsp, get_cos(i, part, cos_tab, size), n_lsp);
        i += step;
    }

    i = step;
    while i + step < size {
        let v_cur = out[i];
        let v_prev = out[i - step];
        if out[i + step] + v_prev > 1.95 * v_cur || out[i + step] >= v_prev {
            interpolate(&mut out[i - step + 1..], v_cur, v_prev, step - 1);
        } else {
            let mid = eval_lpc_spectrum(lsp, get_cos(i - step / 2, part, cos_tab, size), n_lsp);
            out[i - step / 2] = mid;
            interpolate(&mut out[i - step + 1..], mid, v_prev, step / 2 - 1);
            interpolate(&mut out[i - step / 2 + 1..], v_cur, mid, step / 2 - 1);
        }
        i += step;
    }

    let v1 = out[size - step];
    let v2 = out[size - 2 * step];
    interpolate(&mut out[size - 2 * step + 1..], v1, v2, step - 1);
}

fn eval_lpcenv_2parts(
    cos_tabs: &[Vec<f32>],
    ftype: FrameType,
    lsp: &[f32],
    n_lsp: usize,
    out: &mut [f32],
    size: usize,
    step: usize,
) {
    let cos_tab = &cos_tabs[ftype as usize];
    let (first, second) = out.split_at_mut(size / 2);
    eval_lpcenv_or_interp(cos_tab, lsp, n_lsp, first, size / 2, step, 0);
    eval_lpcenv_or_interp(cos_tab, lsp, n_lsp, second, size / 2, 2 * step, 1);

    let v1 = out[size / 2];
    let v2 = out[size / 2 - step];
    interpolate(&mut out[size / 2 - step + 1..], v1, v2, step);
    let value = out[size - 2 * step];
    for v in &mut out[size - 2 * step + 1..size] {
        *v = value;
    }
}

impl TwinVqDecoder {
    fn dec_gain(&self, ftype: FrameType, out: &mut [f32]) {
        let mode = self.mode;
        let sub = mode.fmode[ftype as usize].sub;
        let step = AMP_MAX / ((1 << GAIN_BITS) - 1) as f32;
        let sub_step = SUB_AMP_MAX / ((1 << SUB_GAIN_BITS) - 1) as f32;

        if ftype == FrameType::Long {
            for i in 0..self.channels {
                out[i] = (1.0 / (1 << 13) as f32)
                    * mulawinv(
                        step * 0.5 + step * self.bits.gain_bits[i] as f32,
                        AMP_MAX,
                        MULAW_MU,
                    );
            }
        } else {
            for i in 0..self.channels {
                let val = (1.0 / (1 << 23) as f32)
                    * mulawinv(
                        step * 0.5 + step * self.bits.gain_bits[i] as f32,
                        AMP_MAX,
                        MULAW_MU,
                    );
                for j in 0..sub {
                    out[i * sub + j] = val
                        * mulawinv(
                            sub_step * 0.5 + sub_step * self.bits.sub_gain_bits[i * sub + j] as f32,
                            SUB_AMP_MAX,
                            MULAW_MU,
                        );
                }
            }
        }
    }

    fn decode_lsp(&mut self, ch: usize) -> [f32; LSP_COEFS_MAX] {
        let mode = self.mode;
        let n_lsp = mode.n_lsp;
        let lpc_idx1 = self.bits.lpc_idx1[ch] as usize;
        let lpc_idx2 = self.bits.lpc_idx2[ch];
        let lpc_hist_idx = self.bits.lpc_hist_idx[ch] as usize;

        let cb = mode.lspcodebook;
        let cb2_off = (1usize << mode.lsp_bit1) * n_lsp;
        let cb3_off = cb2_off + (1usize << mode.lsp_bit2) * n_lsp;

        let funny = [
            -2i32,
            if mode.lsp_split == 4 { -2 } else { 1 },
            if mode.lsp_split == 4 { -2 } else { 1 },
            0,
        ];

        let mut lsp = [0.0f32; LSP_COEFS_MAX];
        let mut j = 0usize;
        for i in 0..mode.lsp_split {
            if i >= funny.len() {
                break;
            }
            let chunk_end = (((i + 1) * n_lsp) as i32 + funny[i]) / mode.lsp_split as i32;
            let chunk_end = chunk_end.max(0) as usize;
            while j < chunk_end {
                let a = cb.get(lpc_idx1 * n_lsp + j).copied().unwrap_or(0.0);
                let b = cb
                    .get(cb2_off + lpc_idx2[i] as usize * n_lsp + j)
                    .copied()
                    .unwrap_or(0.0);
                lsp[j] = a + b;
                j += 1;
            }
        }

        rearrange_lsp(n_lsp, &mut lsp[..n_lsp], 0.0001);

        let hist = &mut self.lsp_hist[ch];
        for i in 0..n_lsp {
            let cb3 = cb
                .get(cb3_off + lpc_hist_idx * n_lsp + i)
                .copied()
                .unwrap_or(0.0);
            let tmp1 = 1.0 - cb3;
            let tmp2 = hist[i] * cb3;
            hist[i] = lsp[i];
            lsp[i] = lsp[i] * tmp1 + tmp2;
        }

        rearrange_lsp(n_lsp, &mut lsp[..n_lsp], 0.0001);
        rearrange_lsp(n_lsp, &mut lsp[..n_lsp], 0.000095);
        sort_nearly_sorted_floats(&mut lsp[..n_lsp]);

        lsp
    }

    fn read_and_decode_spectrum(&mut self) -> Result<()> {
        let mode = self.mode;
        let ftype = self.bits.ftype;
        let sub = mode.fmode[ftype as usize].sub;
        let block_size = mode.size / sub;
        let mut gain = [0.0f32; CHANNELS_MAX * SUBBLOCKS_MAX];

        let fmode = mode.fmode[ftype as usize];
        dequant(
            &self.bits.main_coeffs,
            &mut self.spectrum,
            ftype,
            fmode.cb0,
            fmode.cb1,
            fmode.cb_len_read,
            &self.params,
            &self.permut[ftype as usize],
        )?;

        self.dec_gain(ftype, &mut gain);
        let mut ppc_shape = [0.0f32; PPC_SHAPE_LEN_MAX * CHANNELS_MAX * 4];
        if ftype == FrameType::Long {
            let cb_len_p = (self.params.n_div[3] + mode.ppc_shape_len * self.channels - 1)
                / self.params.n_div[3];
            dequant(
                &self.bits.ppc_coeffs,
                &mut ppc_shape,
                FrameType::Ppc,
                mode.ppc_shape_cb,
                &mode.ppc_shape_cb[cb_len_p * PPC_SHAPE_CB_SIZE..],
                cb_len_p,
                &self.params,
                &self.permut[3],
            )?;
        }

        for ch in 0..self.channels {
            let channel_offset = mode.size * ch;
            for j in 0..sub {
                let codes = self.bits.bark1[ch][j];
                let use_hist = self.bits.bark_use_hist[ch][j] != 0;
                let hist = &mut self.bark_hist[ftype as usize][ch];
                let tmp = &mut self.tmp_buf[..block_size];
                dec_bark_env(
                    hist,
                    &codes,
                    use_hist,
                    tmp,
                    gain[sub * ch + j],
                    ftype,
                    &fmode,
                );
                let start = channel_offset + block_size * j;
                vector_fmul(
                    &mut self.spectrum[start..start + block_size],
                    &self.tmp_buf[..block_size],
                );
            }

            if ftype == FrameType::Long {
                let shape_start = ch * mode.ppc_shape_len;
                decode_ppc(
                    mode,
                    self.config.sample_rate,
                    self.config.bit_rate,
                    self.channels,
                    self.bits.p_coef[ch],
                    self.bits.g_coef[ch],
                    &ppc_shape[shape_start..shape_start + mode.ppc_shape_len],
                    &mut self.spectrum[channel_offset..channel_offset + mode.size],
                );
            }

            let mut lsp = self.decode_lsp(ch);
            dec_lpc_spectrum_inv(
                &self.cos_tabs,
                mode,
                &mut lsp,
                ftype,
                &mut self.tmp_buf[..block_size],
            );

            let mut chunk = channel_offset;
            for _ in 0..sub {
                vector_fmul(
                    &mut self.spectrum[chunk..chunk + block_size],
                    &self.tmp_buf[..block_size],
                );
                chunk += block_size;
            }
        }

        Ok(())
    }

    fn imdct_and_window(
        &mut self,
        ftype: FrameType,
        wtype: usize,
        ch: usize,
        last_block_pos: usize,
    ) {
        let mode = self.mode;
        let bsize = mode.size / mode.fmode[ftype as usize].sub;
        let size = mode.size;
        let types_sizes = mode_types_sizes(mode);

        let mut wsize = types_sizes[WINDOW_TO_WSIZE[wtype]];
        let first_wsize = wsize;
        let prev_base = last_block_pos + 2 * ch * size;
        let out_base = 2 * ch * size;
        let spectrum_base = ch * size;

        let mut out2 = 0usize;
        let mut prev_buf = prev_base + (size - bsize) / 2;

        for j in 0..mode.fmode[ftype as usize].sub {
            let mut sub_wtype = if ftype == FrameType::Medium { 8 } else { wtype };
            if j == 0 && wtype == 4 {
                sub_wtype = 4;
            } else if j == mode.fmode[ftype as usize].sub - 1 && wtype == 7 {
                sub_wtype = 7;
            }
            wsize = types_sizes[WINDOW_TO_WSIZE[sub_wtype]];

            let in_start = spectrum_base + bsize * j;
            let buf_start = bsize * j;
            self.imdct[ftype as usize].process(
                &self.spectrum[in_start..in_start + bsize],
                &mut self.tmp_buf[buf_start..buf_start + bsize],
            );
            let win_idx = types_sizes
                .iter()
                .position(|&value| value == wsize)
                .expect("window size");
            let win = &self.sine_windows[win_idx];
            let prev_read = prev_buf + (bsize - wsize) / 2;
            let dst_start = out_base + out2;
            if j == 0 {
                vector_fmul_window(
                    &mut self.curr_frame[dst_start..],
                    &self.prev_frame[prev_read..],
                    &self.tmp_buf[buf_start..],
                    win,
                    wsize / 2,
                );
            } else {
                vector_fmul_window(
                    &mut self.curr_frame[dst_start..],
                    &self.tmp_buf[prev_read..],
                    &self.tmp_buf[buf_start..],
                    win,
                    wsize / 2,
                );
            }
            out2 += wsize;

            let copy_len = bsize - wsize / 2;
            let src_start = buf_start + wsize / 2;
            let dst_start = out_base + out2;
            self.curr_frame[dst_start..dst_start + copy_len]
                .copy_from_slice(&self.tmp_buf[src_start..src_start + copy_len]);

            // Note: FFmpeg does not advance out2 by copy_len here.  The copy
            // overlaps the next sub-block's window.
            out2 += if ftype == FrameType::Medium {
                (bsize - wsize) / 2
            } else {
                bsize - wsize
            };

            prev_buf = buf_start + bsize / 2;
        }

        self.last_block_pos[ch] = (size + first_wsize) / 2;
    }

    fn imdct_output(
        &mut self,
        ftype: FrameType,
        wtype: usize,
        out: Option<&mut [f32]>,
        offset: usize,
    ) {
        let mode = self.mode;
        let size = mode.size;
        let previous_last_pos = self.last_block_pos[0];

        for ch in 0..self.channels {
            self.imdct_and_window(ftype, wtype, ch, previous_last_pos);
        }

        let Some(out) = out else {
            return;
        };

        let last_pos = self.last_block_pos[0];
        let size2 = last_pos;
        let size1 = size - size2;
        for ch in 0..self.channels {
            let out_base = ch * size + offset;
            let prev_base = previous_last_pos + 2 * ch * size;
            let curr_base = 2 * ch * size;
            out[out_base..out_base + size1]
                .copy_from_slice(&self.prev_frame[prev_base..prev_base + size1]);
            out[out_base + size1..out_base + size]
                .copy_from_slice(&self.curr_frame[curr_base..curr_base + size2]);
        }

        if self.channels == 2 {
            let (first, rest) = out.split_at_mut(size);
            let second = &mut rest[..size];
            butterflies_float(first, second);
        }
    }

    fn read_bitstream(&mut self, buf: &[u8]) -> Result<usize> {
        let mode = self.mode;
        let mut gb = BitReader::new(buf);

        let skip = gb.read(8);
        gb.skip(skip as usize);

        let window_type = gb.read(WINDOW_TYPE_BITS) as usize;
        if window_type > 8 {
            return Err(Error::InvalidData(format!(
                "invalid window type {window_type}"
            )));
        }

        let ftype = WINDOW_TO_FTYPE[window_type];
        let ft = ftype as usize;
        let fmode = mode.fmode[ft];
        let sub = fmode.sub;

        self.bits.window_type = window_type;
        self.bits.ftype = ftype;

        read_cb_data(&mut gb, &mut self.bits.main_coeffs, ftype, &self.params);

        for i in 0..self.channels {
            for j in 0..sub {
                for k in 0..fmode.bark_n_coef {
                    self.bits.bark1[i][j][k] = gb.read(fmode.bark_n_bit) as u8;
                }
            }
        }

        for i in 0..self.channels {
            for j in 0..sub {
                self.bits.bark_use_hist[i][j] = gb.read_bool() as u8;
            }
        }

        if ftype == FrameType::Long {
            for i in 0..self.channels {
                self.bits.gain_bits[i] = gb.read(GAIN_BITS) as u8;
            }
        } else {
            for i in 0..self.channels {
                self.bits.gain_bits[i] = gb.read(GAIN_BITS) as u8;
                for j in 0..sub {
                    self.bits.sub_gain_bits[i * sub + j] = gb.read(SUB_GAIN_BITS) as u8;
                }
            }
        }

        for i in 0..self.channels {
            self.bits.lpc_hist_idx[i] = gb.read(mode.lsp_bit0) as u8;
            self.bits.lpc_idx1[i] = gb.read(mode.lsp_bit1) as u8;
            for j in 0..mode.lsp_split {
                self.bits.lpc_idx2[i][j] = gb.read(mode.lsp_bit2) as u8;
            }
        }

        if ftype == FrameType::Long {
            read_cb_data(
                &mut gb,
                &mut self.bits.ppc_coeffs,
                FrameType::Ppc,
                &self.params,
            );
            for i in 0..self.channels {
                self.bits.p_coef[i] = gb.read(mode.ppc_period_bit) as i32;
                self.bits.g_coef[i] = gb.read(mode.pgain_bit) as i32;
            }
        }

        if gb.overrun() {
            return Err(Error::InvalidData(
                "TwinVQ packet ended before the frame was decoded".into(),
            ));
        }

        Ok((gb.bits_read() + 7) / 8)
    }
}

fn dec_lpc_spectrum_inv(
    cos_tabs: &[Vec<f32>; 3],
    mode: &ModeTab,
    lsp: &mut [f32; LSP_COEFS_MAX],
    ftype: FrameType,
    out: &mut [f32],
) {
    let size = mode.size / mode.fmode[ftype as usize].sub;
    for value in lsp.iter_mut().take(mode.n_lsp) {
        *value = (2.0 * f64::cos(*value as f64)) as f32;
    }

    match ftype {
        FrameType::Long => eval_lpcenv_2parts(cos_tabs, ftype, lsp, mode.n_lsp, out, size, 8),
        FrameType::Medium => eval_lpcenv_2parts(cos_tabs, ftype, lsp, mode.n_lsp, out, size, 2),
        FrameType::Short => {
            let size_s = mode.size / mode.fmode[FrameType::Short as usize].sub;
            eval_lpcenv(cos_tabs, lsp, mode.n_lsp, size_s, out);
        }
        FrameType::Ppc => unreachable!(),
    }
}

fn read_cb_data(
    gb: &mut BitReader<'_>,
    dst: &mut [u8],
    ftype: FrameType,
    params: &BitstreamParams,
) {
    let ft = ftype as usize;
    for i in 0..params.n_div[ft] {
        let second = usize::from(i >= params.bits_main_spec_change[ft]);
        if i * 2 + 1 >= dst.len() {
            break;
        }
        dst[i * 2] = gb.read(params.bits_main_spec[0][ft][second] as u32) as u8;
        dst[i * 2 + 1] = gb.read(params.bits_main_spec[1][ft][second] as u32) as u8;
    }
}

fn permutate_in_line(
    tab: &mut [i16],
    num_vect: usize,
    num_blocks: usize,
    block_size: usize,
    line_len: [usize; 2],
    ftype: FrameType,
) {
    for i in 0..line_len[0] {
        let shift = if num_blocks == 1
            || (ftype == FrameType::Long && num_vect % num_blocks != 0)
            || (ftype != FrameType::Long && num_vect & 1 != 0)
            || i == line_len[1]
        {
            0
        } else if ftype == FrameType::Long {
            i
        } else {
            i * i
        };

        let mut j = 0usize;
        while j < num_vect && j + num_vect * i < block_size * num_blocks {
            let dst = i * num_vect + j;
            if dst < tab.len() {
                tab[dst] = (i * num_vect + (j + shift) % num_vect) as i16;
            }
            j += 1;
        }
    }
}

fn transpose_perm(
    out: &mut [i16],
    input: &[i16],
    num_vect: usize,
    line_len: [usize; 2],
    length_div: usize,
) {
    let mut cont = 0usize;
    for i in 0..num_vect {
        let len = line_len[usize::from(i >= length_div)];
        for j in 0..len {
            let src = j * num_vect + i;
            if cont < out.len() && src < input.len() {
                out[cont] = input[src];
            }
            cont += 1;
        }
    }
}

fn linear_perm(out: &mut [i16], size: usize, n_blocks: usize) {
    if n_blocks == 0 {
        return;
    }
    let block_size = size / n_blocks;
    for i in 0..size.min(out.len()) {
        let value = out[i] as i32;
        out[i] = (block_size as i32 * (value % n_blocks as i32) + value / n_blocks as i32) as i16;
    }
}

#[cfg(all(test, feature = "encode"))]
mod medium_transform_tests {
    use super::*;
    use crate::mdct::Dct4;

    fn target_time_buffer(current: &[f32], next: &[f32], out: &mut [f32]) {
        let n = out.len();
        let half = n / 2;
        let phase = std::f32::consts::PI / (2.0 * n as f32);
        for k in 0..half {
            let angle = (k as f32 + 0.5) * phase;
            let (sin, cos) = angle.sin_cos();
            out[half - 1 - k] = -current[k] * sin + current[n - 1 - k] * cos;
            out[half + k] = next[k] * cos + next[n - 1 - k] * sin;
        }
    }

    #[test]
    fn direct_medium_8k_analysis_synthesis() {
        let config = TwinVqConfig::new(8000, 1, 8000);
        let mut decoder = TwinVqDecoder::new(config).unwrap();
        let mode = decoder.mode_tab();
        let frame_size = mode.size;
        let sub = mode.fmode[FrameType::Medium as usize].sub;
        let bsize = frame_size / sub;
        let norm = 2.0f32;
        let scale = -(norm / bsize as f32).sqrt() / (1 << 15) as f32;
        let dct_scale = 2.0 / (bsize as f32 * scale);
        let offset = (frame_size - bsize) / 2;

        let length = frame_size * 10;
        let input: Vec<f32> = (0..length)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 8000.0).sin() * 0.4)
            .collect();
        let blocks = length / frame_size;
        let mut output = vec![0.0f32; length];
        let mut dct = Dct4::new(bsize);
        let mut target = vec![0.0f32; bsize];
        let mut reversed = vec![0.0f32; bsize];
        let mut coeffs = vec![0.0f32; bsize];
        let block = |start: isize| {
            let mut out = vec![0.0f32; bsize];
            for (i, slot) in out.iter_mut().enumerate() {
                let idx = start + i as isize;
                if idx >= 0 && (idx as usize) < input.len() {
                    *slot = input[idx as usize];
                }
            }
            out
        };

        for n in 0..(blocks + 2) {
            for j in 0..sub {
                let start =
                    (n as isize - 2) * frame_size as isize + offset as isize + (j * bsize) as isize;
                let current = block(start);
                let next = block(start + bsize as isize);
                target_time_buffer(&current, &next, &mut target);
                for i in 0..bsize {
                    reversed[i] = target[bsize - 1 - i];
                }
                dct.process(&reversed, &mut coeffs);
                let base = j * bsize;
                for i in 0..bsize {
                    decoder.spectrum[base + i] = coeffs[i] * dct_scale;
                }
            }
            let priming = decoder.discarded_packets < 2;
            if priming {
                decoder.imdct_output(FrameType::Medium, 8, None, 0);
            } else {
                let start = (n - 2) * frame_size;
                let mut frame = vec![0.0f32; frame_size];
                decoder.imdct_output(FrameType::Medium, 8, Some(&mut frame), 0);
                output[start..start + frame_size].copy_from_slice(&frame);
            }
            std::mem::swap(&mut decoder.curr_frame, &mut decoder.prev_frame);
            if priming {
                decoder.discarded_packets += 1;
            }
        }

        let mut signal = 0.0f64;
        let mut noise = 0.0f64;
        for (&r, &x) in input.iter().zip(output.iter()) {
            signal += (r as f64).powi(2);
            noise += ((r - x) as f64).powi(2);
        }
        let snr = 10.0 * (signal / noise.max(1e-30)).log10();
        assert!(snr > 100.0, "SNR {snr}");
    }

    #[test]
    fn ppc_shape_indices_match_decoder_placement() {
        let mode = &MODE_44_48;
        let sample_rate = 44_100u32;
        let bit_rate = 96_000u32;
        let channels = 2usize;
        let len = mode.ppc_shape_len;
        let shape: Vec<f32> = (0..len).map(|i| (i as f32 + 1.0) * 0.5).collect();

        for &code in &[0i32, 1, 37, 123, 256, 511] {
            let (period, width) = ppc_period_and_width(mode, sample_rate, bit_rate, channels, code);
            let mut expected = vec![0.0f32; mode.size];
            add_peak(period, width, &shape, 1.0, &mut expected, len);

            let mut indices = [-1i32; PPC_SHAPE_LEN_MAX];
            ppc_shape_indices(
                mode,
                sample_rate,
                bit_rate,
                channels,
                code,
                &mut indices[..len],
            );
            let mut actual = vec![0.0f32; mode.size];
            for (pos, &index) in indices[..len].iter().enumerate() {
                if index >= 0 && (index as usize) < actual.len() {
                    actual[index as usize] += shape[pos];
                }
            }
            assert_eq!(actual, expected, "period code {code}");
        }
    }
}
