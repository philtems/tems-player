//! OAC packet framing: the ToC bytes, frame-length coding, padding and
//! multi-frame packet layout.
//!
//! This module is a direct, safe-Rust transcription of the framing code in
//! `src/oac.c` (`oaci_write_toc`, `oaci_packet_parse_toc`,
//! `oaci_packet_parse_impl`, `oaci_encode_size`, `oaci_parse_size`). It does
//! not touch the codec payload: a frame is an opaque byte slice.

use core::fmt;

use crate::{Error, Result};

/// Maximum size, in bytes, of one OAC frame (see `OAC_SIZE_MAX`).
pub const MAX_FRAME_SIZE: usize = 2_105_535;

/// Maximum number of frames in one OAC packet (see
/// `OAC_MAX_FRAMES_PER_PACKET`).
pub const MAX_FRAMES_PER_PACKET: usize = 48;

/// Maximum number of channels an OAC packet can describe.
pub const MAX_CHANNELS: usize = 256;

/// Largest ambisonics order the bitstream can signal.
pub const MAX_AMBISONICS_ORDER: u8 = 15;

/// Legal packet durations, in units of 2.5 ms. This is the single source of
/// truth for the ToC `F` field (see `oaci_frame_dur`).
pub const FRAME_DURATIONS: [u8; 8] = [1, 2, 4, 8, 16, 24, 32, 48];

/// Coding mode selected by the top bits of the main ToC byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// SILK speech coding.
    SilkOnly,
    /// SILK below 8 kHz plus CELT above.
    Hybrid,
    /// CELT transform coding.
    CeltOnly,
}

impl Mode {
    /// Read the mode from a main ToC byte, exactly as `oaci_toc_mode`.
    #[must_use]
    pub const fn from_toc(toc: u8) -> Self {
        if toc & 0x80 != 0 {
            Self::CeltOnly
        } else if toc & 0x60 == 0x60 {
            Self::Hybrid
        } else {
            Self::SilkOnly
        }
    }
}

/// Audio bandwidth described by the main ToC byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bandwidth {
    /// 4 kHz bandpass.
    Narrowband,
    /// 6 kHz bandpass.
    Mediumband,
    /// 8 kHz bandpass.
    Wideband,
    /// 12 kHz bandpass.
    Superwideband,
    /// 20 kHz bandpass.
    Fullband,
}

impl Bandwidth {
    /// Read the bandwidth from a main ToC byte, exactly as
    /// `oaci_toc_bandwidth`.
    #[must_use]
    pub fn from_toc(toc: u8, mode: Mode) -> Self {
        if toc & 0x80 != 0 {
            // CELT: config bits 0/1/2/3 -> NB/WB/SWB/FB. Mediumband has no
            // distinct CELT config (the C code maps it to narrowband).
            match (toc >> 5) & 0x03 {
                0 => Self::Narrowband,
                1 => Self::Wideband,
                2 => Self::Superwideband,
                _ => Self::Fullband,
            }
        } else if mode == Mode::Hybrid {
            if toc & 0x10 != 0 {
                Self::Fullband
            } else {
                Self::Superwideband
            }
        } else {
            match (toc >> 5) & 0x03 {
                0 => Self::Narrowband,
                1 => Self::Mediumband,
                2 => Self::Wideband,
                // SILK has no config for SWB/FB; the C reader returns SWB
                // here. Such a packet is never produced and is rejected by
                // the codec later.
                _ => Self::Superwideband,
            }
        }
    }
}

/// Audio format signalled by the extended ToC byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// Mono, stereo or (through the channel escape byte) surround.
    Standard,
    /// Ambisonics, with `(order + 1)^2` channels.
    Ambisonics,
}

/// A validated main + extended ToC header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Toc {
    /// Raw main ToC byte, including the P bit.
    pub raw: u8,
    /// Coding mode.
    pub mode: Mode,
    /// Coded bandwidth.
    pub bandwidth: Bandwidth,
    /// Duration of one frame, in units of 2.5 ms.
    pub duration_units: u8,
    /// Number of frames in the packet (1..=48).
    pub frame_count: u8,
    /// Standard or ambisonics.
    pub format: Format,
    /// Number of channels described by the packet (1..=256).
    pub channels: u16,
    /// Explicit frame sizes follow the header (extended ToC V bit).
    pub vbr: bool,
    /// The packet carries padding (main ToC P bit).
    pub padding: bool,
    /// Number of ToC bytes consumed (1, 2 or 3).
    pub header_len: usize,
}

