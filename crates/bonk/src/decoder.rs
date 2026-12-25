//! Streaming Bonk decoder.

use std::io::Read;

use crate::bitstream::BitReader;
use crate::consts::{shift, MAX_TAP, SAMPLE_FACTOR};
use crate::list::read_list;
use crate::predictor::Lattice;
use crate::{Error, Result};

/// Information parsed from a Bonk stream header.
#[derive(Debug, Clone)]
pub struct StreamInfo {
    /// Comment stored before the `\0BONK` magic.
    pub comment: String,
    /// Total number of interleaved samples in the stream.
    pub total_samples: u64,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    pub channels: u8,
    /// Whether the stream is lossless.
    pub lossless: bool,
    /// Whether middle/side stereo was used.
    pub mid_side: bool,
    /// Predictor order.
    pub predictor_taps: u16,
    /// Down-sampling ratio.
    pub down_sampling: u8,
    /// Number of down-sampled samples per packet.
    pub samples_per_packet: u16,
}

/// Progress information for a decoder.
#[derive(Debug, Clone, Copy)]
pub struct DecodeStatus {
    pub total_samples: u64,
    pub samples_decoded: u64,
    pub sample_rate: u32,
    pub channels: u8,
    pub lossless: bool,
}

impl DecodeStatus {
    pub fn progress(&self) -> f64 {
        if self.total_samples == 0 {
            1.0
        } else {
            (self.samples_decoded as f64 / self.total_samples as f64).clamp(0.0, 1.0)
        }
    }

    pub fn percent(&self) -> f64 {
        self.progress() * 100.0
    }

    pub fn is_complete(&self) -> bool {
        self.samples_decoded >= self.total_samples
    }
}

