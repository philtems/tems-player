//! Experimental Ogg encapsulation for OAC.
//!
//! OAC does not have an official Ogg mapping yet. This module deliberately
//! uses a private, versioned mapping with distinct `OacHead`/`OacTags`
//! identifiers so an Ogg file can never be mistaken for Opus. The structure
//! follows RFC 7845 closely, but the codec-specific fields are OAC's own.
//!
//! This is a file/stream container only; the OAC bitstream itself remains
//! experimental and may change.

use std::io::{Read, Seek, SeekFrom, Write};

use crate::config::EncoderConfig;
use crate::packet::{self, Format, Packet};
use crate::{Error, Result};

/// Magic of the first Ogg packet. Deliberately different from `OpusHead`.
pub const OAC_HEAD_MAGIC: [u8; 8] = *b"OacHead\0";
/// Magic of the comment header. Deliberately different from `OpusTags`.
pub const OAC_TAGS_MAGIC: [u8; 8] = *b"OacTags\0";
/// Version of this private Ogg OAC mapping.
pub const OGG_OAC_MAPPING_VERSION: u8 = 0;

/// Default Ogg logical-stream serial used by the writer.
pub const DEFAULT_SERIAL: u32 = 0x4F41_4331; // "OAC1"

/// Channel-layout identifiers stored in [`OacHead::channel_layout`].
pub mod channel_layout {
    /// One mono channel.
    pub const MONO: u8 = 0;
    /// Left/right stereo.
    pub const STEREO: u8 = 1;
    /// 5.1 surround.
    pub const SURROUND_51: u8 = 2;
    /// 7.1 surround.
    pub const SURROUND_71: u8 = 3;
    /// Native ambisonics; see `ambisonics_*` fields.
    pub const AMBISONICS: u8 = 0x80;
    /// Explicit channel map in `OacHead::extra`.
    pub const CUSTOM: u8 = 0xFF;
}

/// Ambisonics normalization identifiers.
pub mod ambisonics_normalization {
    /// SN3D (AmbiX convention).
    pub const SN3D: u8 = 0;
    /// N3D (Furse-Malham / pre-2009 convention).
    pub const N3D: u8 = 1;
    /// FuMa.
    pub const FUMA: u8 = 2;
}

/// Ambisonics channel-order identifiers.
pub mod ambisonics_channel_order {
    /// ACN (AmbiX convention).
    pub const ACN: u8 = 0;
    /// FuMa / legacy ordering.
    pub const FUMA: u8 = 1;
}

/// The OAC logical-stream header (`OacHead`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OacHead {
    /// Ogg OAC mapping version.
    pub mapping_version: u8,
    /// OAC bitstream version.
    pub bitstream_version: u16,
    /// Number of channels, 1..=256.
    pub channels: u16,
    /// Encoder look-ahead in samples at 48 kHz.
    pub pre_skip: u16,
    /// Input sample rate in Hz (informational; granules are at 48 kHz).
    pub input_sample_rate: u32,
    /// Output gain in Q7.8 dB.
    pub output_gain_q8: i16,
    /// Standard or ambisonics.
    pub format: Format,
    /// See [`channel_layout`].
    pub channel_layout: u8,
    /// Ambisonics order (0 for standard).
    pub ambisonics_order: u8,
    /// See [`ambisonics_normalization`].
    pub ambisonics_normalization: u8,
    /// See [`ambisonics_channel_order`].
    pub ambisonics_channel_order: u8,
    /// Mapping-specific extension bytes. For `channel_layout::CUSTOM`, put
    /// the `channels`-byte channel map here.
    pub extra: Vec<u8>,
}