impl Toc {
    /// Parse and validate a ToC header from the beginning of a packet.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.is_empty() {
            return Err(Error::BadArg("empty packet"));
        }
        let raw = data[0];
        let mode = Mode::from_toc(raw);
        let bandwidth = Bandwidth::from_toc(raw, mode);
        let duration_units = duration_units_from_toc(raw, mode)
            .ok_or(Error::InvalidPacket("invalid ToC frame duration"))?;
        let s = u16::from((raw >> 2) & 1);
        let padding = raw & 0x01 != 0;

        let (format, channels, frame_count, header_len, vbr) = if raw & 0x02 != 0 {
            let ext = *data
                .get(1)
                .ok_or(Error::InvalidPacket("missing extended ToC byte"))?;
            let f = (ext >> 4) & 0x07;
            let a = ext & 0x08 != 0;
            let c = ext & 0x07;
            let base_index = duration_index(duration_units)
                .ok_or(Error::InvalidPacket("invalid ToC frame duration"))?;
            let frame_count = f_to_frames(base_index, f)
                .ok_or(Error::InvalidPacket("invalid ToC frame count"))?;

            let (format, channels, header_len) = if a {
                let order = 2 * c + s as u8;
                let channels = (u16::from(order) + 1) * (u16::from(order) + 1);
                (Format::Ambisonics, channels, 2)
            } else if c == 7 && s == 1 {
                let escaped = *data
                    .get(2)
                    .ok_or(Error::InvalidPacket("missing channel escape byte"))?;
                (Format::Standard, u16::from(escaped) + 1, 3)
            } else {
                (Format::Standard, 2 * u16::from(c) + s + 1, 2)
            };
            let vbr = ext & 0x80 != 0;
            (format, channels, frame_count, header_len, vbr)
        } else {
            (Format::Standard, s + 1, 1, 1, false)
        };

        validate_config(mode, format, channels, frame_count)?;
        Ok(Self {
            raw,
            mode,
            bandwidth,
            duration_units,
            frame_count: frame_count as u8,
            format,
            channels,
            vbr,
            padding,
            header_len,
        })
    }

    /// Write this header into `out`, returning the number of bytes written.
    pub fn write_into(&self, out: &mut [u8]) -> Result<usize> {
        let config = PacketConfig {
            mode: self.mode,
            bandwidth: self.bandwidth,
            duration_units: self.duration_units,
            channels: self.channels,
            format: self.format,
        };
        write_toc(&config, self.frame_count, self.vbr, self.padding, out)
    }

    /// Duration of one frame at `sample_rate`, in samples per channel.
    #[must_use]
    pub fn samples_per_frame(&self, sample_rate: u32) -> usize {
        u64::from(self.duration_units) as usize * sample_rate as usize / 400
    }

    /// Duration of the whole packet at `sample_rate`, in samples per
    /// channel.
    #[must_use]
    pub fn samples_per_packet(&self, sample_rate: u32) -> usize {
        self.samples_per_frame(sample_rate) * usize::from(self.frame_count)
    }

    /// Duration of one frame, in milliseconds.
    #[must_use]
    pub fn frame_duration_ms(&self) -> f32 {
        f32::from(self.duration_units) * 2.5
    }

    /// Duration of the whole packet, in milliseconds.
    #[must_use]
    pub fn packet_duration_ms(&self) -> f32 {
        self.frame_duration_ms() * f32::from(self.frame_count)
    }

    /// The top five ToC bits (mode, bandwidth and frame duration), with the
    /// `S`, `X` and `P` bits cleared. These are also the config bits of an
    /// Opus ToC byte.
    #[must_use]
    pub const fn config_bits(&self) -> u8 {
        self.raw & 0xF8
    }
}

/// A parsed OAC packet, borrowing its frame and padding payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    /// Validated ToC header.
    pub toc: Toc,
    /// One slice per frame, in packet order.
    pub frames: Vec<&'a [u8]>,
    /// Trailing padding bytes (empty when the P bit is clear).
    pub padding: &'a [u8],
    /// Byte offset of the first frame payload.
    pub payload_offset: usize,
}

