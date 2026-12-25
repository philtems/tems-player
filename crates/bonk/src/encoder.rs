//! Streaming Bonk encoder.

use std::io::Write;

use crate::bitstream::BitWriter;
use crate::consts::{
    divide, shift, BASE_QUANT, MAX_TAP, RATE_VARIATION, SAMPLE_FACTOR, SAMPLE_SHIFT,
};
use crate::list::write_list;
use crate::predictor::modified_levinson_durbin;
use crate::{AudioInfo, Error, Result};

/// Options controlling the encoder.
#[derive(Debug, Clone)]
pub struct EncodeOptions {
    /// Lossless mode. When enabled, down-sampling is forced to `1`.
    pub lossless: bool,
    /// Perceptual quantization level (default `1.0`, higher means more loss).
    pub quality: f64,
    /// Down-sampling ratio (default `2`, must be at least `1`).
    pub down_sampling: u8,
    /// Predictor order (default `128`, must be in `1..=2048`).
    pub predictor_taps: u16,
    /// Use middle/side stereo when possible (default `true`).
    pub mid_side: bool,
    /// Samples per packet. `None` selects the same automatic value as Bonk.
    pub samples_per_packet: Option<u16>,
    /// Comment stored before the `\0BONK` magic. Must not contain NUL bytes.
    pub comment: String,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            lossless: false,
            quality: 1.0,
            down_sampling: 2,
            predictor_taps: 128,
            mid_side: true,
            samples_per_packet: None,
            comment: String::new(),
        }
    }
}

impl EncodeOptions {
    /// Convenience constructor matching `bonk encode -l` defaults.
    pub fn lossless() -> Self {
        Self {
            lossless: true,
            quality: 0.0,
            down_sampling: 1,
            predictor_taps: 32,
            mid_side: true,
            samples_per_packet: None,
            comment: String::new(),
        }
    }
}

/// Progress and statistics for an in-flight encoding.
#[derive(Debug, Clone, Copy)]
pub struct EncodeStatus {
    /// Number of samples declared in the header.
    pub total_samples: u64,
    /// Number of input samples represented by emitted packets.
    pub samples_encoded: u64,
    /// Number of packets emitted so far.
    pub packets_encoded: u64,
    /// Total number of packets that will be emitted.
    pub total_packets: u64,
    /// Size in bytes of the stream header.
    pub header_bytes: u64,
    /// Size in bytes of the bitstream emitted so far.
    pub bitstream_bytes: u64,
    /// Sample rate of the stream.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    pub channels: u8,
    /// Whether lossless mode is active.
    pub lossless: bool,
}

impl EncodeStatus {
    /// Total bytes emitted so far (header plus bitstream).
    pub fn bytes_written(&self) -> u64 {
        self.header_bytes + self.bitstream_bytes
    }

    /// Encoding progress in the `0.0..=1.0` range.
    pub fn progress(&self) -> f64 {
        if self.total_samples == 0 {
            1.0
        } else {
            (self.samples_encoded as f64 / self.total_samples as f64).clamp(0.0, 1.0)
        }
    }

    /// Encoding progress in percent.
    pub fn percent(&self) -> f64 {
        self.progress() * 100.0
    }

    /// Whether all declared samples have been encoded.
    pub fn is_complete(&self) -> bool {
        self.samples_encoded >= self.total_samples
    }

    /// Duration of the encoded audio in seconds.
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        self.samples_encoded as f64 / f64::from(self.channels) / f64::from(self.sample_rate)
    }

    /// Average bitrate in kbit/s, including the header.
    pub fn bitrate_kbps(&self) -> f64 {
        let seconds = self.duration_seconds();
        if seconds <= 0.0 {
            0.0
        } else {
            self.bytes_written() as f64 * 8.0 / seconds / 1000.0
        }
    }

    /// Ratio between the original 16-bit PCM size and the encoded size.
    pub fn compression_ratio(&self) -> f64 {
        let written = self.bytes_written();
        if written == 0 {
            0.0
        } else {
            (self.total_samples * 2) as f64 / written as f64
        }
    }
}

