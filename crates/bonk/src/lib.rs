//! Pure Rust implementation of the Bonk lossy/lossless audio format.
//!
//! This crate is a direct port of Bonk 0.6 by Paul Harrison. It provides:
//!
//! * a streaming [`Encoder`] with progress/status reporting,
//! * a streaming [`Decoder`],
//! * minimal 16-bit PCM WAV helpers,
//! * no dependencies and no `unsafe` code.
//!
//! # Example
//!
//! ```no_run
//! use bonk::{AudioInfo, EncodeOptions, Encoder};
//! use std::fs::File;
//!
//! # fn main() -> bonk::Result<()> {
//! let info = AudioInfo {
//!     sample_rate: 44_100,
//!     channels: 2,
//!     total_samples: 44_100 * 2,
//! };
//! let output = File::create("out.bonk")?;
//! let mut encoder = Encoder::new(output, info, EncodeOptions::lossless())?
//!     .on_progress(|status| {
//!         eprintln!("{:.1}%", status.percent());
//!     });
//!
//! let silence = vec![0i16; 44_100 * 2];
//! encoder.write_samples(&silence)?;
//! encoder.finish()?;
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]

pub mod bitstream;
mod consts;
pub mod decoder;
pub mod encoder;
pub mod error;
pub mod list;
pub mod predictor;
pub mod wav;

pub use consts::MAX_TAP;
pub use decoder::{decode_samples, DecodeStatus, Decoder, StreamInfo};
pub use encoder::{encode_samples, EncodeOptions, EncodeStatus, Encoder};
pub use error::{Error, Result};
pub use wav::{read_wav, write_wav, write_wav_header, WavInfo};

use std::io::{Read, Write};

/// Basic description of the audio that will be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    pub channels: u8,
    /// Total number of interleaved 16-bit samples.
    pub total_samples: u64,
}

/// Read a 16-bit PCM WAV file and encode it as Bonk.
///
/// Returns the audio description and the writer.
pub fn encode_wav<R: Read, W: Write>(
    reader: R,
    writer: W,
    options: &EncodeOptions,
) -> Result<(AudioInfo, W)> {
    let (wav, samples) = read_wav(reader)?;
    let channels = u8::try_from(wav.channels)
        .map_err(|_| Error::InvalidConfig("WAV file has more than 255 channels"))?;
    let info = AudioInfo {
        sample_rate: wav.sample_rate,
        channels,
        total_samples: samples.len() as u64,
    };
    let writer = encode_samples(writer, info, options, &samples)?;
    Ok((info, writer))
}

/// Decode a Bonk stream and write it as a 16-bit PCM WAV file.
///
/// Returns the stream information and the writer.
pub fn decode_wav<R: Read, W: Write>(reader: R, writer: W) -> Result<(StreamInfo, W)> {
    let (info, samples) = decode_samples(reader)?;
    let wav_info = WavInfo {
        channels: u16::from(info.channels),
        sample_rate: info.sample_rate,
        bits_per_sample: 16,
        total_samples: samples.len() as u64,
    };
    let mut writer = writer;
    write_wav(&mut writer, &wav_info, &samples)?;
    Ok((info, writer))
}