impl<'a> Packet<'a> {
    /// Parse an OAC packet. This mirrors `oac_packet_parse` (without the
    /// self-delimited mode used by multistream).
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let toc = Toc::parse(data)?;
        let count = usize::from(toc.frame_count);
        let mut pos = toc.header_len;
        let mut end = data.len();

        if toc.padding {
            loop {
                let p = *data
                    .get(pos)
                    .ok_or(Error::InvalidPacket("truncated padding length"))?;
                pos += 1;
                let amount = if p == 255 { 254usize } else { usize::from(p) };
                if end < pos + amount {
                    return Err(Error::InvalidPacket("padding exceeds packet"));
                }
                end -= amount;
                if p != 255 {
                    break;
                }
            }
        }

        if end < pos {
            return Err(Error::InvalidPacket("truncated packet"));
        }

        let mut len = end - pos;
        let mut sizes = Vec::with_capacity(count);
        if !toc.vbr && toc.header_len == 1 {
            // X=0: exactly one frame. The C parser takes this as the CBR
            // branch with count == 1.
            if len > MAX_FRAME_SIZE {
                return Err(Error::InvalidPacket("frame too large"));
            }
            sizes.push(len);
            len = 0;
        } else if !toc.vbr {
            // CBR: all frames have the same size.
            if count == 0 || len % count != 0 {
                return Err(Error::InvalidPacket(
                    "CBR payload is not a multiple of frame count",
                ));
            }
            let size = len / count;
            if size > MAX_FRAME_SIZE {
                return Err(Error::InvalidPacket("frame too large"));
            }
            sizes.resize(count, size);
            len = 0;
        } else {
            // VBR: explicit sizes for every frame except the last.
            let mut remaining = len;
            let mut last = remaining;
            for _ in 0..count - 1 {
                let (size, bytes) = read_size(data, pos, end)?;
                if bytes > remaining {
                    return Err(Error::InvalidPacket("truncated frame length"));
                }
                pos += bytes;
                remaining -= bytes;
                if size > remaining {
                    return Err(Error::InvalidPacket("frame exceeds packet"));
                }
                sizes.push(size);
                last = last
                    .checked_sub(bytes + size)
                    .ok_or(Error::InvalidPacket("frame exceeds packet"))?;
            }
            sizes.push(last);
            len = 0;
        }

        if len != 0 {
            return Err(Error::InvalidPacket("trailing packet bytes"));
        }

        let payload_offset = pos;
        let mut frames = Vec::with_capacity(count);
        for size in sizes {
            let next = pos
                .checked_add(size)
                .ok_or(Error::InvalidPacket("frame exceeds packet"))?;
            let frame = data
                .get(pos..next)
                .ok_or(Error::InvalidPacket("frame exceeds packet"))?;
            frames.push(frame);
            pos = next;
        }
        if pos != end {
            return Err(Error::InvalidPacket("frame sum does not match packet"));
        }

        Ok(Self {
            toc,
            frames,
            padding: &data[end..],
            payload_offset,
        })
    }

    /// Total number of samples per channel described by this packet.
    #[must_use]
    pub fn samples_per_packet(&self, sample_rate: u32) -> usize {
        self.toc.samples_per_packet(sample_rate)
    }
}

/// The codec-independent fields needed to write a ToC / packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketConfig {
    /// Coding mode.
    pub mode: Mode,
    /// Coded bandwidth.
    pub bandwidth: Bandwidth,
    /// Duration of one frame, in units of 2.5 ms.
    pub duration_units: u8,
    /// Number of channels (1..=256).
    pub channels: u16,
    /// Standard or ambisonics.
    pub format: Format,
}

impl PacketConfig {
    /// Build a config from a parsed ToC.
    #[must_use]
    pub const fn from_toc(toc: &Toc) -> Self {
        Self {
            mode: toc.mode,
            bandwidth: toc.bandwidth,
            duration_units: toc.duration_units,
            channels: toc.channels,
            format: toc.format,
        }
    }
}

/// Number of ToC bytes needed for a configuration, exactly as
/// `oaci_toc_bytes`.
#[must_use]
pub fn toc_bytes(frame_count: u8, format: Format, channels: u16) -> usize {
    if format == Format::Ambisonics {
        2
    } else if channels > 15 {
        3
    } else if frame_count > 1 || channels > 2 {
        2
    } else {
        1
    }
}

