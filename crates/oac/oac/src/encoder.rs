//! OAC encoder with status and progress reporting.

use crate::compat;
use crate::config::{EncoderConfig, bandwidth_to_opus};
use crate::packet::{self, Bandwidth, Format, Mode, PacketConfig};
use crate::progress::{EncodePhase, EncodeStatus};
use crate::{Error, Result};

/// Callback invoked with a status snapshot after every encoded packet.
pub type ProgressCallback<'a> = dyn FnMut(&EncodeStatus) + 'a;

enum Backend {
    Opus(Box<rusty_opus::OpusEncoder>),
    Celt {
        encoder: Box<rusty_opus::celt::CeltEncoder>,
        bandwidth: Bandwidth,
        end_band: usize,
    },
}

/// Pure-Rust OAC encoder.
///
/// The encoder owns the codec state and emits one OAC packet per
/// [`Encoder::encode`] call. The input is interleaved `f32` PCM in the
/// nominal `[-1, 1]` range, exactly like liboac's float API.
pub struct Encoder {
    backend: Backend,
    config: EncoderConfig,
    scratch: Vec<u8>,
    status: EncodeStatus,
    total_samples: Option<u64>,
}

impl core::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Encoder")
            .field("config", &self.config)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Encoder {
    /// Create an encoder from a validated configuration.
    pub fn new(config: EncoderConfig) -> Result<Self> {
        config.validate()?;
        let backend = if config.format == Format::Ambisonics || config.channels > 2 {
            let mut encoder = rusty_opus::celt::CeltEncoder::new(
                rusty_opus::modes::default_mode(),
                usize::from(config.channels),
            );
            encoder.upsample = (48_000 / config.sample_rate) as usize;
            encoder.complexity = i32::from(config.complexity);
            encoder.lsb_depth = 24;
            encoder.ambisonics = config.format == Format::Ambisonics;
            let bandwidth = config
                .bandwidth
                .unwrap_or_else(|| default_multichannel_bandwidth(config.sample_rate));
            let bandwidth = if bandwidth == Bandwidth::Mediumband {
                Bandwidth::Wideband
            } else {
                bandwidth
            };
            let end_band = bandwidth_end_band(bandwidth);
            Backend::Celt {
                encoder: Box::new(encoder),
                bandwidth,
                end_band,
            }
        } else {
            let mut inner = rusty_opus::OpusEncoder::new(
                config.sample_rate as i32,
                usize::from(config.channels),
                config.application.to_opus()?,
            )?;
            inner.bitrate_bps = config.bitrate_bps as i32;
            inner.complexity = i32::from(config.complexity);
            inner.use_cbr = config.use_cbr;
            inner.use_inband_fec = config.use_inband_fec;
            inner.packet_loss_perc = i32::from(config.packet_loss_percent);
            inner.force_bandwidth = config.bandwidth.map(bandwidth_to_opus);
            inner.max_bandwidth = config
                .max_bandwidth
                .map(bandwidth_to_opus)
                .unwrap_or(rusty_opus::Bandwidth::Fullband);
            inner.signal_type = config.signal.map(crate::config::Signal::to_opus);
            Backend::Opus(Box::new(inner))
        };

        let status = EncodeStatus {
            phase: EncodePhase::Buffering,
            frames_done: 0,
            samples_done: 0,
            frame_size: 0,
            channels: config.channels,
            bytes_done: 0,
            last_packet_bytes: 0,
            total_samples: None,
        };
        Ok(Self {
            backend,
            config,
            scratch: vec![0u8; 4096],
            status,
            total_samples: None,
        })
    }

    /// The configuration this encoder was created with.
    #[must_use]
    pub const fn config(&self) -> &EncoderConfig {
        &self.config
    }

    /// Declare the total input length, in samples per channel, so
    /// [`EncodeStatus::fraction`] can report a percentage.
    pub fn set_total_samples(&mut self, total_samples: u64) {
        self.total_samples = Some(total_samples);
        self.status.total_samples = Some(total_samples);
    }

    /// Current status snapshot.
    #[must_use]
    pub const fn status(&self) -> EncodeStatus {
        self.status
    }

    /// Current status snapshot (alias for code that prefers a method name).
    #[must_use]
    pub const fn progress(&self) -> EncodeStatus {
        self.status
    }

    /// Encode one frame of interleaved PCM into `output`, returning the packet
    /// length in bytes.
    pub fn encode(&mut self, pcm: &[f32], frame_size: usize, output: &mut [u8]) -> Result<usize> {
        self.encode_impl(pcm, frame_size, output, None)
    }

    /// Encode one frame and report a status snapshot after the packet is
    /// written.
    pub fn encode_with_progress(
        &mut self,
        pcm: &[f32],
        frame_size: usize,
        output: &mut [u8],
        progress: &mut ProgressCallback<'_>,
    ) -> Result<usize> {
        self.encode_impl(pcm, frame_size, output, Some(progress))
    }

    fn encode_impl(
        &mut self,
        pcm: &[f32],
        frame_size: usize,
        output: &mut [u8],
        progress: Option<&mut ProgressCallback<'_>>,
    ) -> Result<usize> {
        if frame_size == 0 {
            return Err(Error::BadArg("frame size must be positive"));
        }
        let channels = usize::from(self.config.channels);
        let needed = frame_size
            .checked_mul(channels)
            .ok_or(Error::BadArg("frame size overflow"))?;
        if pcm.len() < needed {
            return Err(Error::BadArg("PCM buffer is shorter than the frame"));
        }
        if output.is_empty() {
            return Err(Error::BufferTooSmall(1));
        }

        let (written, frames) = match &mut self.backend {
            Backend::Opus(inner) => {
                let n = inner.encode(&pcm[..needed], frame_size, &mut self.scratch)?;
                if n == 0 || n > self.scratch.len() {
                    return Err(Error::InvalidPacket("codec produced an invalid packet"));
                }
                let (opus_toc, ranges, _end) =
                    rusty_opus::repacketizer::parse_packet(&self.scratch[..n], false)?;
                if ranges.is_empty() || ranges.len() > packet::MAX_FRAMES_PER_PACKET {
                    return Err(Error::InvalidPacket(
                        "codec produced an invalid frame count",
                    ));
                }
                let frames: Vec<&[u8]> = ranges
                    .iter()
                    .map(|&(start, len)| &self.scratch[start..start + len])
                    .collect();
                let config = compat::config_from_opus_toc(opus_toc, self.config.channels)?;
                let vbr = compat::opus_packet_is_vbr(opus_toc, &self.scratch[..n]);
                let written = packet::write_packet(&config, &frames, vbr, 0, output)?;
                (written, frames.len())
            }
            Backend::Celt {
                encoder,
                bandwidth,
                end_band,
            } => {
                let rate = self.config.sample_rate as usize;
                let quarter = rate / 400;
                let max_subframe = rate / 50; // 20 ms
                if frame_size % quarter != 0 {
                    return Err(Error::BadArg(
                        "multichannel CELT frame must be a multiple of 2.5 ms",
                    ));
                }
                let mut subframes = Vec::new();
                let mut offset = 0usize;
                while offset < frame_size {
                    let n = (frame_size - offset).min(max_subframe);
                    if !matches!(n, x if x == rate / 400 || x == rate / 200 || x == rate / 100 || x == rate / 50)
                    {
                        return Err(Error::BadArg(
                            "multichannel CELT supports 2.5/5/10/20 ms sub-frames",
                        ));
                    }
                    let n_bytes = ((u64::from(self.config.bitrate_bps) * n as u64)
                        / (8 * rate as u64))
                        .max(2) as usize;
                    if n_bytes > packet::MAX_FRAME_SIZE {
                        return Err(Error::BadArg("bitrate requires an oversized frame"));
                    }
                    let mut planar = vec![0.0f32; n * channels];
                    for t in 0..n {
                        for c in 0..channels {
                            planar[c * n + t] = pcm[(offset + t) * channels + c];
                        }
                    }
                    let mut rc = rusty_opus::range_coder::RangeCoder::new_encoder(n_bytes as u32);
                    encoder.encode_with_budget(
                        &planar,
                        n,
                        &mut rc,
                        0,
                        *end_band,
                        (n_bytes * 8) as i32,
                    );
                    rc.done();
                    if rc.error != 0 {
                        return Err(Error::Internal("CELT range coder overflow"));
                    }
                    subframes.push(rc.buf[..n_bytes].to_vec());
                    offset += n;
                }
                // For 40/60/80/120 ms the base frame is 20 ms; for the
                // shorter requests it is the request itself.
                let base_n = frame_size.min(max_subframe);
                let duration_units = (base_n / quarter).max(1) as u8;
                let config = PacketConfig {
                    mode: Mode::CeltOnly,
                    bandwidth: *bandwidth,
                    duration_units,
                    channels: self.config.channels,
                    format: self.config.format,
                };
                let refs: Vec<&[u8]> = subframes.iter().map(Vec::as_slice).collect();
                let written = packet::write_packet(&config, &refs, false, 0, output)?;
                (written, subframes.len())
            }
        };

        self.status.phase = EncodePhase::Encoding;
        self.status.frames_done += frames as u64;
        self.status.samples_done += frame_size as u64;
        self.status.frame_size = frame_size;
        self.status.bytes_done += written as u64;
        self.status.last_packet_bytes = written;
        if let Some(progress) = progress {
            progress(&self.status);
        }
        Ok(written)
    }

    /// Mark the stream finished and emit the terminal status snapshot.
    pub fn finish(&mut self) {
        self.finish_impl(None);
    }

    /// Mark the stream finished and report the terminal status.
    pub fn finish_with_progress(&mut self, progress: &mut ProgressCallback<'_>) {
        self.finish_impl(Some(progress));
    }

    fn finish_impl(&mut self, progress: Option<&mut ProgressCallback<'_>>) {
        self.status.phase = EncodePhase::Finished;
        if let Some(progress) = progress {
            progress(&self.status);
        }
    }
}

fn default_multichannel_bandwidth(rate: u32) -> Bandwidth {
    match rate {
        8_000 => Bandwidth::Narrowband,
        12_000 | 16_000 => Bandwidth::Wideband,
        24_000 => Bandwidth::Superwideband,
        _ => Bandwidth::Fullband,
    }
}

fn bandwidth_end_band(bandwidth: Bandwidth) -> usize {
    match bandwidth {
        Bandwidth::Narrowband => 13,
        Bandwidth::Mediumband | Bandwidth::Wideband => 17,
        Bandwidth::Superwideband => 19,
        Bandwidth::Fullband => 21,
    }
}

/// Compatibility alias matching the C API's `OacEncoder` naming.
pub type OacEncoder = Encoder;
