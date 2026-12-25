//! OAC decoder.

use crate::compat;
use crate::config::DecoderConfig;
use crate::packet::{Bandwidth, Format, Packet};
use crate::{Error, Result};

enum Backend {
    Opus(Box<rusty_opus::OpusDecoder>),
    Celt(Box<rusty_opus::celt::CeltDecoder>),
}

/// Pure-Rust OAC decoder.
///
/// The decoder owns the codec state and accepts one OAC packet per call.
/// Output is interleaved `f32` PCM in `[-1, 1]`.
pub struct Decoder {
    backend: Backend,
    config: DecoderConfig,
    scratch: Vec<f32>,
}

impl core::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Decoder")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// Create a decoder for `sample_rate`, `channels` and `format`.
    pub fn new(config: DecoderConfig) -> Result<Self> {
        config.validate()?;
        let channels = usize::from(config.channels);
        let backend = if config.format == Format::Ambisonics || channels > 2 {
            let mut dec =
                rusty_opus::celt::CeltDecoder::new(rusty_opus::modes::default_mode(), channels);
            dec.downsample = (48_000 / config.sample_rate) as usize;
            Backend::Celt(Box::new(dec))
        } else {
            Backend::Opus(Box::new(rusty_opus::OpusDecoder::new(
                config.sample_rate as i32,
                channels,
            )?))
        };
        Ok(Self {
            backend,
            config,
            scratch: Vec::new(),
        })
    }

    /// The configuration this decoder was created with.
    #[must_use]
    pub const fn config(&self) -> &DecoderConfig {
        &self.config
    }

    /// Decode one OAC packet whose duration is known by the caller.
    ///
    /// `frame_size` is the number of samples per channel produced by the
    /// packet. Use [`Decoder::decode_packet`] to derive it from the packet
    /// itself.
    pub fn decode(
        &mut self,
        packet: &[u8],
        frame_size: usize,
        output: &mut [f32],
    ) -> Result<usize> {
        let parsed = Packet::parse(packet)?;
        self.decode_parsed(&parsed, frame_size, output)
    }

    /// Decode one OAC packet, deriving its duration from the ToC.
    pub fn decode_packet(&mut self, packet: &[u8], output: &mut [f32]) -> Result<usize> {
        let parsed = Packet::parse(packet)?;
        let frame_size = parsed.toc.samples_per_packet(self.config.sample_rate);
        self.decode_parsed(&parsed, frame_size, output)
    }

    /// Decode a lost packet of `frame_size` samples by running codec PLC.
    pub fn decode_lost(&mut self, frame_size: usize, output: &mut [f32]) -> Result<usize> {
        match &mut self.backend {
            Backend::Opus(inner) => Ok(inner.decode(&[], frame_size, output)?),
            Backend::Celt(inner) => {
                inner.conceal_lost(frame_size, output);
                Ok(frame_size)
            }
        }
    }

    fn decode_parsed(
        &mut self,
        parsed: &Packet<'_>,
        frame_size: usize,
        output: &mut [f32],
    ) -> Result<usize> {
        match &mut self.backend {
            Backend::Opus(inner) => {
                if parsed.toc.format != Format::Standard {
                    return Err(Error::Unsupported(
                        "ambisonics packets need a native multichannel backend",
                    ));
                }
                let opus = compat::oac_to_opus_packet(parsed)?;
                Ok(inner.decode(&opus, frame_size, output)?)
            }
            Backend::Celt(inner) => {
                if usize::from(parsed.toc.channels) != usize::from(self.config.channels) {
                    return Err(Error::Unsupported(
                        "native multichannel OAC does not downmix channel counts",
                    ));
                }
                let channels = usize::from(self.config.channels);
                let end_band = match parsed.toc.bandwidth {
                    Bandwidth::Narrowband => 13,
                    Bandwidth::Mediumband | Bandwidth::Wideband => 17,
                    Bandwidth::Superwideband => 19,
                    Bandwidth::Fullband => 21,
                };
                let count = parsed.frames.len();
                let per_frame = if count == 0 {
                    0
                } else {
                    parsed.toc.samples_per_frame(self.config.sample_rate)
                };
                let total = per_frame * count;
                if total != frame_size {
                    return Err(Error::BadArg("frame size does not match packet"));
                }
                if output.len() < total * channels {
                    return Err(Error::BufferTooSmall(total * channels));
                }
                let plane = per_frame * channels;
                if self.scratch.len() < plane {
                    self.scratch.resize(plane, 0.0);
                }
                for (i, frame) in parsed.frames.iter().enumerate() {
                    let planar = &mut self.scratch[..plane];
                    planar.fill(0.0);
                    if frame.is_empty() {
                        inner.conceal_lost(per_frame, planar);
                    } else {
                        let got = inner.decode_with_bands(frame, per_frame, planar, 0, end_band);
                        if got != per_frame {
                            return Err(Error::InvalidPacket("CELT frame decode failed"));
                        }
                    }
                    for t in 0..per_frame {
                        for c in 0..channels {
                            output[(i * per_frame + t) * channels + c] = planar[c * per_frame + t];
                        }
                    }
                }
                Ok(total)
            }
        }
    }
}

/// Compatibility alias matching the C API's `OacDecoder` naming.
pub type OacDecoder = Decoder;