/// Index of a duration (in 2.5 ms units) in [`FRAME_DURATIONS`].
#[must_use]
pub fn duration_index(units: u8) -> Option<usize> {
    FRAME_DURATIONS.iter().position(|&u| u == units)
}

/// Number of frames represented by a base duration index and ToC `F` field,
/// exactly as `oaci_F_to_frames`.
#[must_use]
pub fn f_to_frames(base_index: usize, f: u8) -> Option<usize> {
    let f = usize::from(f);
    if base_index + f >= FRAME_DURATIONS.len() {
        return None;
    }
    let base = usize::from(FRAME_DURATIONS[base_index]);
    let total = usize::from(FRAME_DURATIONS[base_index + f]);
    if total % base != 0 {
        return None;
    }
    Some(total / base)
}

/// Inverse of [`f_to_frames`], exactly as `oaci_frames_to_F`.
#[must_use]
pub fn frames_to_f(base_index: usize, frame_count: usize) -> Option<u8> {
    if base_index >= FRAME_DURATIONS.len() || frame_count == 0 {
        return None;
    }
    let base = usize::from(FRAME_DURATIONS[base_index]);
    let total = base.checked_mul(frame_count)?;
    let total_units = u8::try_from(total).ok()?;
    let total_index = duration_index(total_units)?;
    if total_index < base_index {
        return None;
    }
    Some((total_index - base_index) as u8)
}

/// Validate a resolved configuration, exactly as `oaci_validate_config`.
pub fn validate_config(
    mode: Mode,
    format: Format,
    channels: u16,
    frame_count: usize,
) -> Result<()> {
    if channels == 0 || usize::from(channels) > MAX_CHANNELS {
        return Err(Error::InvalidPacket("invalid channel count"));
    }
    if format == Format::Ambisonics && ambisonics_order(channels).is_none() {
        return Err(Error::InvalidPacket("invalid ambisonics channel count"));
    }
    if frame_count == 0 || frame_count > MAX_FRAMES_PER_PACKET {
        return Err(Error::InvalidPacket("invalid frame count"));
    }
    if matches!(mode, Mode::SilkOnly | Mode::Hybrid) && (channels > 2 || format != Format::Standard)
    {
        return Err(Error::InvalidPacket(
            "SILK and hybrid only code standard mono/stereo",
        ));
    }
    Ok(())
}

/// Ambisonics order for a channel count, or `None` if it is not a square.
#[must_use]
pub fn ambisonics_order(channels: u16) -> Option<u8> {
    let mut order = 0u8;
    while (u16::from(order) + 1) * (u16::from(order) + 1) < channels {
        order += 1;
        if order > MAX_AMBISONICS_ORDER {
            return None;
        }
    }
    if (u16::from(order) + 1) * (u16::from(order) + 1) == channels {
        Some(order)
    } else {
        None
    }
}

/// Number of bytes used to code a frame length, exactly as
/// `oaci_size_bytes`.
#[must_use]
pub fn size_bytes(size: usize) -> usize {
    if size < 192 {
        1
    } else if size < 8384 {
        2
    } else {
        3
    }
}

fn duration_units_from_toc(toc: u8, mode: Mode) -> Option<u8> {
    match mode {
        Mode::CeltOnly => Some(1 << ((toc >> 3) & 0x03)),
        Mode::Hybrid => Some(if toc & 0x08 != 0 { 8 } else { 4 }),
        Mode::SilkOnly => Some(match (toc >> 3) & 0x03 {
            0 => 4,
            1 => 8,
            2 => 16,
            _ => 24,
        }),
    }
}

