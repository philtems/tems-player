//! High-level helpers that combine the codec with the Ogg container.

use std::io::{Read, Write};

use crate::comments::VorbisComments;
use crate::config::{DecoderConfig, EncoderConfig};
use crate::decoder::Decoder;
use crate::encoder::Encoder;
use crate::error::{Error, Result};
use crate::header::CeltHeader;
use crate::ogg::{OggMuxer, OggReader};
use crate::status::{DecodeProgress, DecodeStatus, EncodeProgress, EncodeStatus};

/// Default vendor string written into Ogg comment packets.
pub const DEFAULT_VENDOR: &str = concat!("celt-rs ", env!("CARGO_PKG_VERSION"));

/// Streaming Ogg/CELT encoder.
///
/// The constructor immediately writes the CELT identification header and the
/// comment packet.  PCM may then be appended in arbitrary chunk sizes; full
/// frames are encoded as soon as they are available and the final partial
/// frame is zero-padded by [`finish`](Self::finish).
pub struct OggEncoder<W: Write> {
    muxer: OggMuxer<W>,
    encoder: Encoder,
    /// Buffered input samples that do not yet form a complete frame.
    pending: Vec<i16>,
    /// Index of the first unconsumed sample in `pending`.
    pending_start: usize,
    /// Reusable staging buffer for one interleaved frame.
    frame_buf: Vec<i16>,
    /// Reusable output buffer for one compressed packet.
    packet_buf: Vec<u8>,
    total_samples: Option<u64>,
    progress_callback: Option<Box<dyn FnMut(&EncodeProgress)>>,
}

impl<W: Write> OggEncoder<W> {
    /// Creates an Ogg encoder with a deterministic serial number derived from
    /// `serial_seed`.
    pub fn with_serial(
        writer: W,
        config: EncoderConfig,
        serial_seed: u64,
    ) -> Result<Self> {
        Self::with_comments(writer, config, serial_seed, VorbisComments::new(DEFAULT_VENDOR))
    }

    /// Creates an Ogg encoder with custom comment metadata.
    pub fn with_comments(
        writer: W,
        config: EncoderConfig,
        serial_seed: u64,
        comments: VorbisComments,
    ) -> Result<Self> {
        let frame_samples = config.samples_per_frame();
        let encoder = Encoder::new(config)?;
        let packet_buf = vec![0u8; encoder.max_packet_bytes()];
        let info = encoder.mode_info();
        let mut muxer = OggMuxer::with_seed(writer, serial_seed);
        let header = CeltHeader::new(
            info.sample_rate,
            encoder.config().channels,
            encoder.config().frame_size,
            info.overlap,
        );
        muxer.write_packet(&header.to_bytes(), 0)?;
        muxer.flush()?;
        muxer.write_packet(&comments.to_bytes(), 0)?;
        muxer.flush()?;
        Ok(Self {
            muxer,
            encoder,
            pending: Vec::with_capacity(frame_samples),
            pending_start: 0,
            frame_buf: vec![0; frame_samples],
            packet_buf,
            total_samples: None,
            progress_callback: None,
        })
    }