impl OacHead {
    /// Build a header with the common defaults.
    #[must_use]
    pub fn new(channels: u16, input_sample_rate: u32, format: Format, pre_skip: u16) -> Self {
        let channel_layout = if format == Format::Ambisonics {
            channel_layout::AMBISONICS
        } else {
            match channels {
                1 => channel_layout::MONO,
                2 => channel_layout::STEREO,
                _ => channel_layout::CUSTOM,
            }
        };
        let ambisonics_order = if format == Format::Ambisonics {
            packet::ambisonics_order(channels).unwrap_or(0)
        } else {
            0
        };
        Self {
            mapping_version: OGG_OAC_MAPPING_VERSION,
            bitstream_version: 0,
            channels,
            pre_skip,
            input_sample_rate,
            output_gain_q8: 0,
            format,
            channel_layout,
            ambisonics_order,
            ambisonics_normalization: ambisonics_normalization::SN3D,
            ambisonics_channel_order: ambisonics_channel_order::ACN,
            extra: Vec::new(),
        }
    }

    /// Build a header from an encoder configuration.
    #[must_use]
    pub fn from_config(config: &EncoderConfig, pre_skip: u16) -> Self {
        Self::new(config.channels, config.sample_rate, config.format, pre_skip)
    }

    /// Serialize this header as the BOS Ogg packet.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let extra_len = u16::try_from(self.extra.len())
            .map_err(|_| Error::BadArg("OacHead extra data is too large"))?;
        let mut out = Vec::with_capacity(28 + self.extra.len());
        out.extend_from_slice(&OAC_HEAD_MAGIC);
        out.push(self.mapping_version);
        out.extend_from_slice(&self.bitstream_version.to_le_bytes());
        out.extend_from_slice(&self.channels.to_le_bytes());
        out.extend_from_slice(&self.pre_skip.to_le_bytes());
        out.extend_from_slice(&self.input_sample_rate.to_le_bytes());
        out.extend_from_slice(&self.output_gain_q8.to_le_bytes());
        out.push(match self.format {
            Format::Standard => 0,
            Format::Ambisonics => 1,
        });
        out.push(self.channel_layout);
        out.push(self.ambisonics_order);
        out.push(self.ambisonics_normalization);
        out.push(self.ambisonics_channel_order);
        out.extend_from_slice(&extra_len.to_le_bytes());
        out.extend_from_slice(&self.extra);
        Ok(out)
    }

    /// Parse and validate an `OacHead` packet.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 28 || data[..8] != OAC_HEAD_MAGIC {
            return Err(Error::Ogg("missing OacHead magic".into()));
        }
        let mut p = 8;
        let mapping_version = data[p];
        p += 1;
        let bitstream_version = u16::from_le_bytes([data[p], data[p + 1]]);
        p += 2;
        let channels = u16::from_le_bytes([data[p], data[p + 1]]);
        p += 2;
        let pre_skip = u16::from_le_bytes([data[p], data[p + 1]]);
        p += 2;
        let input_sample_rate =
            u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
        p += 4;
        let output_gain_q8 = i16::from_le_bytes([data[p], data[p + 1]]);
        p += 2;
        let format = match data[p] {
            0 => Format::Standard,
            1 => Format::Ambisonics,
            other => return Err(Error::Ogg(format!("unknown OacHead format {other}"))),
        };
        p += 1;
        let channel_layout = data[p];
        p += 1;
        let ambisonics_order = data[p];
        p += 1;
        let ambisonics_normalization = data[p];
        p += 1;
        let ambisonics_channel_order = data[p];
        p += 1;
        let extra_len = usize::from(u16::from_le_bytes([data[p], data[p + 1]]));
        p += 2;
        if data.len() < p + extra_len {
            return Err(Error::Ogg("truncated OacHead extra data".into()));
        }
        let head = Self {
            mapping_version,
            bitstream_version,
            channels,
            pre_skip,
            input_sample_rate,
            output_gain_q8,
            format,
            channel_layout,
            ambisonics_order,
            ambisonics_normalization,
            ambisonics_channel_order,
            extra: data[p..p + extra_len].to_vec(),
        };
        head.validate()?;
        Ok(head)
    }

    /// Validate the header fields.
    pub fn validate(&self) -> Result<()> {
        if self.mapping_version != OGG_OAC_MAPPING_VERSION {
            return Err(Error::Ogg(format!(
                "unsupported Ogg OAC mapping version {}",
                self.mapping_version
            )));
        }
        if self.channels == 0 || self.channels > packet::MAX_CHANNELS as u16 {
            return Err(Error::Ogg("invalid channel count".into()));
        }
        if self.input_sample_rate == 0 {
            return Err(Error::Ogg("invalid input sample rate".into()));
        }
        if self.format == Format::Ambisonics {
            let order = packet::ambisonics_order(self.channels)
                .ok_or_else(|| Error::Ogg("ambisonics needs (order+1)^2 channels".into()))?;
            if order != self.ambisonics_order {
                return Err(Error::Ogg(
                    "ambisonics order does not match channel count".into(),
                ));
            }
        }
        Ok(())
    }
}

