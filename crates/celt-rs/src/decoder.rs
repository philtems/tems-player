//! CELT decoder.

use crate::config::DecoderConfig;
use crate::error::{Error, Result};
use crate::mode::{Mode, ModeInfo};
use crate::status::{DecodeProgress, DecodeStatus};
use crate::sys;

/// Streaming CELT decoder.
///
/// # Example
///
/// ```
/// use celt::{Decoder, DecoderConfig, Encoder, EncoderConfig};
///
/// let mut encoder = Encoder::new(EncoderConfig::default()).unwrap();
/// let mut decoder = Decoder::new(DecoderConfig::default()).unwrap();
/// let pcm = vec![0i16; 480];
/// let packet = encoder.encode_frame(&pcm).unwrap().to_vec();
/// let mut out = vec![0i16; 480];
/// let decoded = decoder.decode(&packet, &mut out).unwrap();
/// assert_eq!(decoded, 480);
/// ```
pub struct Decoder {
    inner: sys::celt::CELTDecoder,
    mode: Mode,
    config: DecoderConfig,
    status: DecodeStatus,
    total_samples: Option<u64>,
}

impl Decoder {
    /// Creates a new decoder.
    pub fn new(config: DecoderConfig) -> Result<Self> {
        config.validate()?;
        let mode = Mode::new(config.sample_rate, config.frame_size)?;
        let inner = sys::celt::celt_decoder_create_custom(mode.as_ref(), config.channels as i32)
            .ok_or(Error::BadArgument("CELT decoder rejected the parameters"))?;
        Ok(Self {
            inner,
            mode,
            status: DecodeStatus::new(config.sample_rate, config.channels),
            config,
            total_samples: None,
        })
    }

    /// Returns the decoder configuration.
    pub fn config(&self) -> &DecoderConfig {
        &self.config
    }

    /// Returns information about the underlying CELT mode.
    pub fn mode_info(&self) -> ModeInfo {
        self.mode.info()
    }

    /// Number of samples (per channel) to discard at the beginning of the
    /// stream.  The reference decoder expects the first frame to be trimmed by
    /// this amount, which equals the mode overlap.
    pub fn lookahead(&self) -> usize {
        self.mode.info().overlap
    }

    /// Returns a snapshot of the decoder statistics.
    pub fn status(&self) -> &DecodeStatus {
        &self.status
    }

    /// Returns a progress snapshot.
    pub fn progress(&self) -> DecodeProgress {
        DecodeProgress::new(self.status.clone(), self.total_samples)
    }

    /// Sets the total number of samples expected, for progress reporting.
    pub fn set_total_samples(&mut self, total: Option<u64>) {
        self.total_samples = total;
    }

    /// Resets the decoder state.
    pub fn reset(&mut self) -> Result<()> {
        if !sys::celt::celt_decoder_init_custom(
            &mut self.inner,
            self.mode.as_ref(),
            self.config.channels as i32,
        ) {
            return Err(Error::Internal("could not reset the CELT decoder"));
        }
        self.status = DecodeStatus::new(self.config.sample_rate, self.config.channels);
        Ok(())
    }

    /// Decodes one compressed packet into signed 16-bit PCM.
    ///
    /// `pcm` must have room for `frame_size * channels` interleaved samples.
    /// Returns the number of samples per channel written.
    pub fn decode(&mut self, packet: &[u8], pcm: &mut [i16]) -> Result<usize> {
        self.check_output(pcm.len())?;
        let result = sys::celt::celt_decode(
            &mut self.inner,
            Some(packet),
            packet.len() as i32,
            pcm,
            self.config.frame_size as i32,
        );
        self.finish_packet(result, packet.len())
    }

    /// Decodes one compressed packet into floating-point PCM.
    ///
    /// `pcm` must have room for `frame_size * channels` samples.
    pub fn decode_float(&mut self, packet: &[u8], pcm: &mut [f32]) -> Result<usize> {
        self.check_output(pcm.len())?;
        let result = sys::celt::celt_decode_float(
            &mut self.inner,
            Some(packet),
            packet.len() as i32,
            pcm,
            self.config.frame_size as i32,
        );
        self.finish_packet(result, packet.len())
    }

    /// Runs packet-loss concealment for one frame.
    pub fn decode_lost(&mut self, pcm: &mut [i16]) -> Result<usize> {
        self.check_output(pcm.len())?;
        let result = sys::celt::celt_decode(
            &mut self.inner,
            None,
            0,
            pcm,
            self.config.frame_size as i32,
        );
        let samples = self.finish_packet(result, 0)?;
        self.status.lost_packets += 1;
        Ok(samples)
    }

    fn check_output(&self, len: usize) -> Result<()> {
        let expected = self.config.frame_size * self.config.channels as usize;
        if len < expected {
            return Err(Error::BufferTooSmall {
                size: len,
                needed: expected,
            });
        }
        Ok(())
    }

    fn finish_packet(&mut self, result: i32, packet_len: usize) -> Result<usize> {
        if result < 0 {
            return Err(match sys::celt_error(result) {
                Some(err) => Error::from(err),
                None => Error::Internal("CELT decoder returned an invalid length"),
            });
        }
        let samples = result as usize;
        self.status.frames_decoded += 1;
        self.status.samples_decoded += samples as u64;
        self.status.bytes_consumed += packet_len as u64;
        self.status.last_packet_len = packet_len;
        Ok(samples)
    }
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder")
            .field("config", &self.config)
            .field("status", &self.status)
            .finish()
    }
}