    /// Creates an Ogg encoder using the current time as serial seed.
    pub fn new(writer: W, config: EncoderConfig) -> Result<Self> {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xC3E1_7A11);
        Self::with_serial(writer, config, seed)
    }

    /// Returns the stream serial number.
    pub fn serial(&self) -> u32 {
        self.muxer.serial()
    }

    /// Returns the encoder statistics.
    pub fn status(&self) -> &EncodeStatus {
        self.encoder.status()
    }

    /// Returns a progress snapshot.
    pub fn progress(&self) -> EncodeProgress {
        EncodeProgress::new(self.encoder.status().clone(), self.total_samples)
    }

    /// Sets the total number of input samples (per channel), for progress
    /// reporting.
    pub fn set_total_samples(&mut self, total: Option<u64>) {
        self.total_samples = total;
        self.encoder.set_total_samples(total);
    }

    /// Installs a callback invoked after every encoded frame.
    pub fn set_progress_callback(
        &mut self,
        callback: impl FnMut(&EncodeProgress) + 'static,
    ) {
        self.progress_callback = Some(Box::new(callback));
    }

    /// Appends interleaved signed 16-bit PCM to the stream.
    ///
    /// The slice may have any length; incomplete frames are buffered until
    /// enough samples are available.  Its length must be a multiple of the
    /// channel count.
    pub fn write_pcm(&mut self, pcm: &[i16]) -> Result<()> {
        let channels = self.encoder.config().channels as usize;
        if pcm.len() % channels != 0 {
            return Err(Error::BadFrameLength {
                expected: self.encoder.config().frame_size,
                actual: pcm.len() / channels.max(1),
            });
        }
        self.pending.extend_from_slice(pcm);
        let frame_samples = self.encoder.config().samples_per_frame();
        let frame_size = self.encoder.config().frame_size;
        while self.pending.len() - self.pending_start >= frame_samples {
            self.frame_buf.copy_from_slice(
                &self.pending[self.pending_start..self.pending_start + frame_samples],
            );
            self.pending_start += frame_samples;
            let frame = std::mem::take(&mut self.frame_buf);
            let result = self.encode_and_write(&frame, frame_size);
            self.frame_buf = frame;
            result?;
        }
        self.compact_pending();
        Ok(())
    }

    /// Appends interleaved floating-point PCM (range `[-1.0, 1.0]`).
    pub fn write_pcm_float(&mut self, pcm: &[f32]) -> Result<()> {
        let frame_samples = self.encoder.config().samples_per_frame();
        let mut scratch = Vec::with_capacity(frame_samples);
        // Convert whole frames at a time, then hand them to `write_pcm`.
        for chunk in pcm.chunks(frame_samples) {
            scratch.clear();
            scratch.extend(chunk.iter().map(|&sample| {
                (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
            }));
            self.write_pcm(&scratch)?;
        }
        Ok(())
    }

    /// Drops already-consumed samples from the pending buffer without
    /// shifting the buffer on every encoded frame.
    fn compact_pending(&mut self) {
        if self.pending_start == self.pending.len() {
            self.pending.clear();
            self.pending_start = 0;
        } else if self.pending_start > 0
            && (self.pending_start >= 4096 || self.pending_start * 2 >= self.pending.len())
        {
            self.pending.drain(..self.pending_start);
            self.pending_start = 0;
        }
    }

    /// Flushes the stream and returns the underlying writer.
    pub fn finish(self) -> Result<W> {
        Ok(self.finish_with_status()?.0)
    }

    /// Flushes the stream and returns the underlying writer together with the
    /// final encoder statistics.
    pub fn finish_with_status(mut self) -> Result<(W, EncodeStatus)> {
        if self.pending_start < self.pending.len() {
            let channels = self.encoder.config().channels as usize;
            let available = self.pending.len() - self.pending_start;
            let valid_samples = available / channels;
            self.frame_buf[..available]
                .copy_from_slice(&self.pending[self.pending_start..]);
            self.frame_buf[available..].fill(0);
            self.pending.clear();
            self.pending_start = 0;
            let frame = std::mem::take(&mut self.frame_buf);
            let result = self.encode_and_write(&frame, valid_samples);
            self.frame_buf = frame;
            result?;
        }
        self.muxer.finish()?;
        let status = self.encoder.status().clone();
        self.encoder.set_total_samples(self.total_samples);
        let writer = self.muxer.into_inner()?;
        Ok((writer, status))
    }

    fn encode_and_write(&mut self, frame: &[i16], valid_samples: usize) -> Result<()> {
        // Encode into the reusable packet buffer and copy it straight into the
        // muxer, avoiding a temporary allocation for every frame.
        let len = self.encoder.encode_frame_partial_into(
            frame,
            valid_samples,
            &mut self.packet_buf,
        )?;
        let granule = self.encoder.status().samples_encoded;
        self.muxer
            .write_packet(&self.packet_buf[..len], granule)?;
        if let Some(callback) = self.progress_callback.as_mut() {
            let progress =
                EncodeProgress::new(self.encoder.status().clone(), self.total_samples);
            callback(&progress);
        }
        Ok(())
    }
}