/// OAC comment header (`OacTags`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OacTags {
    /// Free-form vendor string.
    pub vendor: String,
    /// Comment strings, conventionally `KEY=value`.
    pub comments: Vec<String>,
}

impl OacTags {
    /// Create a comment header with a vendor string.
    #[must_use]
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            comments: Vec::new(),
        }
    }

    /// Add a comment.
    pub fn push(&mut self, comment: impl Into<String>) {
        self.comments.push(comment.into());
    }

    /// Serialize this comment header.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let vendor = self.vendor.as_bytes();
        let vendor_len =
            u32::try_from(vendor.len()).map_err(|_| Error::BadArg("vendor string too long"))?;
        let count = u32::try_from(self.comments.len())
            .map_err(|_| Error::BadArg("too many OacTags comments"))?;
        let mut size = 8 + 1 + 4 + vendor.len() + 4;
        for c in &self.comments {
            size += 4 + c.len();
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&OAC_TAGS_MAGIC);
        out.push(0); // version
        out.extend_from_slice(&vendor_len.to_le_bytes());
        out.extend_from_slice(vendor);
        out.extend_from_slice(&count.to_le_bytes());
        for c in &self.comments {
            let len = u32::try_from(c.len()).map_err(|_| Error::BadArg("comment too long"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(c.as_bytes());
        }
        Ok(out)
    }

    /// Parse an `OacTags` packet.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 13 || data[..8] != OAC_TAGS_MAGIC {
            return Err(Error::Ogg("missing OacTags magic".into()));
        }
        let version = data[8];
        if version != 0 {
            return Err(Error::Ogg(format!("unsupported OacTags version {version}")));
        }
        let mut p = 9;
        let vendor_len = read_u32(data, &mut p)? as usize;
        let vendor = read_string(data, &mut p, vendor_len)?;
        let count = read_u32(data, &mut p)? as usize;
        if count > data.len().saturating_sub(p) / 4 {
            return Err(Error::Ogg("invalid OacTags comment count".into()));
        }
        let mut comments = Vec::with_capacity(count);
        for _ in 0..count {
            let len = read_u32(data, &mut p)? as usize;
            comments.push(read_string(data, &mut p, len)?);
        }
        Ok(Self { vendor, comments })
    }
}

/// Writer status snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OggWriteStatus {
    /// Audio packets accepted so far.
    pub packets_written: u64,
    /// Samples per channel written so far, in 48 kHz units.
    pub samples_written: u64,
    /// Expected total duration in 48 kHz samples, if declared.
    pub duration_samples: Option<u64>,
    /// Bytes written to the underlying writer.
    pub bytes_written: u64,
    /// `true` after [`OggWriter::finish`].
    pub finished: bool,
}

impl OggWriteStatus {
    /// Overall progress in `[0, 1]`, or `None` if the duration is unknown.
    #[must_use]
    pub fn fraction(&self) -> Option<f32> {
        self.duration_samples.map(|total| {
            if total == 0 {
                1.0
            } else {
                (self.samples_written as f32 / total as f32).clamp(0.0, 1.0)
            }
        })
    }
}

