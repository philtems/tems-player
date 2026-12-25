//! A pure-Rust implementation of the CELT audio codec (version 0.11.4).
//!
//! Author: Philippe TEMESI — <https://www.tems.be>
//!
//! CELT is the low-delay transform codec that later became the core of Opus.
//! This crate is a Rust translation of the original Xiph.Org `libcelt`
//! sources: it can encode and decode raw CELT packets, and it can read and
//! write CELT-in-Ogg files.  It does not link to the C library, and it does
//! not use any existing CELT crate.
//!
//! # Quick start
//!
//! Encode a PCM buffer to an Ogg/CELT file:
//!
//! ```no_run
//! use celt::{encode_ogg, EncoderConfig};
//!
//! let config = EncoderConfig::default();
//! let pcm = vec![0i16; 48_000]; // one second of 48 kHz mono silence
//! let mut file = std::fs::File::create("output.ogg").unwrap();
//! let status = encode_ogg(config, &pcm, &mut file).unwrap();
//! println!("{} bytes, {:.1} kbit/s", status.bytes_encoded, status.average_bitrate_kbps());
//! ```
//!
//! Decode an Ogg/CELT file:
//!
//! ```no_run
//! use celt::decode_ogg;
//!
//! let file = std::fs::File::open("output.ogg").unwrap();
//! let decoded = decode_ogg(file).unwrap();
//! println!("{} Hz, {} channels, {:.2} s",
//!     decoded.sample_rate(), decoded.channels(), decoded.duration_secs());
//! ```
//!
//! # Streaming and progress
//!
//! [`Encoder`] and [`Decoder`] process one frame at a time.  Their
//! [`status`](Encoder::status) methods expose live counters, and
//! [`progress`](Encoder::progress) returns a snapshot with an optional
//! fraction when the total length is known.  [`OggEncoder`] additionally
//! accepts a progress callback with
//! [`set_progress_callback`](OggEncoder::set_progress_callback), and
//! [`encode_ogg_with_progress`] / [`decode_ogg_with_progress`] provide
//! one-shot helpers.
//!
//! # Supported streams
//!
//! The crate includes the standard 48 kHz CELT mode and the custom-mode
//! builder from the reference implementation:
//!
//! * sampling rates from 8 kHz to 96 kHz,
//! * mono or stereo,
//! * the standard mode uses 120, 240, 480 or 960 samples per frame;
//!   custom modes accept other even frame sizes from 40 to 1024 samples,
//!   subject to CELT's 1 ms / 3.3 ms short-MDCT duration limits.
//!
//! The CELT bitstream is not self-describing at the packet level, so the
//! sample rate, frame size and channel count must match between encoder and
//! decoder.  Ogg files carry them in the CELT identification header and are
//! handled automatically.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![allow(clippy::needless_range_loop)]

mod sys;

pub mod comments;
pub mod config;
pub mod decoder;
pub mod encoder;
pub mod error;
pub mod header;
pub mod mode;
pub mod ogg;
#[cfg(feature = "rayon")]
pub mod parallel;
pub mod status;
pub mod stream;

pub use comments::VorbisComments;
pub use config::{
    DecoderConfig, EncoderConfig, Prediction, MAX_FRAME_SIZE, MAX_PACKET_BYTES,
    MAX_SAMPLE_RATE, MIN_FRAME_SIZE, MIN_SAMPLE_RATE, SUPPORTED_FRAME_SIZES,
    SUPPORTED_SAMPLE_RATE,
};
pub use decoder::Decoder;
pub use encoder::Encoder;
pub use error::{Error, Result};
pub use header::{
    CeltHeader, CELT_CODEC_ID, CELT_CODEC_VERSION, CELT_HEADER_SIZE, CELT_VERSION_ID,
};
pub use mode::{mode_info, ModeInfo};
pub use status::{
    DecodeProgress, DecodeStatus, EncodeProgress, EncodeStatus,
};
pub use stream::{
    decode_ogg, decode_ogg_with_progress, encode_ogg, encode_ogg_with_progress, DecodedOgg,
    OggEncoder, DEFAULT_VENDOR,
};

/// Bitstream version implemented by this crate.
pub const BITSTREAM_VERSION: u32 = CELT_VERSION_ID;

/// Returns the crate version string.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
