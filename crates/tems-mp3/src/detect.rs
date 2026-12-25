//! MPEG audio / mp3PRO stream detection.
//!
//! [`detect`] identifies classic MPEG Layer I/II/III files and mp3PRO
//! files (MPEG Layer III core + SBR ancillary extension). It also reports
//! sample rate, channel layout, bitrate information, VBR/Xing/VBRI tags,
//! ID3v2/ID3v1 presence and the first frame offset.

use std::path::Path;

use crate::mp3core::demuxer::{XingTagId, parse_xing_info, side_info_len};
use crate::mp3core::frame::{ChannelMode, FrameWalker, Layer, MpegVersion};

use crate::error::Result;
use crate::mp3pro::{find_extension_in_frame, SbrHeader};

/// Coarse audio flavor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioFlavor {
    /// MPEG Layer III (classic MP3).
    Mp3,
    /// mp3PRO: MPEG Layer III core with SBR ancillary extension.
    Mp3Pro,
    /// MPEG Layer II.
    Mp2,
    /// MPEG Layer I.
    Mp1,
    /// Not recognized as MPEG audio.
    Unknown,
}

/// File kind returned by [`detect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    ClassicMp3,
    Mp3Pro,
    MpegLayer1,
    MpegLayer2,
    Unknown,
}

/// mp3PRO specific detection details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp3ProDetection {
    /// Number of scanned frames containing a valid mp3PRO extension.
    pub extension_frames: usize,
    /// Number of those frames containing an SBR header.
    pub header_frames: usize,
    /// Number of extensions whose CRC validated successfully.
    pub crc_valid_frames: usize,
    /// First parsed SBR header, if any.
    pub header: Option<SbrHeader>,
    /// True if at least one extension was found at the exact ancillary
    /// position computed from the side information.
    pub preferred_position_frames: usize,
}

/// Complete detection report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionReport {
    pub kind: FileKind,
    pub flavor: AudioFlavor,
    pub is_mp3pro: bool,
    pub version: Option<MpegVersion>,
    pub layer: Option<Layer>,
    pub channel_mode: Option<ChannelMode>,
    pub channels: Option<u8>,
    /// Sample rate declared in the MPEG frame header (core rate for mp3PRO).
    pub core_sample_rate: Option<u32>,
    /// Effective output sample rate (2x core rate for mp3PRO).
    pub output_sample_rate: Option<u32>,
    pub first_bitrate_kbps: Option<u32>,
    pub min_bitrate_kbps: Option<u32>,
    pub max_bitrate_kbps: Option<u32>,
    pub is_vbr: bool,
    pub has_xing_tag: bool,
    pub has_info_tag: bool,
    pub has_vbri_tag: bool,
    pub has_id3v2: bool,
    pub id3v2_size: usize,
    pub has_id3v1: bool,
    pub first_frame_offset: usize,
    pub frames_scanned: usize,
    pub mp3pro: Option<Mp3ProDetection>,
}

impl DetectionReport {
    /// Returns true for classic MP3 or mp3PRO Layer III streams.
    #[must_use]
    pub fn is_mp3_family(&self) -> bool {
        matches!(self.kind, FileKind::ClassicMp3 | FileKind::Mp3Pro)
    }
}