/// Reader status snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OggReadStatus {
    /// Audio packets read so far.
    pub packets_read: u64,
    /// Samples per channel read so far, in 48 kHz units.
    pub samples_read: u64,
    /// Total track duration in 48 kHz samples.
    pub duration_samples: u64,
    /// Current byte position in the Ogg stream.
    pub byte_position: u64,
    /// `true` after the end of the logical stream.
    pub finished: bool,
}

impl OggReadStatus {
    /// Overall progress in `[0, 1]`.
    #[must_use]
    pub fn fraction(&self) -> f32 {
        if self.duration_samples == 0 {
            1.0
        } else {
            (self.samples_read as f32 / self.duration_samples as f32).clamp(0.0, 1.0)
        }
    }
}

/// A packet read from an Ogg OAC stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OggPacket {
    /// Raw OAC packet.
    pub data: Vec<u8>,
    /// Absolute granule position of the page containing the packet.
    pub granule: u64,
    /// Packet duration in 48 kHz samples.
    pub samples: u64,
}

/// Ogg OAC writer.
pub struct OggWriter<W: Write> {
    inner: ogg::PacketWriter<'static, CountingWriter<W>>,
    head: OacHead,
    tags: OacTags,
    serial: u32,
    pending: Option<Pending>,
    page_packets: usize,
    samples_written: u64,
    packets_written: u64,
    status: OggWriteStatus,
}

struct Pending {
    data: Vec<u8>,
    granule: u64,
}

impl<W: Write> core::fmt::Debug for OggWriter<W> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OggWriter")
            .field("head", &self.head)
            .field("tags", &self.tags)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

