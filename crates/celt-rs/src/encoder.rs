//! CELT encoder.

use crate::config::{EncoderConfig, Prediction};
use crate::error::{Error, Result};
use crate::mode::{Mode, ModeInfo};
use crate::status::{EncodeProgress, EncodeStatus};
use crate::sys;

/// Streaming CELT encoder.
///
/// One encoder instance is required per logical stream.  Feed it exactly one
/// frame at a time with [`encode_frame`](Self::encode_frame) (or the float
/// variant), and keep the returned packets in order.
///
/// # Example
///
/// ```
/// use celt::{Encoder, EncoderConfig};
///
/// let config = EncoderConfig::default();
/// let mut encoder = Encoder::new(config).unwrap();
/// let pcm = vec![0i16; 480];
/// let packet = encoder.encode_frame(&pcm).unwrap();
/// assert!(!packet.is_empty());
/// assert_eq!(encoder.status().frames_encoded, 1);
/// ```
pub struct Encoder {
    inner: sys::celt::CELTEncoder,
    mode: Mode,
    config: EncoderConfig,
    status: EncodeStatus,
    total_samples: Option<u64>,
    scratch: Vec<u8>,
    max_packet_bytes: usize,
}

impl Encoder {
    /// Creates a new encoder.
    pub fn new(config: EncoderConfig) -> Result<Self> {
        let max_packet_bytes = config.validate()?;
        let mode = Mode::new(config.sample_rate, config.frame_size)?;
        let inner = sys::celt::celt_encoder_create_custom(mode.as_ref(), config.channels as i32)
            .ok_or(Error::BadArgument("CELT encoder rejected the parameters"))?;
        let mut encoder = Self {
            inner,
            mode,
            status: EncodeStatus::new(config.sample_rate, config.channels),
            config,
            total_samples: None,
            scratch: vec![0u8; max_packet_bytes],
            max_packet_bytes,
        };
        encoder.apply_config();
        Ok(encoder)
    }

    /// Returns the configuration of this encoder.
    pub fn config(&self) -> &EncoderConfig {
        &self.config
    }

    /// Returns information about the underlying CELT mode.
    pub fn mode_info(&self) -> ModeInfo {
        self.mode.info()
    }

    /// Returns a snapshot of the encoder statistics.
    pub fn status(&self) -> &EncodeStatus {
        &self.status
    }

    /// Returns a progress snapshot.  When a total length has been provided
    /// with [`set_total_samples`](Self::set_total_samples), the snapshot can
    /// compute a fraction and a percentage.
    pub fn progress(&self) -> EncodeProgress {
        EncodeProgress::new(self.status.clone(), self.total_samples)
    }

    /// Sets the total number of input samples (per channel) expected by this
    /// encoder.  This is only used for progress reporting.
    pub fn set_total_samples(&mut self, total: Option<u64>) {
        self.total_samples = total;
    }

    /// Resets the encoder state and statistics, keeping the configuration.
    pub fn reset(&mut self) -> Result<()> {
        if !sys::celt::celt_encoder_init_custom(
            &mut self.inner,
            self.mode.as_ref(),
            self.config.channels as i32,
        ) {
            return Err(Error::Internal("could not reset the CELT encoder"));
        }
        self.apply_config();
        self.status = EncodeStatus::new(self.config.sample_rate, self.config.channels);
        Ok(())
    }

    /// Encodes one frame of signed 16-bit PCM.
    ///
    /// `pcm` must contain exactly `frame_size * channels` interleaved samples.
    /// The returned slice is valid until the next call to an `encode_*`
    /// method.
    pub fn encode_frame(&mut self, pcm: &[i16]) -> Result<&[u8]> {
        self.encode_frame_partial(pcm, self.config.frame_size)
    }

    /// Encodes one frame of signed 16-bit PCM, reporting `valid_samples` as
    /// the number of real input samples (used for the final, zero-padded
    /// frame).  `pcm` must still contain a complete frame.
    pub fn encode_frame_partial(&mut self, pcm: &[i16], valid_samples: usize) -> Result<&[u8]> {
        let expected = self.config.samples_per_frame();
        if pcm.len() != expected {
            return Err(Error::BadFrameLength {
                expected: self.config.frame_size,
                actual: pcm.len() / self.config.channels.max(1) as usize,
            });
        }
        if valid_samples > self.config.frame_size {
            return Err(Error::BadArgument("valid_samples exceeds the frame size"));
        }
        let n = sys::celt::celt_encode(
            &mut self.inner,
            pcm,
            self.config.frame_size as i32,
            &mut self.scratch,
            self.max_packet_bytes as i32,
        );
        self.finish_packet(n, valid_samples)
    }

