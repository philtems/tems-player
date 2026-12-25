//! OptimFROG (OFR) lossless audio codec support.
//!
//! The crate can decode OptimFROG files through a pure-Rust port of the
//! OptimFROG decoder core and encode PCM/WAV data to standard, interoperable
//! OFR files. No C compiler or native library is required at build time.
//! Encoding exposes live status and progress through [`EncodeStatus`] callbacks
//! and through [`Encoder::status`].
//!
//! # Quick start
//!
//! ```no_run
//! use openfrog::{decode_wav, encode_wav};
//!
//! let wav = std::fs::read("input.wav").unwrap();
//! let ofr = encode_wav(&wav).unwrap();
//! std::fs::write("output.ofr", &ofr).unwrap();
//! let decoded_wav = decode_wav("output.ofr").unwrap();
//! # let _ = decoded_wav;
//! ```

mod decoder;
mod encoder;
mod error;
mod bridge;
mod format;
mod model;
mod codec;
mod preset;
mod progress;
mod range;
mod wav;

pub use decoder::{decode_file_to_pcm, Decoder};
pub use encoder::{
    encode_pcm, encode_pcm_with_preset, encode_pcm_with_progress, Encoder, EncoderConfig,
};
pub use error::{Error, Result};
pub use format::{AudioFormat, ChannelConfig, SampleType, StreamInfo};
pub use preset::CompressionPreset;
pub use progress::{EncodeProgress, EncodeStage, EncodeState, EncodeStatus};
pub use wav::{
    decode_wav, encode_wav, encode_wav_file, encode_wav_with_preset,
    encode_wav_with_progress, make_wav_header,
};

/// Fully decoded file contents, including original header/tail blocks.
#[derive(Clone, Debug)]
pub struct DecodedFile {
    pub info: StreamInfo,
    pub head: Vec<u8>,
    pub pcm: Vec<u8>,
    pub tail: Vec<u8>,
}

/// Decode an entire OptimFROG file into metadata, stored header/tail and PCM.
pub fn decode_file<P: AsRef<std::path::Path>>(path: P) -> Result<DecodedFile> {
    let mut dec = Decoder::open(path)?;
    let info = dec.info().clone();
    let head = dec.read_head()?;
    let pcm = dec.read_all(false)?;
    let tail = dec.read_tail()?;
    Ok(DecodedFile {
        info,
        head,
        pcm,
        tail,
    })
}