struct CountingWriter<W> {
    inner: W,
    bytes: u64,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> OggWriter<W> {
    /// Create a writer. The first two pages are `OacHead` and `OacTags`.
    pub fn new(writer: W, head: OacHead, tags: OacTags) -> Result<Self> {
        Self::with_serial(writer, head, tags, DEFAULT_SERIAL)
    }

    /// Create a writer with an explicit Ogg logical-stream serial.
    pub fn with_serial(writer: W, head: OacHead, tags: OacTags, serial: u32) -> Result<Self> {
        head.validate()?;
        let mut inner = ogg::PacketWriter::new(CountingWriter {
            inner: writer,
            bytes: 0,
        });
        inner.write_packet(
            head.to_bytes()?,
            serial,
            ogg::PacketWriteEndInfo::EndPage,
            0,
        )?;
        inner.write_packet(
            tags.to_bytes()?,
            serial,
            ogg::PacketWriteEndInfo::EndPage,
            0,
        )?;
        let status = OggWriteStatus {
            packets_written: 0,
            samples_written: 0,
            duration_samples: None,
            bytes_written: inner.inner().bytes,
            finished: false,
        };
        Ok(Self {
            inner,
            head,
            tags,
            serial,
            pending: None,
            page_packets: 0,
            samples_written: 0,
            packets_written: 0,
            status,
        })
    }

    /// Header written by this writer.
    #[must_use]
    pub const fn head(&self) -> &OacHead {
        &self.head
    }

    /// Comment header written by this writer.
    #[must_use]
    pub const fn tags(&self) -> &OacTags {
        &self.tags
    }

    /// Declare the total input length in samples per channel, enabling
    /// percentage progress and a known duration.
    pub fn set_total_samples(&mut self, total_samples: u64) -> Result<()> {
        let rate = u64::from(self.head.input_sample_rate);
        let total_48k = total_samples
            .checked_mul(48_000)
            .ok_or(Error::BadArg("total sample count overflow"))?
            / rate;
        self.status.duration_samples = Some(total_48k);
        Ok(())
    }

    /// Current writer status.
    #[must_use]
    pub const fn status(&self) -> OggWriteStatus {
        self.status
    }

    /// Write one OAC packet and report progress after accepting it.
    pub fn write_packet(&mut self, packet: &[u8]) -> Result<()> {
        self.write_packet_impl(packet, None)
    }

    /// Write one OAC packet and invoke `progress` with the new status.
    pub fn write_packet_with_progress(
        &mut self,
        packet: &[u8],
        progress: &mut dyn FnMut(OggWriteStatus),
    ) -> Result<()> {
        self.write_packet_impl(packet, Some(progress))
    }

    fn write_packet_impl(
        &mut self,
        packet: &[u8],
        progress: Option<&mut dyn FnMut(OggWriteStatus)>,
    ) -> Result<()> {
        if self.status.finished {
            return Err(Error::Ogg("writer is already finished".into()));
        }
        let parsed = Packet::parse(packet)?;
        if parsed.toc.channels != self.head.channels || parsed.toc.format != self.head.format {
            return Err(Error::Ogg(
                "packet configuration does not match OacHead".into(),
            ));
        }
        let rate = u64::from(self.head.input_sample_rate);
        let samples_in = parsed.toc.samples_per_packet(rate as u32) as u64;
        let scaled = samples_in
            .checked_mul(48_000)
            .ok_or(Error::BadArg("packet duration overflow"))?;
        if scaled % rate != 0 {
            return Err(Error::BadArg(
                "packet duration is not representable at 48 kHz granules",
            ));
        }
        let samples_48k = scaled / rate;
        let granule = u64::from(self.head.pre_skip) + self.samples_written + samples_48k;

        if let Some(pending) = self.pending.take() {
            self.emit(pending, false)?;
        }
        self.pending = Some(Pending {
            data: packet.to_vec(),
            granule,
        });
        self.samples_written += samples_48k;
        self.packets_written += 1;
        self.status.packets_written = self.packets_written;
        self.status.samples_written = self.samples_written;
        self.status.bytes_written = self.inner.inner().bytes;
        if let Some(progress) = progress {
            progress(self.status);
        }
        Ok(())
    }

    fn emit(&mut self, pending: Pending, end_stream: bool) -> Result<()> {
        let end_page = !end_stream && self.page_packets + 1 >= 20;
        let info = if end_stream {
            ogg::PacketWriteEndInfo::EndStream
        } else if end_page {
            ogg::PacketWriteEndInfo::EndPage
        } else {
            ogg::PacketWriteEndInfo::NormalPacket
        };
        self.inner
            .write_packet(pending.data, self.serial, info, pending.granule)?;
        self.page_packets += 1;
        if end_page {
            self.page_packets = 0;
        }
        self.status.bytes_written = self.inner.inner().bytes;
        Ok(())
    }

    /// Flush the final packet and mark the Ogg stream EOS.
    pub fn finish(&mut self) -> Result<()> {
        self.finish_impl(None)
    }

    /// Flush the final packet and report the terminal status.
    pub fn finish_with_progress(&mut self, progress: &mut dyn FnMut(OggWriteStatus)) -> Result<()> {
        self.finish_impl(Some(progress))
    }

    fn finish_impl(&mut self, progress: Option<&mut dyn FnMut(OggWriteStatus)>) -> Result<()> {
        if self.status.finished {
            return Ok(());
        }
        if let Some(pending) = self.pending.take() {
            self.emit(pending, true)?;
        } else {
            let granule = u64::from(self.head.pre_skip) + self.samples_written;
            self.inner.write_packet(
                Vec::new(),
                self.serial,
                ogg::PacketWriteEndInfo::EndStream,
                granule,
            )?;
            self.status.bytes_written = self.inner.inner().bytes;
        }
        self.status.finished = true;
        if let Some(progress) = progress {
            progress(self.status);
        }
        Ok(())
    }

    /// Consume the writer and return the underlying sink.
    ///
    /// Call [`OggWriter::finish`] first; an unfinished stream has no EOS page.
    #[must_use]
    pub fn into_inner(self) -> W {
        self.inner.into_inner().inner
    }
}

/// Ogg OAC reader.
impl<T: Read + Seek> core::fmt::Debug for OggReader<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OggReader")
            .field("head", &self.head)
            .field("tags", &self.tags)
            .field("duration_samples", &self.duration_samples)
            .finish_non_exhaustive()
    }
}