fn base_config(config: &PacketConfig) -> Result<u8> {
    match config.mode {
        Mode::CeltOnly => {
            let bits = match config.bandwidth {
                // CELT cannot signal mediumband; liboac promotes it to
                // wideband before writing the ToC.
                Bandwidth::Narrowband | Bandwidth::Mediumband => 0,
                Bandwidth::Wideband => 1,
                Bandwidth::Superwideband => 2,
                Bandwidth::Fullband => 3,
            };
            let period = match config.duration_units {
                1 => 0,
                2 => 1,
                4 => 2,
                8 => 3,
                _ => return Err(Error::BadArg("invalid CELT frame duration")),
            };
            Ok(0x80 | (bits << 5) | (period << 3))
        }
        Mode::Hybrid => {
            let base = match config.bandwidth {
                Bandwidth::Superwideband => 12,
                Bandwidth::Fullband => 14,
                _ => return Err(Error::BadArg("hybrid requires SWB or fullband")),
            };
            let offset = match config.duration_units {
                4 => 0,
                8 => 1,
                _ => return Err(Error::BadArg("invalid hybrid frame duration")),
            };
            Ok((base + offset) << 3)
        }
        Mode::SilkOnly => {
            let bits = match config.bandwidth {
                Bandwidth::Narrowband => 0,
                Bandwidth::Mediumband => 1,
                Bandwidth::Wideband => 2,
                _ => return Err(Error::BadArg("SILK requires NB, MB or WB")),
            };
            let period = match config.duration_units {
                4 => 0,
                8 => 1,
                16 => 2,
                24 => 3,
                _ => return Err(Error::BadArg("invalid SILK frame duration")),
            };
            Ok((bits << 5) | (period << 3))
        }
    }
}

/// Write the 1–3 ToC bytes for a packet, exactly as `oaci_write_toc`.
pub fn write_toc(
    config: &PacketConfig,
    frame_count: u8,
    vbr: bool,
    padding: bool,
    out: &mut [u8],
) -> Result<usize> {
    let count = usize::from(frame_count);
    validate_config(config.mode, config.format, config.channels, count)?;

    let base = base_config(config)?;
    let base_index =
        duration_index(config.duration_units).ok_or(Error::BadArg("invalid frame duration"))?;
    let f =
        frames_to_f(base_index, count).ok_or(Error::BadArg("frame count cannot be signalled"))?;
    let header_len = toc_bytes(frame_count, config.format, config.channels);
    if out.len() < header_len {
        return Err(Error::BufferTooSmall(header_len));
    }

    let (s, a, c, escape) = if config.format == Format::Ambisonics {
        let order =
            ambisonics_order(config.channels).ok_or(Error::BadArg("invalid ambisonics order"))?;
        if order > MAX_AMBISONICS_ORDER {
            return Err(Error::BadArg("ambisonics order too large"));
        }
        (order & 1, 1u8, order >> 1, 0u8)
    } else if config.channels > 15 {
        (1u8, 0u8, 7u8, (config.channels - 1) as u8)
    } else {
        let c = config.channels - 1;
        ((c & 1) as u8, 0u8, (c >> 1) as u8, 0u8)
    };

    out[0] = (base & 0xF8)
        | (s << 2)
        | if header_len > 1 { 0x02 } else { 0 }
        | if padding { 0x01 } else { 0 };
    if header_len > 1 {
        out[1] = (if vbr { 0x80 } else { 0 }) | (f << 4) | (a << 3) | c;
    }
    if header_len > 2 {
        out[2] = escape;
    }
    Ok(header_len)
}

/// Write a complete OAC packet into `out`, returning its length.
///
/// `padding` is the number of trailing padding bytes. Frame length fields
/// are present only for a VBR packet with more than one frame; a CBR packet
/// derives every frame size from the payload length.
pub fn write_packet(
    config: &PacketConfig,
    frames: &[&[u8]],
    vbr: bool,
    padding: usize,
    out: &mut [u8],
) -> Result<usize> {
    if frames.len() > MAX_FRAMES_PER_PACKET {
        return Err(Error::BadArg("too many frames"));
    }
    if frames.is_empty() {
        return Err(Error::BadArg("no frames"));
    }
    let count = frames.len();
    let header_len = toc_bytes(count as u8, config.format, config.channels);
    let padding_field = if padding > 0 {
        padding_field_len(padding)
    } else {
        0
    };
    let length_fields: usize = if vbr && count > 1 {
        frames[..count - 1]
            .iter()
            .map(|f| size_bytes(f.len()))
            .sum()
    } else {
        0
    };
    let payload: usize = frames.iter().map(|f| f.len()).sum();
    let total = header_len + padding_field + length_fields + payload + padding;
    if out.len() < total {
        return Err(Error::BufferTooSmall(total));
    }
    for frame in frames {
        if frame.len() > MAX_FRAME_SIZE {
            return Err(Error::BadArg("frame too large"));
        }
    }

    let mut pos = write_toc(config, count as u8, vbr && count > 1, padding > 0, out)?;
    if padding > 0 {
        write_padding_len(padding, &mut out[pos..])?;
        pos += padding_field;
    }
    if vbr && count > 1 {
        for frame in &frames[..count - 1] {
            pos += write_size(frame.len(), &mut out[pos..])?;
        }
    }
    for frame in frames {
        out[pos..pos + frame.len()].copy_from_slice(frame);
        pos += frame.len();
    }
    out[pos..pos + padding].fill(0);
    pos += padding;
    debug_assert_eq!(pos, total);
    Ok(total)
}