/// Encodes a complete interleaved PCM buffer to an Ogg/CELT stream.
///
/// Returns the encoder statistics on success.
pub fn encode_ogg<W: Write>(
    config: EncoderConfig,
    pcm: &[i16],
    writer: W,
) -> Result<EncodeStatus> {
    encode_ogg_with_progress(config, pcm, writer, |_| {})
}

/// Encodes a complete PCM buffer and reports progress after every frame.
pub fn encode_ogg_with_progress<W: Write, F: FnMut(&EncodeProgress)>(
    config: EncoderConfig,
    pcm: &[i16],
    writer: W,
    mut progress: F,
) -> Result<EncodeStatus> {
    let channels = config.channels as usize;
    if pcm.len() % channels != 0 {
        return Err(Error::BadFrameLength {
            expected: config.frame_size,
            actual: pcm.len() / channels.max(1),
        });
    }
    let total_samples = (pcm.len() / channels) as u64;
    let frame_samples = config.samples_per_frame();
    let mut encoder = OggEncoder::new(writer, config)?;
    encoder.set_total_samples(Some(total_samples));

    // Feed whole frames one at a time so that progress can be reported after
    // each encoded packet.  A trailing partial frame is buffered by
    // `write_pcm` and encoded by `finish`.
    let mut offset = 0usize;
    while offset + frame_samples <= pcm.len() {
        encoder.write_pcm(&pcm[offset..offset + frame_samples])?;
        progress(&EncodeProgress::new(
            encoder.status().clone(),
            Some(total_samples),
        ));
        offset += frame_samples;
    }
    if offset < pcm.len() {
        encoder.write_pcm(&pcm[offset..])?;
    }
    let (_, status) = encoder.finish_with_status()?;
    progress(&EncodeProgress::new(status.clone(), Some(total_samples)));
    Ok(status)
}

/// Result of decoding an Ogg/CELT stream.
#[derive(Debug, Clone)]
pub struct DecodedOgg {
    /// Parsed CELT identification header.
    pub header: CeltHeader,
    /// Comment metadata, when present.
    pub comments: VorbisComments,
    /// Decoded interleaved signed 16-bit PCM.  The codec lookahead has already
    /// been removed and the end has been trimmed to the final granule
    /// position.
    pub samples: Vec<i16>,
    /// Decoder statistics.
    pub status: DecodeStatus,
    /// Final granule position reported by the container, when available.
    pub final_granule: Option<u64>,
}

impl DecodedOgg {
    /// Sampling rate of the decoded stream.
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }

    /// Number of channels.
    pub fn channels(&self) -> u16 {
        self.header.channels
    }

    /// Number of samples per channel.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.header.channels.max(1) as usize
    }

    /// Decoded audio duration in seconds.
    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.header.sample_rate as f64
    }
}

/// Decodes a complete Ogg/CELT stream from a reader.
pub fn decode_ogg<R: Read>(reader: R) -> Result<DecodedOgg> {
    decode_ogg_with_progress(reader, |_| {})
}