/// Streaming Bonk encoder.
///
/// The header is written when the encoder is created. Feed interleaved 16-bit
/// samples with [`Encoder::write_samples`], then call [`Encoder::finish`].
/// Progress can be polled with [`Encoder::status`] or observed through a
/// callback configured with [`Encoder::on_progress`].
pub struct Encoder<W: Write> {
    bit_out: BitWriter<W>,
    channels: usize,
    sample_rate: u32,
    lossless: bool,
    mid_side: bool,
    n_taps: usize,
    down_sampling: usize,
    samples_per_packet: usize,
    quant_level: f64,

    samples_size: usize,
    total_samples: u64,
    samples_in: u64,
    samples_encoded: u64,
    packets_encoded: u64,
    total_packets: u64,
    header_bytes: u64,

    tail: Vec<i32>,
    output_samples: Vec<Vec<i32>>,
    packet: Vec<i32>,
    filled: usize,

    progress_cb: Option<ProgressCallback>,
}

type ProgressCallback = Box<dyn FnMut(&EncodeStatus)>;

impl<W: Write> Encoder<W> {
    /// Create an encoder and immediately write the stream header.
    pub fn new(writer: W, info: AudioInfo, options: EncodeOptions) -> Result<Self> {
        if info.sample_rate == 0 {
            return Err(Error::InvalidConfig("sample rate must be non-zero"));
        }
        if info.channels == 0 {
            return Err(Error::InvalidConfig("channel count must be non-zero"));
        }
        if info.total_samples > u64::from(u32::MAX) {
            return Err(Error::InvalidConfig(
                "too many samples for the Bonk header (maximum is u32::MAX)",
            ));
        }
        if info.total_samples % u64::from(info.channels) != 0 {
            return Err(Error::InvalidConfig(
                "total sample count must be a multiple of the channel count",
            ));
        }
        if !options.quality.is_finite() || options.quality < 0.0 {
            return Err(Error::InvalidConfig(
                "quality must be a finite non-negative value",
            ));
        }
        if options.down_sampling == 0 {
            return Err(Error::InvalidConfig("down-sampling must be at least 1"));
        }
        if options.predictor_taps == 0 || options.predictor_taps as usize > MAX_TAP {
            return Err(Error::InvalidConfig("predictor order must be in 1..=2048"));
        }
        if options.comment.as_bytes().contains(&0) {
            return Err(Error::InvalidConfig("comment must not contain NUL bytes"));
        }

        let channels = usize::from(info.channels);
        let lossless = options.lossless;
        let down_sampling = if lossless {
            1
        } else {
            usize::from(options.down_sampling)
        };
        let n_taps = usize::from(options.predictor_taps);
        let mid_side = options.mid_side && channels >= 2;

        let samples_per_packet = match options.samples_per_packet {
            Some(value) => {
                if value == 0 {
                    return Err(Error::InvalidConfig("samples per packet must be non-zero"));
                }
                usize::from(value)
            }
            None => {
                let packet_size = (2048u64 * u64::from(info.sample_rate) / 44100) as usize;
                (packet_size / down_sampling).max(1)
            }
        };

        if samples_per_packet > usize::from(u16::MAX) {
            return Err(Error::InvalidConfig(
                "samples per packet does not fit in the Bonk header",
            ));
        }

        if samples_per_packet * down_sampling < n_taps {
            return Err(Error::InvalidConfig(
                "packet must contain at least as many samples per channel as predictor taps",
            ));
        }

        let samples_size = channels * down_sampling * samples_per_packet;
        if samples_size == 0 {
            return Err(Error::InvalidConfig("packet size is zero"));
        }

        let total_packets = if info.total_samples == 0 {
            0
        } else {
            (info.total_samples + samples_size as u64 - 1) / samples_size as u64
        };

        let tail = vec![0i32; n_taps * channels];
        let output_samples = vec![vec![0i32; samples_per_packet]; channels];

        let mut header = Vec::with_capacity(options.comment.len() + 22);
        header.extend_from_slice(options.comment.as_bytes());
        header.extend_from_slice(&[0, b'B', b'O', b'N', b'K']);
        header.push(0); // format version
        header.extend_from_slice(&(info.total_samples as u32).to_le_bytes());
        header.extend_from_slice(&info.sample_rate.to_le_bytes());
        header.push(info.channels);
        header.push(u8::from(lossless));
        header.push(u8::from(mid_side));
        header.extend_from_slice(&options.predictor_taps.to_le_bytes());
        header.push(down_sampling as u8);
        header.extend_from_slice(&(samples_per_packet as u16).to_le_bytes());

        let header_bytes = header.len() as u64;
        let mut bit_out = BitWriter::new(writer);
        bit_out.write_aligned(&header)?;

        Ok(Self {
            bit_out,
            channels,
            sample_rate: info.sample_rate,
            lossless,
            mid_side,
            n_taps,
            down_sampling,
            samples_per_packet,
            quant_level: options.quality,
            samples_size,
            total_samples: info.total_samples,
            samples_in: 0,
            samples_encoded: 0,
            packets_encoded: 0,
            total_packets,
            header_bytes,
            tail,
            output_samples,
            packet: vec![0i32; samples_size],
            filled: 0,
            progress_cb: None,
        })
    }