    /// Encodes one frame into a caller-provided buffer.
    ///
    /// The buffer must be at least `max_packet_bytes` long (1275 bytes unless
    /// a lower limit was configured).
    pub fn encode_frame_into(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<usize> {
        self.encode_frame_partial_into(pcm, self.config.frame_size, out)
    }

    /// Encodes a (possibly final) frame into a caller-provided buffer.
    pub fn encode_frame_partial_into(
        &mut self,
        pcm: &[i16],
        valid_samples: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        if out.len() < self.max_packet_bytes {
            return Err(Error::BufferTooSmall {
                size: out.len(),
                needed: self.max_packet_bytes,
            });
        }
        if pcm.len() != self.config.samples_per_frame() {
            return Err(Error::BadFrameLength {
                expected: self.config.frame_size,
                actual: pcm.len() / self.config.channels.max(1) as usize,
            });
        }
        if valid_samples > self.config.frame_size {
            return Err(Error::BadArgument("valid_samples exceeds the frame size"));
        }
        let n = sys::celt::celt_encode(
            &mut self.inner,
            pcm,
            self.config.frame_size as i32,
            out,
            self.max_packet_bytes as i32,
        );
        self.finish_packet_count(n, valid_samples)
    }

    /// Encodes one frame of floating-point PCM in the range `[-1.0, 1.0]`.
    pub fn encode_frame_float(&mut self, pcm: &[f32]) -> Result<&[u8]> {
        self.encode_frame_float_partial(pcm, self.config.frame_size)
    }

    /// Encodes a possibly final frame of floating-point PCM.
    pub fn encode_frame_float_partial(
        &mut self,
        pcm: &[f32],
        valid_samples: usize,
    ) -> Result<&[u8]> {
        if pcm.len() != self.config.samples_per_frame() {
            return Err(Error::BadFrameLength {
                expected: self.config.frame_size,
                actual: pcm.len() / self.config.channels.max(1) as usize,
            });
        }
        if valid_samples > self.config.frame_size {
            return Err(Error::BadArgument("valid_samples exceeds the frame size"));
        }
        let n = sys::celt::celt_encode_float(
            &mut self.inner,
            pcm,
            self.config.frame_size as i32,
            &mut self.scratch,
            self.max_packet_bytes as i32,
        );
        self.finish_packet(n, valid_samples)
    }

    /// Returns the maximum compressed packet size for this encoder.
    pub fn max_packet_bytes(&self) -> usize {
        self.max_packet_bytes
    }

    fn finish_packet(&mut self, len: i32, valid_samples: usize) -> Result<&[u8]> {
        let len = self.finish_packet_count(len, valid_samples)?;
        Ok(&self.scratch[..len])
    }

    fn finish_packet_count(&mut self, len: i32, valid_samples: usize) -> Result<usize> {
        if len < 0 {
            return Err(match sys::celt_error(len) {
                Some(err) => Error::from(err),
                None => Error::Internal("CELT encoder returned an invalid length"),
            });
        }
        let len = len as usize;
        if len > self.max_packet_bytes {
            return Err(Error::Internal("CELT encoder exceeded the packet buffer"));
        }
        self.status.frames_encoded += 1;
        self.status.samples_encoded += valid_samples as u64;
        self.status.bytes_encoded += len as u64;
        self.status.packets_encoded += 1;
        self.status.last_packet_len = len;
        Ok(len)
    }

    fn apply_config(&mut self) {
        let st = &mut self.inner;
        let max_bitrate = 260_000u32.saturating_mul(self.config.channels as u32);
        st.bitrate = self.config.bitrate.min(max_bitrate) as i32;
        st.vbr = self.config.vbr as i32;
        st.constrained_vbr = self.config.constrained_vbr as i32;
        st.complexity = self.config.complexity as i32;
        st.loss_rate = self.config.loss_rate as i32;
        match self.config.prediction {
            Prediction::Independent => {
                st.force_intra = 1;
                st.disable_pf = 1;
            }
            Prediction::ShortTerm => {
                st.force_intra = 0;
                st.disable_pf = 1;
            }
            Prediction::LongTerm => {
                st.force_intra = 0;
                st.disable_pf = 0;
            }
        }
    }
}

impl std::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoder")
            .field("config", &self.config)
            .field("status", &self.status)
            .finish()
    }
}