pub struct OggReader<T: Read + Seek> {
    inner: ogg::PacketReader<T>,
    head: OacHead,
    tags: OacTags,
    serial: u32,
    duration_samples: u64,
    samples_read: u64,
    packets_read: u64,
    byte_position: u64,
    finished: bool,
}

impl<T: Read + Seek> OggReader<T> {
    /// Open an Ogg OAC stream and read its two headers. The stream is scanned
    /// once to determine the track duration from the final granule position.
    pub fn new(reader: T) -> Result<Self> {
        let mut probe = ogg::PacketReader::new(reader);
        let first = probe.read_packet_expected()?;
        let head = OacHead::parse(&first.data)?;
        let serial = first.stream_serial();
        let tags_packet = probe.read_packet_expected()?;
        let tags = OacTags::parse(&tags_packet.data)?;

        let mut inner_reader = probe.into_inner();
        let last_granule = scan_last_granule(&mut inner_reader, serial)?;
        inner_reader.seek(SeekFrom::Start(0))?;
        let mut inner = ogg::PacketReader::new(inner_reader);
        // Skip the two header packets again.
        let _ = inner.read_packet_expected()?;
        let _ = inner.read_packet_expected()?;

        Ok(Self {
            inner,
            duration_samples: last_granule.saturating_sub(u64::from(head.pre_skip)),
            head,
            tags,
            serial,
            samples_read: 0,
            packets_read: 0,
            byte_position: 0,
            finished: false,
        })
    }

    /// Header of this stream.
    #[must_use]
    pub const fn head(&self) -> &OacHead {
        &self.head
    }

    /// Comment header of this stream.
    #[must_use]
    pub const fn tags(&self) -> &OacTags {
        &self.tags
    }

    /// Ogg logical-stream serial.
    #[must_use]
    pub const fn serial(&self) -> u32 {
        self.serial
    }

    /// Track duration in 48 kHz samples (after `pre_skip`).
    #[must_use]
    pub const fn duration_samples(&self) -> u64 {
        self.duration_samples
    }

    /// Track duration in seconds.
    #[must_use]
    pub fn duration_seconds(&self) -> f64 {
        self.duration_samples as f64 / 48_000.0
    }

    /// Current reader status.
    #[must_use]
    pub const fn status(&self) -> OggReadStatus {
        OggReadStatus {
            packets_read: self.packets_read,
            samples_read: self.samples_read,
            duration_samples: self.duration_samples,
            byte_position: self.byte_position,
            finished: self.finished,
        }
    }

    /// Read the next OAC packet, or `None` at the end of the stream.
    pub fn read_packet(&mut self) -> Result<Option<OggPacket>> {
        let Some(p) = self.inner.read_packet()? else {
            self.finished = true;
            return Ok(None);
        };
        if p.last_in_stream() {
            self.finished = true;
        }
        let parsed = Packet::parse(&p.data)?;
        if parsed.toc.channels != self.head.channels || parsed.toc.format != self.head.format {
            return Err(Error::Ogg(
                "packet configuration does not match OacHead".into(),
            ));
        }
        let rate = u64::from(self.head.input_sample_rate);
        let samples_in = parsed.toc.samples_per_packet(rate as u32) as u64;
        let scaled = samples_in
            .checked_mul(48_000)
            .ok_or(Error::BadArg("packet duration overflow"))?;
        if scaled % rate != 0 {
            return Err(Error::Ogg(
                "packet duration is not representable at 48 kHz granules".into(),
            ));
        }
        let samples = scaled / rate;
        self.samples_read += samples;
        self.packets_read += 1;
        self.byte_position = self.inner.get_mut().stream_position().unwrap_or(0);
        let granule = p.absgp_page();
        Ok(Some(OggPacket {
            data: p.data,
            granule,
            samples,
        }))
    }