fn read_u16<R: Read>(input: &mut BitReader<R>) -> Result<u16> {
    let mut bytes = [0u8; 2];
    input.read_aligned_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32<R: Read>(input: &mut BitReader<R>) -> Result<u32> {
    let mut bytes = [0u8; 4];
    input.read_aligned_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_header<R: Read>(input: &mut BitReader<R>) -> Result<StreamInfo> {
    let mut buffer = Vec::new();
    const MAX_HEADER: usize = 1_000_000;

    loop {
        buffer.push(input.read_aligned_byte()?);
        if buffer.len() >= 5 && &buffer[buffer.len() - 5..] == b"\0BONK" {
            break;
        }
        if buffer.len() > MAX_HEADER {
            return Err(Error::InvalidHeader(
                "could not find the \\0BONK marker in the first 1000000 bytes",
            ));
        }
    }

    let marker_start = buffer.len() - 5;
    let comment = String::from_utf8_lossy(&buffer[..marker_start]).into_owned();

    let version = input.read_aligned_byte()?;
    if version != 0 {
        return Err(Error::UnsupportedVersion(version));
    }

    let total_samples = u64::from(read_u32(input)?);
    let sample_rate = read_u32(input)?;
    let channels = input.read_aligned_byte()?;
    let lossless = input.read_aligned_byte()? != 0;
    let mid_side = input.read_aligned_byte()? != 0;
    let predictor_taps = read_u16(input)?;
    let down_sampling = input.read_aligned_byte()?;
    let samples_per_packet = read_u16(input)?;

    if channels == 0 {
        return Err(Error::InvalidHeader("channel count is zero"));
    }
    if mid_side && channels < 2 {
        return Err(Error::InvalidHeader(
            "middle/side stereo requires at least two channels",
        ));
    }
    if predictor_taps == 0 || predictor_taps as usize > MAX_TAP {
        return Err(Error::InvalidHeader("invalid predictor order"));
    }
    if down_sampling == 0 {
        return Err(Error::InvalidHeader("down-sampling ratio is zero"));
    }
    if samples_per_packet == 0 {
        return Err(Error::InvalidHeader("samples per packet is zero"));
    }

    Ok(StreamInfo {
        comment,
        total_samples,
        sample_rate,
        channels,
        lossless,
        mid_side,
        predictor_taps,
        down_sampling,
        samples_per_packet,
    })
}

/// Streaming Bonk decoder.
///
/// [`Decoder::new`] consumes the header. Then call
/// [`Decoder::read_samples`] repeatedly until it returns `0`.
pub struct Decoder<R: Read> {
    bit_in: BitReader<R>,
    info: StreamInfo,
    length_remaining: u64,
    predictor: Lattice,
    predictor_initer: Vec<Vec<i32>>,
    input_samples: Vec<i32>,
    samples_buf: Vec<i32>,
    out_buf: Vec<i16>,
    out_pos: usize,
    samples_returned: u64,
}

impl<R: Read> Decoder<R> {
    /// Parse the header of a Bonk stream.
    pub fn new(reader: R) -> Result<Self> {
        let mut bit_in = BitReader::new(reader);
        let info = read_header(&mut bit_in)?;

        let channels = usize::from(info.channels);
        let taps = usize::from(info.predictor_taps);
        let samples_per_packet = usize::from(info.samples_per_packet);

        Ok(Self {
            bit_in,
            length_remaining: info.total_samples,
            predictor: Lattice::new(taps),
            predictor_initer: vec![vec![0i32; taps]; channels],
            input_samples: vec![0i32; samples_per_packet],
            samples_buf: Vec::new(),
            out_buf: Vec::new(),
            out_pos: 0,
            samples_returned: 0,
            info,
        })
    }

    /// Header information.
    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// Current decoding progress.
    pub fn status(&self) -> DecodeStatus {
        DecodeStatus {
            total_samples: self.info.total_samples,
            samples_decoded: self.samples_returned,
            sample_rate: self.info.sample_rate,
            channels: self.info.channels,
            lossless: self.info.lossless,
        }
    }

    /// Number of samples that have not been returned yet.
    pub fn samples_remaining(&self) -> u64 {
        self.info
            .total_samples
            .saturating_sub(self.samples_returned)
    }

    fn update_history(&mut self, channel: usize, count: usize, channels: usize) {
        let taps = usize::from(self.info.predictor_taps);
        if count >= taps {
            for i in 0..taps {
                self.predictor_initer[channel][i] =
                    self.samples_buf[(count - 1 - i) * channels + channel];
            }
        } else {
            let old = self.predictor_initer[channel].clone();
            for i in 0..count {
                self.predictor_initer[channel][i] =
                    self.samples_buf[(count - 1 - i) * channels + channel];
            }
            self.predictor_initer[channel][count..taps].copy_from_slice(&old[..taps - count]);
        }
    }

    fn decode_packet(&mut self) -> Result<()> {
        let channels = usize::from(self.info.channels);
        let down_sampling = usize::from(self.info.down_sampling);
        let samples_per_packet = usize::from(self.info.samples_per_packet);
        let samples_per_channel = down_sampling * samples_per_packet;
        let total = channels * samples_per_channel;

        self.samples_buf.clear();
        self.samples_buf.resize(total, 0);

        read_list(&mut self.predictor.k, false, &mut self.bit_in)?;
        self.predictor.dequantize();

        let quant = if self.info.lossless {
            1
        } else {
            self.bit_in.read_uint(16)? as i32 * SAMPLE_FACTOR
        };

        for channel in 0..channels {
            self.predictor
                .state
                .copy_from_slice(&self.predictor_initer[channel]);
            self.predictor.init_state();

            read_list(&mut self.input_samples, true, &mut self.bit_in)?;

            let mut index = channel;
            for i in 0..samples_per_packet {
                for _ in 0..down_sampling - 1 {
                    self.samples_buf[index] = self.predictor.advance_by_error(0);
                    index += channels;
                }
                let error = self.input_samples[i].wrapping_mul(quant);
                self.samples_buf[index] = self.predictor.advance_by_error(error);
                index += channels;
            }

            self.update_history(channel, samples_per_channel, channels);
        }

        if self.info.mid_side {
            for i in (0..self.samples_buf.len()).step_by(channels) {
                self.samples_buf[i + 1] =
                    self.samples_buf[i + 1].wrapping_add(shift(self.samples_buf[i], 1));
                self.samples_buf[i] = self.samples_buf[i].wrapping_sub(self.samples_buf[i + 1]);
            }
        }

        if !self.info.lossless {
            for sample in self.samples_buf.iter_mut() {
                *sample = shift(*sample, crate::consts::SAMPLE_SHIFT);
            }
        }

        let valid = if self.length_remaining < total as u64 {
            let valid = self.length_remaining as usize;
            self.length_remaining = 0;
            valid
        } else {
            self.length_remaining -= total as u64;
            total
        };
        if valid < total {
            self.samples_buf.truncate(valid);
        }

        self.out_buf.clear();
        self.out_buf.extend(self.samples_buf.iter().map(|&sample| {
            if sample > i32::from(i16::MAX) {
                i16::MAX
            } else if sample < i32::from(i16::MIN) {
                i16::MIN
            } else {
                sample as i16
            }
        }));
        self.out_pos = 0;

        Ok(())
    }

    /// Read up to `out.len()` interleaved 16-bit samples.
    ///
    /// Returns `0` once the stream is exhausted.
    pub fn read_samples(&mut self, out: &mut [i16]) -> Result<usize> {
        let mut written = 0usize;
        while written < out.len() {
            if self.out_pos >= self.out_buf.len() {
                if self.length_remaining == 0 {
                    break;
                }
                self.decode_packet()?;
                if self.out_buf.is_empty() {
                    break;
                }
            }

            let available = self.out_buf.len() - self.out_pos;
            let take = available.min(out.len() - written);
            out[written..written + take]
                .copy_from_slice(&self.out_buf[self.out_pos..self.out_pos + take]);
            self.out_pos += take;
            written += take;
            self.samples_returned += take as u64;
        }
        Ok(written)
    }

    /// Decode the whole stream at once.
    pub fn decode_all(mut self) -> Result<(StreamInfo, Vec<i16>)> {
        let info = self.info.clone();
        let mut samples = Vec::with_capacity(info.total_samples as usize);
        let mut buffer = [0i16; 8192];
        loop {
            let count = self.read_samples(&mut buffer)?;
            if count == 0 {
                break;
            }
            samples.extend_from_slice(&buffer[..count]);
        }
        Ok((info, samples))
    }
}

/// Decode a complete Bonk stream in one call.
pub fn decode_samples<R: Read>(reader: R) -> Result<(StreamInfo, Vec<i16>)> {
    Decoder::new(reader)?.decode_all()
}
