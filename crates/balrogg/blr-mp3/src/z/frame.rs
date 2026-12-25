// SPDX-License-Identifier: GPL-3.0-only

//! MP3 frame layout and header helpers (`zframe.h`).

use crate::z::tables::{MP3_BITRATE, MP3_RATE_HZ, MP3_SIDE_LEN, SFB_BOUNDS};

/// Granule lines per channel.
pub const MP3_LINES: usize = 576;
/// Header bytes.
pub const MP3_HEADER_BYTES: i32 = 4;
/// CRC bytes.
pub const MP3_CRC_BYTES: i32 = 2;
/// Samples per MPEG-1 frame.
pub const MP3_SAMPLES_MPEG1: i32 = 1152;
/// Samples per LSF frame.
pub const MP3_SAMPLES_LSF: i32 = 576;
/// Scalefactor slots.
pub const MP3_SCF_COUNT: usize = 78;
/// First short-block scalefactor slot.
pub const SCF_SHORT: usize = 39;
/// Long bands.
pub const MP3_LONG_BANDS: i32 = 22;

/// Long block.
pub const BLOCK_LONG: i32 = 0;
/// Start block.
pub const BLOCK_START: i32 = 1;
/// Short block.
pub const BLOCK_SHORT: i32 = 2;
/// Stop block.
pub const BLOCK_STOP: i32 = 3;

const HDR_SYNC_MASK: u32 = 0xffe0_0000;
const HDR_LAYER_III: u32 = 1;
const HDR_MODE_MONO: u32 = 3;
const HDR_BITRATE_BAD: u32 = 15;
const HDR_RATE_RESERVED: u32 = 3;

/// One granule's side information.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Granule {
    /// Part2 length.
    pub part2_length: i32,
    /// Raw part2/3 length.
    pub raw_part2_3_length: i32,
    /// Part2/3 length.
    pub part2_3_length: i32,
    /// Big values.
    pub big_values: i32,
    /// Global gain.
    pub global_gain: i32,
    /// Scalefactor compress.
    pub scalefac_compress: i32,
    /// Window switching.
    pub window_switching: i32,
    /// Block type.
    pub block_type: i32,
    /// Mixed block.
    pub mixed_block: i32,
    /// Region table selection.
    pub table_select: [i32; 3],
    /// Subblock gains.
    pub subblock_gain: [i32; 3],
    /// Region 0 count.
    pub region0_count: i32,
    /// Region 1 count.
    pub region1_count: i32,
    /// Preflag.
    pub preflag: i32,
    /// Scalefactor scale.
    pub scalefac_scale: i32,
    /// Count1 table selection.
    pub count1table_select: i32,
}

/// One decoded MP3 frame.
#[derive(Debug, Clone)]
pub struct Mp3Frame {
    /// Raw header.
    pub header: u32,
    /// Main-data begin.
    pub main_data_begin: i32,
    /// Main-data begin actually used.
    pub main_data_begin_used: i32,
    /// Private bits.
    pub private_bits: i32,
    /// scfsi flags.
    pub scfsi: [[i32; 4]; 2],
    /// Raw frame flag.
    pub raw: i32,
    /// Granules.
    pub gr: [[Granule; 2]; 2],
    /// Scalefactors.
    pub scalefac: [[[u16; MP3_SCF_COUNT]; 2]; 2],
    /// Spectral coefficients.
    pub coef: [[[i16; MP3_LINES]; 2]; 2],
    /// Computed CRC.
    pub crc_computed: u16,
}

impl Default for Mp3Frame {
    fn default() -> Self {
        Self {
            header: 0,
            main_data_begin: 0,
            main_data_begin_used: 0,
            private_bits: 0,
            scfsi: [[0; 4]; 2],
            raw: 0,
            gr: [[Granule::default(); 2]; 2],
            scalefac: [[[0; MP3_SCF_COUNT]; 2]; 2],
            coef: [[[0; MP3_LINES]; 2]; 2],
            crc_computed: 0,
        }
    }
}

/// Emphasis bits.
pub fn hdr_emphasis(h: u32) -> u32 {
    h & 3
}
/// Original flag.
pub fn hdr_original(h: u32) -> u32 {
    (h >> 2) & 1
}
/// Copyright flag.
pub fn hdr_copyright(h: u32) -> u32 {
    (h >> 3) & 1
}
/// Mode extension.
pub fn hdr_mode_ext(h: u32) -> u32 {
    (h >> 4) & 3
}
/// Channel mode.
pub fn hdr_mode(h: u32) -> u32 {
    (h >> 6) & 3
}
/// Private bit.
pub fn hdr_private(h: u32) -> u32 {
    (h >> 8) & 1
}
/// Padding bit.
pub fn hdr_padding(h: u32) -> u32 {
    (h >> 9) & 1
}
/// Sample-rate index.
pub fn hdr_samplerate(h: u32) -> u32 {
    (h >> 10) & 3
}
/// Bitrate index.
pub fn hdr_bitrate(h: u32) -> u32 {
    (h >> 12) & 15
}
/// No-CRC flag.
pub fn hdr_no_crc(h: u32) -> u32 {
    (h >> 16) & 1
}
/// Layer.
pub fn hdr_layer(h: u32) -> u32 {
    (h >> 17) & 3
}
/// MPEG-1 flag.
pub fn hdr_mpeg1(h: u32) -> u32 {
    (h >> 19) & 1
}
/// Not MPEG-2.5 flag.
pub fn hdr_not_mpeg25(h: u32) -> u32 {
    (h >> 20) & 1
}

