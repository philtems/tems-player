// SPDX-License-Identifier: GPL-3.0-only

//! MPEG audio frame headers (`mh_parse` in `src/mp3/mp3.c`).

pub(crate) const BITRATE: [u32; 32] = [
    0, 8000, 16000, 24000, 32000, 40000, 48000, 56000, 64000, 80000, 96000, 112000, 128000, 144000,
    160000, 0, 32000, 40000, 48000, 56000, 64000, 80000, 96000, 112000, 128000, 160000, 192000,
    224000, 256000, 320000, 0, 0,
];

pub(crate) const RATE_HZ: [[u32; 8]; 2] = [
    [11025, 12000, 8000, 0, 22050, 24000, 16000, 0],
    [0, 0, 0, 0, 44100, 48000, 32000, 0],
];

pub(crate) const SIDE_LEN: [u8; 4] = [9, 17, 17, 32];

/// One parsed MPEG audio frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// MPEG-2/2.5 low-sampling-frequency flag.
    pub lsf: bool,
    /// MPEG-2.5 flag.
    pub m25: bool,
    /// CRC protected.
    pub crc: bool,
    /// Bitrate index.
    pub bri: u8,
    /// Sample-rate index.
    pub sri: u8,
    /// Padding bit.
    pub pad: u8,
    /// Channel mode.
    pub mode: u8,
    /// Mode extension.
    pub mext: u8,
    /// Channel count (1 or 2).
    pub nch: u8,
    /// Side-information bytes.
    pub sbytes: u8,
    /// Header + side-information bytes.
    pub hbytes: u32,
    /// Total frame bytes.
    pub fbytes: u32,
}

impl Header {
    /// Parse a 32-bit MPEG audio header (`mh_parse`).
    ///
    /// `free_bytes` is the free-format frame size, or zero when unknown.
    pub fn parse(h: u32, free_bytes: u32) -> Option<Self> {
        let ver = (h >> 19) & 3;
        if (h >> 21) != 0x7FF || ver == 1 || (h >> 17) & 3 != 1 || (h & 3) == 2 {
            return None;
        }
        let bri = ((h >> 12) & 15) as u8;
        let sri = ((h >> 10) & 3) as u8;
        if bri == 15 || sri == 3 {
            return None;
        }
        let lsf = ver != 3;
        let m25 = ver == 0;
        let crc = (h >> 16) & 1 == 0;
        let pad = ((h >> 9) & 1) as u8;
        let mode = ((h >> 6) & 3) as u8;
        let mext = ((h >> 4) & 3) as u8;
        let nch = if mode == 3 { 1 } else { 2 };
        let rate = RATE_HZ[usize::from(!lsf)][((!m25 as usize) << 2) | sri as usize];
        if rate == 0 {
            return None;
        }
        let fbytes = if bri == 0 {
            if free_bytes == 0 {
                return None;
            }
            free_bytes + u32::from(pad)
        } else {
            (if lsf { 72 } else { 144 }) * BITRATE[usize::from(!lsf) * 15 + bri as usize] / rate
                + u32::from(pad)
        };
        let sbytes = SIDE_LEN[usize::from(nch == 2) * 2 + usize::from(!lsf)];
        let hbytes = 4 + 2 * u32::from(crc) + u32::from(sbytes);
        if fbytes < hbytes {
            return None;
        }
        Some(Self {
            lsf,
            m25,
            crc,
            bri,
            sri,
            pad,
            mode,
            mext,
            nch,
            sbytes,
            hbytes,
            fbytes,
        })
    }

    /// Coarse rate class (`mh_rate`): 0..=2 for MPEG-1, 3..=5 for LSF,
    /// 6..=8 for MPEG-2.5.
    pub fn rate_class(&self) -> u8 {
        if self.m25 {
            6 + self.sri
        } else if self.lsf {
            3 + self.sri
        } else {
            self.sri
        }
    }
}