    /// Install a callback invoked after every encoded packet and at finish.
    pub fn on_progress<F>(mut self, callback: F) -> Self
    where
        F: FnMut(&EncodeStatus) + 'static,
    {
        self.progress_cb = Some(Box::new(callback));
        self
    }

    /// Current progress and statistics.
    pub fn status(&self) -> EncodeStatus {
        let written = self.bit_out.bytes_written();
        EncodeStatus {
            total_samples: self.total_samples,
            samples_encoded: self.samples_encoded,
            packets_encoded: self.packets_encoded,
            total_packets: self.total_packets,
            header_bytes: self.header_bytes,
            bitstream_bytes: written.saturating_sub(self.header_bytes),
            sample_rate: self.sample_rate,
            channels: self.channels as u8,
            lossless: self.lossless,
        }
    }

    /// Number of input samples still expected by [`Encoder::finish`].
    pub fn samples_remaining(&self) -> u64 {
        self.total_samples.saturating_sub(self.samples_in)
    }

    /// Feed interleaved 16-bit samples.
    ///
    /// Samples may be supplied in arbitrarily sized chunks. The total number
    /// of samples supplied must exactly match the header's declared value.
    pub fn write_samples(&mut self, samples: &[i16]) -> Result<()> {
        if samples.len() as u64 > self.samples_remaining() {
            return Err(Error::TooManySamples);
        }
        for &sample in samples {
            if self.samples_in >= self.total_samples {
                return Err(Error::TooManySamples);
            }
            self.packet[self.filled] = i32::from(sample);
            self.filled += 1;
            self.samples_in += 1;

            if self.filled == self.samples_size {
                self.encode_current_packet()?;
                self.filled = 0;
            }
        }
        Ok(())
    }

    fn encode_current_packet(&mut self) -> Result<()> {
        let mut samples = std::mem::take(&mut self.packet);
        let result = self.store_packet(&mut samples);
        self.packet = samples;
        result?;

        self.packets_encoded += 1;
        self.samples_encoded =
            (self.samples_encoded + self.samples_size as u64).min(self.total_samples);
        self.emit_progress();
        Ok(())
    }