/// Build an OAC packet, allocating exactly the required size.
pub fn build_packet(
    config: &PacketConfig,
    frames: &[&[u8]],
    vbr: bool,
    padding: usize,
) -> Result<Vec<u8>> {
    let header_len = toc_bytes(frames.len() as u8, config.format, config.channels);
    let padding_field = if padding > 0 {
        padding_field_len(padding)
    } else {
        0
    };
    let length_fields: usize = if vbr && frames.len() > 1 {
        frames[..frames.len() - 1]
            .iter()
            .map(|f| size_bytes(f.len()))
            .sum()
    } else {
        0
    };
    let payload: usize = frames.iter().map(|f| f.len()).sum();
    let mut out = vec![0u8; header_len + padding_field + length_fields + payload + padding];
    let len = write_packet(config, frames, vbr, padding, &mut out)?;
    out.truncate(len);
    Ok(out)
}

/// Encode a frame length (1–3 bytes), exactly as `oaci_encode_size`.
pub fn write_size(size: usize, out: &mut [u8]) -> Result<usize> {
    if size > MAX_FRAME_SIZE {
        return Err(Error::BadArg("frame too large"));
    }
    if size < 192 {
        out[0] = size as u8;
        Ok(1)
    } else if size < 8384 {
        let v = size - 192;
        out[0] = (192 + (v & 0x1F)) as u8;
        out[1] = (v >> 5) as u8;
        Ok(2)
    } else {
        let v = size - 8384;
        out[0] = (224 + (v & 0x1F)) as u8;
        out[1] = ((v >> 5) & 0xFF) as u8;
        out[2] = (v >> 13) as u8;
        Ok(3)
    }
}

/// Decode a frame length from `data[pos..end]`, exactly as
/// `oaci_parse_size`. Returns `(size, bytes_consumed)`.
pub fn read_size(data: &[u8], pos: usize, end: usize) -> Result<(usize, usize)> {
    if pos >= end {
        return Err(Error::InvalidPacket("truncated frame length"));
    }
    let b0 = data[pos];
    if b0 < 192 {
        Ok((usize::from(b0), 1))
    } else if b0 < 224 {
        if pos + 1 >= end {
            return Err(Error::InvalidPacket("truncated 2-byte frame length"));
        }
        Ok((32 * usize::from(data[pos + 1]) + usize::from(b0), 2))
    } else {
        if pos + 2 >= end {
            return Err(Error::InvalidPacket("truncated 3-byte frame length"));
        }
        Ok((
            32 * (256 * usize::from(data[pos + 2]) + usize::from(data[pos + 1]))
                + usize::from(b0)
                + 8160,
            3,
        ))
    }
}

fn padding_field_len(padding: usize) -> usize {
    padding / 254 + 1
}

fn write_padding_len(mut padding: usize, out: &mut [u8]) -> Result<usize> {
    let need = padding_field_len(padding);
    if out.len() < need {
        return Err(Error::BufferTooSmall(need));
    }
    let mut pos = 0;
    while padding >= 254 {
        out[pos] = 255;
        pos += 1;
        padding -= 254;
    }
    out[pos] = padding as u8;
    Ok(pos + 1)
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SilkOnly => "SILK",
            Self::Hybrid => "hybrid",
            Self::CeltOnly => "CELT",
        })
    }
}

impl fmt::Display for Bandwidth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Narrowband => "narrowband",
            Self::Mediumband => "mediumband",
            Self::Wideband => "wideband",
            Self::Superwideband => "superwideband",
            Self::Fullband => "fullband",
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Standard => "standard",
            Self::Ambisonics => "ambisonics",
        })
    }
}