/// Decodes a complete Ogg/CELT stream and reports progress per packet.
pub fn decode_ogg_with_progress<R: Read, F: FnMut(&DecodeProgress)>(
    reader: R,
    mut progress: F,
) -> Result<DecodedOgg> {
    let mut ogg = OggReader::new(reader);
    let mut header: Option<CeltHeader> = None;
    let mut comments: Option<VorbisComments> = None;
    let mut decoder: Option<Decoder> = None;
    let mut celt_serial: Option<u32> = None;
    let mut extra_headers_left = 0u32;
    let mut samples: Vec<i16> = Vec::new();
    let mut audio_frame: Vec<i16> = Vec::new();
    let mut final_granule: Option<u64> = None;

    while let Some(packet) = ogg.next_packet()? {
        match celt_serial {
            None => {
                if CeltHeader::is_celt_packet(&packet.data) {
                    let parsed = CeltHeader::from_bytes(&packet.data)?;
                    let config = DecoderConfig::new(
                        parsed.sample_rate,
                        parsed.channels,
                        parsed.frame_size,
                    );
                    let dec = Decoder::new(config)?;
                    audio_frame.resize(
                        dec.config().frame_size * dec.config().channels as usize,
                        0,
                    );
                    extra_headers_left = parsed.extra_headers;
                    celt_serial = Some(packet.serial);
                    header = Some(parsed);
                    decoder = Some(dec);
                }
                // Ignore skeleton or unrelated streams until CELT is found.
            }
            Some(serial) => {
                if packet.serial != serial {
                    continue;
                }
                if let Some(granule) = packet.granule {
                    final_granule = Some(granule);
                }
                if comments.is_none() {
                    comments = Some(
                        VorbisComments::from_bytes(&packet.data)
                            .unwrap_or_else(|_| VorbisComments::new(DEFAULT_VENDOR)),
                    );
                    continue;
                }
                if extra_headers_left > 0 {
                    extra_headers_left -= 1;
                    continue;
                }
                let dec = decoder.as_mut().expect("decoder initialized with header");
                if packet.data.is_empty() {
                    dec.decode_lost(&mut audio_frame)?;
                } else {
                    dec.decode(&packet.data, &mut audio_frame)?;
                }
                samples.extend_from_slice(&audio_frame);
                let status = dec.status().clone();
                progress(&DecodeProgress::new(status, None));
            }
        }
    }

    let header = header.ok_or(Error::NotCelt)?;
    let decoder = decoder.ok_or(Error::NotCelt)?;
    let comments = comments.unwrap_or_else(|| VorbisComments::new(DEFAULT_VENDOR));
    let channels = header.channels as usize;
    let lookahead = decoder.lookahead();

    // The reference decoder discards the codec delay at the start of the
    // stream.  Do the same so that the returned PCM starts at the first real
    // input sample.
    if lookahead > 0 && samples.len() >= lookahead * channels {
        samples.drain(..lookahead * channels);
    }
    // Trim the zero padding of the last frame using the final granule.  The
    // granule counts input samples from the beginning of the stream, so once
    // the codec lookahead has been removed it is also the number of real
    // samples to keep.
    if let Some(granule) = final_granule {
        if granule > 0 {
            let wanted = granule as usize * channels;
            if samples.len() > wanted {
                samples.truncate(wanted);
            }
        }
    }

    let mut status = decoder.status().clone();
    status.samples_decoded = (samples.len() / channels.max(1)) as u64;

    Ok(DecodedOgg {
        header,
        comments,
        samples,
        status,
        final_granule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbitrary_chunk_sizes() {
        let config = EncoderConfig {
            channels: 1,
            frame_size: 480,
            ..EncoderConfig::default()
        };
        let pcm: Vec<i16> = (0..5_000)
            .map(|i| ((i as f32 * 0.13).sin() * 8_000.0) as i16)
            .collect();
        let mut writer = Vec::new();
        let mut encoder = OggEncoder::new(&mut writer, config).unwrap();
        // Deliberately choose a chunk size that is neither a frame size nor a
        // multiple of the channel count layout.
        for chunk in pcm.chunks(137) {
            encoder.write_pcm(chunk).unwrap();
        }
        encoder.finish().unwrap();
        let decoded = decode_ogg(std::io::Cursor::new(writer)).unwrap();
        assert_eq!(decoded.frames(), pcm.len());
        assert_eq!(decoded.channels(), 1);
    }

    #[test]
    fn ogg_roundtrip() {
        let config = EncoderConfig {
            channels: 1,
            frame_size: 480,
            ..EncoderConfig::default()
        };
        let mut pcm = Vec::new();
        for i in 0..9_600i32 {
            let sample = ((i as f32 * 0.1).sin() * 10_000.0) as i16;
            pcm.push(sample);
        }
        let mut encoded = Vec::new();
        let status = encode_ogg(config.clone(), &pcm, &mut encoded).unwrap();
        assert_eq!(status.samples_encoded, 9_600);
        let decoded = decode_ogg(std::io::Cursor::new(encoded)).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.frames(), 9_600 - decoded.header.overlap);
        assert!(!decoded.samples.is_empty());
    }
}