    /// Read and decode the next packet into interleaved `f32` PCM.
    pub fn read_audio_packet(
        &mut self,
        decoder: &mut crate::Decoder,
        output: &mut [f32],
    ) -> Result<Option<usize>> {
        let Some(packet) = self.read_packet()? else {
            return Ok(None);
        };
        Ok(Some(decoder.decode_packet(&packet.data, output)?))
    }

    /// Seek approximately to a 48 kHz sample position (after `pre_skip`).
    pub fn seek_to_samples(&mut self, samples: u64) -> Result<()> {
        let target = u64::from(self.head.pre_skip) + samples;
        if !self.inner.seek_absgp(Some(self.serial), target)? {
            return Err(Error::Ogg("seek target is past the end of stream".into()));
        }
        self.samples_read = samples.min(self.duration_samples);
        self.packets_read = 0;
        self.finished = false;
        Ok(())
    }

    /// Consume the reader and return the underlying source.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.inner.into_inner()
    }
}

fn read_u32(data: &[u8], p: &mut usize) -> Result<u32> {
    let end = p
        .checked_add(4)
        .ok_or_else(|| Error::Ogg("OacTags length overflow".into()))?;
    let bytes = data
        .get(*p..end)
        .ok_or_else(|| Error::Ogg("truncated OacTags".into()))?;
    *p = end;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_string(data: &[u8], p: &mut usize, len: usize) -> Result<String> {
    let end = p
        .checked_add(len)
        .ok_or_else(|| Error::Ogg("OacTags length overflow".into()))?;
    let bytes = data
        .get(*p..end)
        .ok_or_else(|| Error::Ogg("truncated OacTags".into()))?;
    *p = end;
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Ogg("non-UTF-8 OacTags".into()))
}

fn scan_last_granule<T: Read + Seek>(reader: &mut T, serial: u32) -> Result<u64> {
    let saved = reader.stream_position()?;
    reader.seek(SeekFrom::Start(0))?;
    let mut last = None;
    let mut saw_stream = false;
    loop {
        let mut header = [0u8; 27];
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        if &header[..4] != b"OggS" {
            reader.seek(SeekFrom::Start(saved))?;
            return Err(Error::Ogg("invalid Ogg capture pattern".into()));
        }
        let page_serial = u32::from_le_bytes([header[14], header[15], header[16], header[17]]);
        let granule = u64::from_le_bytes([
            header[6], header[7], header[8], header[9], header[10], header[11], header[12],
            header[13],
        ]);
        let flags = header[5];
        let segments = usize::from(header[26]);
        let mut lacing = vec![0u8; segments];
        reader.read_exact(&mut lacing)?;
        let body_len: u64 = lacing.iter().map(|&v| u64::from(v)).sum();
        if page_serial == serial {
            saw_stream = true;
            if granule != u64::MAX {
                last = Some(granule);
            }
            if flags & 0x04 != 0 {
                break;
            }
        }
        reader.seek(SeekFrom::Current(body_len as i64))?;
    }
    reader.seek(SeekFrom::Start(saved))?;
    if !saw_stream {
        return Err(Error::Ogg("no matching logical stream".into()));
    }
    last.ok_or_else(|| Error::Ogg("Ogg stream has no granule position".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_roundtrip_is_not_opus() {
        let head = OacHead::new(4, 48_000, Format::Ambisonics, 120);
        let bytes = head.to_bytes().unwrap();
        assert_ne!(&bytes[..8], b"OpusHead");
        assert_eq!(&bytes[..8], b"OacHead\0");
        assert_eq!(OacHead::parse(&bytes).unwrap(), head);
    }

    #[test]
    fn tags_roundtrip() {
        let mut tags = OacTags::new("oac-rs");
        tags.push("OAC_FORMAT=ambisonics");
        let bytes = tags.to_bytes().unwrap();
        assert_eq!(&bytes[..8], b"OacTags\0");
        assert_eq!(OacTags::parse(&bytes).unwrap(), tags);
    }
}
