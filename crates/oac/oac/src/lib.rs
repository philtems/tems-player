//! Pure-Rust decoder and encoder for the Open Audio Codec (OAC) bitstream.
//!
//! OAC is the AOMedia codec derived from Opus. This crate currently provides:
//!
//! * a complete, safe-Rust implementation of the **OAC packet framing**:
//!   1–3 byte ToC, frame-duration `F` field, CBR/VBR frame sizes, padding,
//!   standard multichannel and ambisonics headers;
//! * an [`Encoder`] and [`Decoder`] built on the pure-Rust `rusty-opus`
//!   codec core, which provides SILK, CELT and hybrid coding for mono and
//!   stereo, plus native multichannel CELT for standard surround and
//!   ambisonics at 8/12/16/24/48 kHz;
//! * encoder status and progress reporting through [`EncodeStatus`] and
//!   [`Encoder::encode_with_progress`].
//!
//! # Current scope
//!
//! The framing layer implements the whole OAC packet format. The audio
//! codec layer covers mono/stereo SILK, CELT and hybrid packets, and native
//! multichannel CELT for standard surround/ambisonics (up to 256 channels
//! for decoding, `(order+1)^2` for ambisonics). OAC-specific extensions
//! still missing are reported as [`Error::Unsupported`]: 96 kHz/QEXT, deep
//! PLC, DRED, OSCE and lossless.
//!
//! # Example
//!
//! ```
//! use oac::{Decoder, DecoderConfig, Encoder, EncoderConfig};
//!
//! # fn main() -> oac::Result<()> {
//! let config = EncoderConfig {
//!     application: oac::Application::RestrictedLowDelay,
//!     bitrate_bps: 64_000,
//!     ..EncoderConfig::new(48_000, 1, oac::Application::RestrictedLowDelay)
//! };
//! let mut encoder = Encoder::new(config)?;
//! let mut decoder = Decoder::new(DecoderConfig::new(48_000, 1))?;
//!
//! let pcm = vec![0.0f32; 960];
//! let mut packet = [0u8; 1500];
//! let len = encoder.encode(&pcm, 960, &mut packet)?;
//! let mut out = vec![0.0f32; 960];
//! let samples = decoder.decode_packet(&packet[..len], &mut out)?;
//! assert_eq!(samples, 960);
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

mod compat;
mod config;
mod decoder;
mod encoder;
mod error;
pub mod ogg;
pub mod packet;
mod progress;

pub use config::{Application, DecoderConfig, EncoderConfig, Signal};
pub use decoder::{Decoder, OacDecoder};
pub use encoder::{Encoder, OacEncoder, ProgressCallback};
pub use error::{Error, Result};
pub use packet::{
    Bandwidth, FRAME_DURATIONS, Format, MAX_AMBISONICS_ORDER, MAX_CHANNELS, MAX_FRAME_SIZE,
    MAX_FRAMES_PER_PACKET, Mode, Packet, PacketConfig, Toc, ambisonics_order, build_packet,
    duration_index, f_to_frames, frames_to_f, read_size, size_bytes, toc_bytes, validate_config,
    write_packet, write_size, write_toc,
};
pub use progress::{EncodePhase, EncodeStatus};