    fn store_packet(&mut self, samples: &mut [i32]) -> Result<()> {
        debug_assert_eq!(samples.len(), self.samples_size);
        let channels = self.channels;

        if !self.lossless {
            for sample in samples.iter_mut() {
                *sample <<= SAMPLE_SHIFT;
            }
        }

        if self.mid_side {
            for i in (0..samples.len()).step_by(channels) {
                samples[i] = samples[i].wrapping_add(samples[i + 1]);
                samples[i + 1] = samples[i + 1].wrapping_sub(shift(samples[i], 1));
            }
        }

        let tail_len = self.tail.len();
        let mut window = Vec::with_capacity(tail_len * 2 + self.samples_size);
        window.extend_from_slice(&self.tail);
        window.extend_from_slice(samples);
        window.resize(tail_len * 2 + self.samples_size, 0);

        let mut k = vec![0i32; self.n_taps];
        modified_levinson_durbin(&mut window, channels, &mut k)?;
        write_list(&k, false, &mut self.bit_out)?;

        // Update the history with the last `tail_len` transformed samples.
        if self.samples_size >= tail_len {
            self.tail
                .copy_from_slice(&samples[self.samples_size - tail_len..]);
        } else {
            let mut combined = Vec::with_capacity(tail_len + self.samples_size);
            combined.extend_from_slice(&self.tail);
            combined.extend_from_slice(samples);
            let start = combined.len() - tail_len;
            self.tail.copy_from_slice(&combined[start..]);
        }

        // Down-sample the whitened window.
        let stride = self.down_sampling * channels;
        for channel in 0..channels {
            for i in 0..self.samples_per_packet {
                let mut sum = 0i32;
                let mut index = tail_len + channel + i * stride;
                for _ in 0..self.down_sampling {
                    sum = sum.wrapping_add(window[index]);
                    index += channels;
                }
                self.output_samples[channel][i] = sum;
            }
        }

        if !self.lossless {
            let mut energy2 = 0.0f64;
            let mut energy1 = 0.0f64;
            for channel in &self.output_samples {
                for &value in channel {
                    let sample = f64::from(value);
                    energy2 += sample * sample;
                    energy1 += sample.abs();
                }
            }
            let count = (channels * self.samples_per_packet) as f64;
            energy2 = (energy2 / count).sqrt();
            energy1 = std::f64::consts::SQRT_2 * energy1 / count;

            if energy2 > energy1 {
                energy2 += (energy2 - energy1) * RATE_VARIATION;
            }

            let mut quant =
                (BASE_QUANT * self.quant_level * energy2 / f64::from(SAMPLE_FACTOR)) as i32;
            quant = quant.clamp(1, 65535);
            self.bit_out.write_uint(quant as u32, 16)?;

            let quant = quant * SAMPLE_FACTOR;
            for channel in 0..channels {
                for i in 0..self.samples_per_packet {
                    self.output_samples[channel][i] =
                        divide(self.output_samples[channel][i], quant);
                }
            }
        }

        for channel in 0..channels {
            write_list(&self.output_samples[channel], true, &mut self.bit_out)?;
        }

        Ok(())
    }

    fn emit_progress(&mut self) {
        let status = self.status();
        if let Some(callback) = self.progress_cb.as_mut() {
            callback(&status);
        }
    }

    /// Pad the final packet, flush the bitstream and return the writer.
    pub fn finish(mut self) -> Result<W> {
        if self.samples_in != self.total_samples {
            return Err(Error::NotEnoughSamples {
                expected: self.total_samples,
                got: self.samples_in,
            });
        }

        if self.filled != 0 {
            for sample in self.packet[self.filled..].iter_mut() {
                *sample = 0;
            }
            self.encode_current_packet()?;
            self.filled = 0;
        }

        self.bit_out.flush()?;
        self.samples_encoded = self.total_samples;
        self.emit_progress();
        Ok(self.bit_out.into_inner())
    }
}

/// Encode a complete buffer of interleaved 16-bit samples in one call.
pub fn encode_samples<W: Write>(
    writer: W,
    info: AudioInfo,
    options: &EncodeOptions,
    samples: &[i16],
) -> Result<W> {
    let mut encoder = Encoder::new(writer, info, options.clone())?;
    encoder.write_samples(samples)?;
    encoder.finish()
}