/// Detect the format and properties of an in-memory MPEG audio file.
#[must_use]
pub fn detect(data: &[u8]) -> DetectionReport {
    let mut report = DetectionReport {
        kind: FileKind::Unknown,
        flavor: AudioFlavor::Unknown,
        is_mp3pro: false,
        version: None,
        layer: None,
        channel_mode: None,
        channels: None,
        core_sample_rate: None,
        output_sample_rate: None,
        first_bitrate_kbps: None,
        min_bitrate_kbps: None,
        max_bitrate_kbps: None,
        is_vbr: false,
        has_xing_tag: false,
        has_info_tag: false,
        has_vbri_tag: false,
        has_id3v2: false,
        id3v2_size: 0,
        has_id3v1: false,
        first_frame_offset: 0,
        frames_scanned: 0,
        mp3pro: None,
    };

    let (id3_len, has_id3v2) = id3v2_length(data);
    report.has_id3v2 = has_id3v2;
    report.id3v2_size = id3_len;
    report.has_id3v1 = data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG";

    let payload = &data[id3_len.min(data.len())..];
    let walker = FrameWalker::new(payload);
    let mut first = true;
    let mut ext_frames = 0usize;
    let mut header_frames = 0usize;
    let mut crc_valid_frames = 0usize;
    let mut preferred_frames = 0usize;
    let mut first_header: Option<SbrHeader> = None;
    let mut min_br: Option<u32> = None;
    let mut max_br: Option<u32> = None;
    let mut xing_checked = false;

    for frame in walker.take(64) {
        let hdr = frame.header;
        report.frames_scanned += 1;
        if first {
            first = false;
            report.first_frame_offset = id3_len + frame.offset;
            report.version = Some(hdr.version);
            report.layer = Some(hdr.layer);
            report.channel_mode = Some(hdr.mode);
            report.channels = Some(hdr.channel_count());
            report.core_sample_rate = Some(hdr.sample_rate_hz);
            report.first_bitrate_kbps = hdr.bitrate_kbps;
        }
        if let Some(br) = hdr.bitrate_kbps {
            min_br = Some(min_br.map_or(br, |v| v.min(br)));
            max_br = Some(max_br.map_or(br, |v| v.max(br)));
        }

        if hdr.layer == Layer::LayerIII {
            if !xing_checked {
                xing_checked = true;
                let si = side_info_len(hdr.version, hdr.channel_count());
                if let Some(tag) = parse_xing_info(frame.data, si) {
                    match tag.id {
                        XingTagId::Xing => report.has_xing_tag = true,
                        XingTagId::Info => report.has_info_tag = true,
                    }
                }
                if frame
                    .data
                    .windows(4)
                    .take(128)
                    .any(|w| w == b"VBRI")
                {
                    report.has_vbri_tag = true;
                }
            }
            if let Some(loc) = find_extension_in_frame(frame.data) {
                ext_frames += 1;
                if loc.at_ancillary_position {
                    preferred_frames += 1;
                }
                if loc.extension.header_present {
                    header_frames += 1;
                    if first_header.is_none() {
                        first_header = loc.extension.sbr_header.clone();
                    }
                }
                if loc.extension.crc_enabled && loc.extension.crc_valid == Some(true) {
                    crc_valid_frames += 1;
                }
            }
        }
    }

    if report.frames_scanned == 0 {
        return report;
    }
    let layer = report.layer.unwrap_or(Layer::LayerIII);
    let mp3pro = if layer == Layer::LayerIII
        && ext_frames > 0
        && (ext_frames * 2 >= report.frames_scanned || report.frames_scanned <= 2)
    {
        Some(Mp3ProDetection {
            extension_frames: ext_frames,
            header_frames,
            crc_valid_frames,
            header: first_header,
            preferred_position_frames: preferred_frames,
        })
    } else {
        None
    };
    report.is_mp3pro = mp3pro.is_some();
    report.mp3pro = mp3pro;
    report.min_bitrate_kbps = min_br;
    report.max_bitrate_kbps = max_br;
    report.is_vbr = report.has_xing_tag
        || report.has_vbri_tag
        || match (min_br, max_br) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        };

    report.kind = match layer {
        Layer::LayerI => FileKind::MpegLayer1,
        Layer::LayerII => FileKind::MpegLayer2,
        Layer::LayerIII if report.is_mp3pro => FileKind::Mp3Pro,
        Layer::LayerIII => FileKind::ClassicMp3,
    };
    report.flavor = match report.kind {
        FileKind::ClassicMp3 => AudioFlavor::Mp3,
        FileKind::Mp3Pro => AudioFlavor::Mp3Pro,
        FileKind::MpegLayer1 => AudioFlavor::Mp1,
        FileKind::MpegLayer2 => AudioFlavor::Mp2,
        FileKind::Unknown => AudioFlavor::Unknown,
    };
    if let Some(sr) = report.core_sample_rate {
        report.output_sample_rate = Some(if report.is_mp3pro { sr.saturating_mul(2) } else { sr });
    }
    report
}

/// Detect an MPEG audio file on disk.
pub fn detect_file<P: AsRef<Path>>(path: P) -> Result<DetectionReport> {
    let bytes = std::fs::read(path)?;
    Ok(detect(&bytes))
}

/// Parse an ID3v2 tag size at the head of `data`. Returns the number of
/// bytes to skip and whether a tag header was present.
fn id3v2_length(data: &[u8]) -> (usize, bool) {
    if data.len() < 10 || &data[..3] != b"ID3" {
        return (0, false);
    }
    let flags = data[5];
    let size = (usize::from(data[6] & 0x7F) << 21)
        | (usize::from(data[7] & 0x7F) << 14)
        | (usize::from(data[8] & 0x7F) << 7)
        | usize::from(data[9] & 0x7F);
    let footer = if flags & 0x10 != 0 { 10 } else { 0 };
    (10 + size + footer, true)
}

/// Convenience helper: true if `data` is an mp3PRO stream.
#[must_use]
pub fn is_mp3pro(data: &[u8]) -> bool {
    detect(data).is_mp3pro
}
