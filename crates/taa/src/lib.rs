//! TeMS Advanced Audio (TAA) — MDCT audio codec.
//!
//! v1 covers the entropy layer (Annexes B and C), the MDCT and window
//! sequences (§7), the quantizer (§9), the psychoacoustic model and
//! allocation, PNS and intensity stereo at low bitrates, TNS on long blocks,
//! and the mono/stereo `.taa` container with long and short blocks. See
//! `docs/taa-format-v1.md` for the normative description.
//!
//! The high-level entry points are [`container::encode_wav`] and
//! [`container::decode_wav`] for WAV streams, and [`container::encode_pcm`] and
//! [`container::decode_pcm`] for raw interleaved 16-bit PCM. Encoder settings
//! are grouped in [`container::EncodeConfig`] (bitrate, block switching, M/S
//! trials); [`container::PcmFormat`] describes raw input. Every entry point has
//! a `_with_progress` variant yielding an [`container::EncodeStatus`] or
//! [`container::DecodeStatus`] after every frame.

#![forbid(unsafe_code)]

pub mod alloc;
pub mod anticollapse;
pub mod container;
pub mod entropy;
pub mod error;
pub mod fft;
pub mod fold;
pub mod mdct;
pub mod profile;
pub mod ps;
pub mod psy;
pub mod quantize;
pub mod sbr;
pub mod spread;
pub mod tns;
pub mod wav;

pub use alloc::ShapeSmoothing;
pub use container::{
    decode_pcm, decode_pcm_with_progress, decode_wav, decode_wav_with_progress, encode_pcm,
    encode_pcm_with_progress, encode_wav, encode_wav_with_progress, DecodeStatus, EncodeConfig,
    EncodeStatus, PcmFormat, PcmInfo,
};
pub use error::{Error, Result};
