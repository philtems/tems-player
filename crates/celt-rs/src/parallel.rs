//! Optional Rayon-based batch helpers.
//!
//! CELT is a stateful, sequential codec within one stream: the range coder,
//! inter-frame prediction, pitch history and post-filter state all carry from
//! one frame to the next.  Parallelising frames of a single stream would
//! therefore change the bitstream and is not attempted here.
//!
//! What *is* embarrassingly parallel is processing **independent streams**:
//! several files, several languages, or several network sessions.  The helpers
//! in this module encode/decode a batch of independent Ogg/CELT streams with
//! Rayon, preserving the input order.

use rayon::prelude::*;

use crate::config::EncoderConfig;
use crate::error::Result;
use crate::stream::{decode_ogg, encode_ogg, DecodedOgg};

/// Encodes independent PCM buffers to independent Ogg/CELT streams in
/// parallel.
///
/// The output vector has the same order as `jobs`.  A failure in one job does
/// not stop the others.
///
/// ```no_run
/// # #[cfg(feature = "rayon")] {
/// use celt::{EncoderConfig, parallel::encode_ogg_batch};
///
/// let jobs = vec![
///     (EncoderConfig::default(), vec![0i16; 48_000]),
///     (EncoderConfig::default(), vec![0i16; 48_000]),
/// ];
/// let streams = encode_ogg_batch(jobs);
/// # }
/// ```
pub fn encode_ogg_batch(
    jobs: Vec<(EncoderConfig, Vec<i16>)>,
) -> Vec<Result<Vec<u8>>> {
    jobs.into_par_iter()
        .map(|(config, pcm)| {
            let mut output = Vec::new();
            encode_ogg(config, &pcm, &mut output)?;
            Ok(output)
        })
        .collect()
}

/// Decodes independent Ogg/CELT streams in parallel.
///
/// The output vector has the same order as `streams`.  A failure in one job
/// does not stop the others.
pub fn decode_ogg_batch(streams: Vec<Vec<u8>>) -> Vec<Result<DecodedOgg>> {
    streams
        .into_par_iter()
        .map(|stream| decode_ogg(std::io::Cursor::new(stream)))
        .collect()
}

/// Encodes independent PCM buffers and returns both the Ogg bytes and the
/// encoder statistics for each job.
pub fn encode_ogg_batch_with_status(
    jobs: Vec<(EncoderConfig, Vec<i16>)>,
) -> Vec<Result<(Vec<u8>, crate::status::EncodeStatus)>> {
    jobs.into_par_iter()
        .map(|(config, pcm)| {
            let mut output = Vec::new();
            let status = encode_ogg(config, &pcm, &mut output)?;
            Ok((output, status))
        })
        .collect()
}
