//! Pure Rust VQF (TwinVQ) decoder and encoder.
//!
//! Version 2026.1.05 — Copyright (c) 2026 Philippe TEMESI —
//! <https://www.tems.be>.
//!
//! The decoder is a direct port of the VQF demuxer and TwinVQ decoder from
//! FFmpeg (`libavformat/vqf.c`, `libavcodec/twinvq.c` and
//! `libavcodec/twinvqdec.c`).  The encoder is a from-scratch implementation
//! of the same bitstream and container:
//!
//! * `VqfReader` parses the VQF container (header, metadata and packet
//!   framing) and produces the packets expected by the decoder.
//! * `TwinVqDecoder` decodes individual VQF/TwinVQ packets.
//! * `VqfEncoder` turns interleaved or planar floating point PCM into a
//!   complete `.vqf` file.
//!
//! The nine standard VQF modes are supported, plus non-standard 64 and
//! 80 kbit/s/channel extensions at 44.1 kHz.  The extensions reuse the
//! 44.1 kHz/48 kbit/s tables with a tuned encoder (exhaustive long-frame VQ,
//! flatter long LPC and a higher bark floor) and produce files that FFmpeg
//! and other VQF decoders reject; standard files remain fully compatible.
//! The standard 44.1 kHz modes apply a mild side/HF VQ weighting, and the
//! encoder exposes optional input-gain/headroom control for hot material.
//!
//! # Decoding example
//!
//! ```no_run
//! # #[cfg(feature = "decode")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use std::fs::File;
//! use twinvq::VqfReader;
//!
//! let file = File::open("audio.vqf")?;
//! let mut reader = VqfReader::new(file)?;
//! println!(
//!     "{} Hz, {} channel(s), {} kb/s",
//!     reader.info().sample_rate,
//!     reader.info().channels,
//!     reader.info().bit_rate / 1000
//! );
//! let audio = reader.decode_all()?;
//! let interleaved = audio.interleaved();
//! # let _ = interleaved;
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "decode"))]
//! # fn main() {}
//! ```
//!
//! # Encoding example
//!
//! ```no_run
//! # #[cfg(feature = "encode")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use twinvq::{VqfEncoder, VqfEncoderConfig};
//!
//! let mut encoder = VqfEncoder::new(VqfEncoderConfig::new(44_100, 2, 48))?;
//! // Interleaved stereo samples in [-1, 1].
//! let samples = vec![0.0f32; 44_100 * 2];
//! let file = encoder.encode_interleaved(&samples)?;
//! std::fs::write("audio.vqf", file)?;
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "encode"))]
//! # fn main() {}
//! ```
//!
//! The encoder supports long, long-start, short, long-stop and only-medium
//! frames.  Long frames use LPC from the MDCT power spectrum, short frames a
//! lifting analysis, and Medium frames a half-length MDCT per sub-block; a
//! bark-band envelope, bark history and a periodic-component (PPC) stage
//! complete the analysis.  Files using the standard modes are fully decodable
//! by this crate and by FFmpeg; files using the 64 or 80 kbit/s/channel
//! extension are only decodable by this crate (or a decoder implementing the
//! same extension).  The encoder is not bit-identical to the original NTT VQF
//! encoder.  The reference perceptual quantiser is not active: its long
//! branch was ported and rejected on objective metrics, and the full
//! band/gain-normalisation chain remains future work.
//!
//! # Priming
//!
//! VQF/TwinVQ needs two frames of history before the first useful output
//! sample.  `TwinVqDecoder::decode_packet` therefore returns `None` for the
//! first two packets, exactly like FFmpeg's decoder.  `VqfReader::decode_all`
//! hides this detail and only returns the audible samples.
//!
//! # License
//!
//! This is a derived work of FFmpeg and is distributed under the GNU Lesser
//! General Public License, version 2.1 or later.  See `COPYING.LGPLv2.1`.

#![forbid(unsafe_code)]
#![cfg_attr(not(all(feature = "decode", feature = "encode")), allow(dead_code))]
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

#[cfg(feature = "encode")]
mod attack;
mod bitreader;
#[cfg(feature = "encode")]
mod bitwriter;
mod decoder;
#[cfg(feature = "encode")]
mod encoder;
mod error;
mod mdct;
mod tables;
mod vqf;
#[cfg(feature = "encode")]
mod window_analysis;

#[cfg(feature = "decode")]
pub use decoder::{DecodeStatus, DecodedFrame, TwinVqConfig, TwinVqDecoder};
#[cfg(feature = "encode")]
pub use encoder::{
    encode_vqf, encode_vqf_planar, EncodePhase, EncodeProgress, VqfEncoder, VqfEncoderConfig,
};
pub use error::{Error, Result};
#[cfg(feature = "decode")]
pub use vqf::{decode_vqf, DecodedAudio, VqfReader};
pub use vqf::{VqfInfo, VqfMetadata};

#[cfg(not(any(feature = "decode", feature = "encode")))]
compile_error!("enable the `decode`, `encode` or `full` feature");
