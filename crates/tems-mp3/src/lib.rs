//! # tems-mp3
//!
//! MP3 and mp3PRO codec crate. The MPEG Layer III core and the OxideAV core
//! types/traits are embedded directly in this crate (`mp3core` and `core`
//! modules, also re-exported as [`oxideav_mp3`] and [`core`]).
//!
//! Features:
//! - classic MP3 decoding and encoding (via `oxideav-mp3`);
//! - mp3PRO encoding/decoding: 4+8(+8)+4-bit ancillary extension, SBR header
//!   syntax, CRC-7 (poly `0x45`), encoder preset selection and full-rate
//!   SBR analysis/quantization with core ancillary-bit reservation, plus
//!   complete SBR synthesis (32-band QMF analysis, patched HF generation,
//!   envelope/noise/limiter processing, harmonic injection and 64-band QMF
//!   synthesis);
//! - robust file/stream detection distinguishing classic MP3, mp3PRO,
//!   MPEG Layer I/II, with ID3v2/v1, Xing/Info/VBRI and bitrate metadata;
//! - encoding progress callbacks and a thread-safe [`EncodeMonitor`] with
//!   [`EncodeStatus`] for UI or polling integration, including the mp3PRO
//!   SBR post-processing phase (`EncodePhase::SbrProcessing`, per-frame
//!   progress).
//!
//! All public API messages, errors and documentation are in English.

// The integrated OxideAV core arena implementation contains audited unsafe
// allocation code; the mp3PRO extension/detection/encoder layers are safe Rust.
#![allow(unsafe_code)]

pub mod bitstream;
pub mod decoder;
pub mod detect;
pub mod encoder;
pub mod error;
pub mod mp3pro;
pub mod progress;
pub mod sbr;

pub use decoder::{DecodedAudio, DecoderOptions, decode, decode_file};
pub use detect::{
    AudioFlavor, DetectionReport, FileKind, Mp3ProDetection, detect, detect_file, is_mp3pro,
};
pub use encoder::{EncodeResult, EncoderOptions, OutputFormat, StereoMode, encode_pcm, encode_pcm_to_writer};
pub use error::{Error, Result};
pub use mp3pro::{Mp3ProExtension, SbrHeader};
pub use progress::{
    EncodeMonitor, EncodePhase, EncodeProgress, EncodeProgress as Progress, EncodeStatus,
    EncodeSummary, ProgressReporter,
};

/// Integrated OxideAV core types, traits and registries.
pub mod core;
/// Integrated OxideAV MPEG Layer III core implementation.
pub mod mp3core;

/// Alias for the integrated `oxideav-mp3` core module.
pub use crate::mp3core as oxideav_mp3;

/// Register the MP3 demuxer/codec factories into an `oxideav-core` runtime.
pub fn register(ctx: &mut crate::core::RuntimeContext) {
    crate::mp3core::register(ctx);
}