/// Channel count (1 or 2).
pub fn hdr_channels(h: u32) -> i32 {
    if hdr_mode(h) == HDR_MODE_MONO {
        1
    } else {
        2
    }
}
/// Granule count (2 for MPEG-1, 1 for LSF).
pub fn hdr_granules(h: u32) -> i32 {
    if hdr_mpeg1(h) != 0 {
        2
    } else {
        1
    }
}

/// Header validity (`mp3_header_valid`).
pub fn mp3_header_valid(h: u32) -> bool {
    (h & HDR_SYNC_MASK) == HDR_SYNC_MASK
        && !(hdr_mpeg1(h) != 0 && hdr_not_mpeg25(h) == 0)
        && hdr_layer(h) == HDR_LAYER_III
        && hdr_bitrate(h) != HDR_BITRATE_BAD
        && hdr_samplerate(h) != HDR_RATE_RESERVED
}

/// Bitrate in bits per second.
pub fn hdr_bitrate_bps(h: u32) -> i32 {
    MP3_BITRATE[(hdr_mpeg1(h) * 15 + hdr_bitrate(h)) as usize]
}

/// Sample rate in Hz.
pub fn hdr_samplerate_hz(h: u32) -> i32 {
    let rate = (hdr_not_mpeg25(h) << 2 | hdr_samplerate(h)) as usize;
    MP3_RATE_HZ[hdr_mpeg1(h) as usize][rate]
}

/// Samples per frame.
pub fn hdr_samples(h: u32) -> i32 {
    if hdr_mpeg1(h) != 0 {
        MP3_SAMPLES_MPEG1
    } else {
        MP3_SAMPLES_LSF
    }
}

/// Frame size in bytes.
pub fn mp3_frame_bytes(h: u32) -> i32 {
    hdr_samples(h) / 8 * hdr_bitrate_bps(h) / hdr_samplerate_hz(h) + hdr_padding(h) as i32
}

/// Side-information bytes.
pub fn mp3_side_info_bytes(h: u32) -> i32 {
    i32::from(MP3_SIDE_LEN[((hdr_channels(h) == 2) as usize) * 2 + hdr_mpeg1(h) as usize])
}

/// Header plus CRC plus side-information bytes.
pub fn header_bytes(h: u32) -> i32 {
    MP3_HEADER_BYTES + if hdr_no_crc(h) != 0 { 0 } else { MP3_CRC_BYTES } + mp3_side_info_bytes(h)
}

/// Sample-rate class used by `sfb_bounds`.
pub fn hdr_rate_index(h: u32) -> i32 {
    let lsf = (hdr_mpeg1(h) == 0) as u32;
    let m25 = (hdr_not_mpeg25(h) == 0) as u32;
    (hdr_samplerate(h) + (lsf + m25) * 3) as i32
}

/// Long-band boundaries for this header.
pub fn long_band_bounds(h: u32) -> &'static [u16] {
    let at = hdr_rate_index(h) as usize * (MP3_LONG_BANDS as usize + 1);
    &SFB_BOUNDS[at..at + MP3_LONG_BANDS as usize + 1]
}

/// Sum of all `part2_3_length` fields.
pub fn part2_3_total(f: &Mp3Frame) -> i32 {
    let mut s = 0u32;
    for i in 0..hdr_granules(f.header) as usize {
        for j in f.gr[i].iter().take(hdr_channels(f.header) as usize) {
            s += j.part2_3_length as u32;
        }
    }
    s as i32
}

/// Region boundaries for one granule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Regions {
    /// End of region 0.
    pub end0: i32,
    /// End of region 1.
    pub end1: i32,
    /// End of big values.
    pub big_end: i32,
}

/// Compute region boundaries (`granule_regions`).
pub fn granule_regions(h: u32, g: &Granule) -> Regions {
    let bounds = long_band_bounds(h);
    let band = (g.region0_count + 2 + g.region1_count).min(MP3_LONG_BANDS);
    let big_end = g.big_values * 2;
    Regions {
        end0: i32::from(bounds[(g.region0_count + 1) as usize]).min(big_end),
        end1: i32::from(bounds[band as usize]).min(big_end),
        big_end,
    }
}
