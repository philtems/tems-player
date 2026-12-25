// SPDX-License-Identifier: GPL-3.0-only

//! Opus packet parsing, ported from `opus_dec.c`.

/// `OPUS_BAD_ARG`.
pub const OPUS_BAD_ARG: i32 = -1;
/// `OPUS_BUFFER_TOO_SMALL`.
pub const OPUS_BUFFER_TOO_SMALL: i32 = -2;
/// `OPUS_INTERNAL_ERROR`.
pub const OPUS_INTERNAL_ERROR: i32 = -3;
/// `OPUS_INVALID_PACKET`.
pub const OPUS_INVALID_PACKET: i32 = -4;
/// `OPUS_UNIMPLEMENTED`.
pub const OPUS_UNIMPLEMENTED: i32 = -5;

/// `MODE_SILK_ONLY`.
pub const MODE_SILK_ONLY: i32 = 1000;
/// `MODE_HYBRID`.
pub const MODE_HYBRID: i32 = 1001;
/// `MODE_CELT_ONLY`.
pub const MODE_CELT_ONLY: i32 = 1002;

/// `OPUS_BANDWIDTH_NARROWBAND`.
pub const OPUS_BANDWIDTH_NARROWBAND: i32 = 1101;
/// `OPUS_BANDWIDTH_MEDIUMBAND`.
pub const OPUS_BANDWIDTH_MEDIUMBAND: i32 = 1102;
/// `OPUS_BANDWIDTH_WIDEBAND`.
pub const OPUS_BANDWIDTH_WIDEBAND: i32 = 1103;
/// `OPUS_BANDWIDTH_SUPERWIDEBAND`.
pub const OPUS_BANDWIDTH_SUPERWIDEBAND: i32 = 1104;
/// `OPUS_BANDWIDTH_FULLBAND`.
pub const OPUS_BANDWIDTH_FULLBAND: i32 = 1105;

/// A parsed Opus packet.
#[derive(Debug)]
pub struct Packet<'a> {
    /// Table of contents byte.
    pub toc: u8,
    /// Frame payloads.
    pub frames: Vec<&'a [u8]>,
    /// Offset of the first frame payload.
    pub payload_offset: usize,
}

/// `opus_packet_get_samples_per_frame`.
pub fn get_samples_per_frame(data: &[u8], fs: i32) -> i32 {
    let toc = data[0];
    if toc & 0x80 != 0 {
        let audiosize = (toc >> 3) & 0x3;
        (fs << audiosize) / 400
    } else if (toc & 0x60) == 0x60 {
        if toc & 0x08 != 0 {
            fs / 50
        } else {
            fs / 100
        }
    } else {
        let audiosize = (toc >> 3) & 0x3;
        if audiosize == 3 {
            fs * 60 / 1000
        } else {
            (fs << audiosize) / 100
        }
    }
}

/// `opus_packet_get_bandwidth`.
pub fn get_bandwidth(data: &[u8]) -> i32 {
    let toc = data[0];
    if toc & 0x80 != 0 {
        let mut bandwidth = OPUS_BANDWIDTH_MEDIUMBAND + ((toc >> 5) & 0x3) as i32;
        if bandwidth == OPUS_BANDWIDTH_MEDIUMBAND {
            bandwidth = OPUS_BANDWIDTH_NARROWBAND;
        }
        bandwidth
    } else if (toc & 0x60) == 0x60 {
        if toc & 0x10 != 0 {
            OPUS_BANDWIDTH_FULLBAND
        } else {
            OPUS_BANDWIDTH_SUPERWIDEBAND
        }
    } else {
        OPUS_BANDWIDTH_NARROWBAND + ((toc >> 5) & 0x3) as i32
    }
}

/// `opus_packet_get_nb_channels`.
pub fn get_nb_channels(data: &[u8]) -> i32 {
    if data[0] & 0x4 != 0 {
        2
    } else {
        1
    }
}

/// `opus_packet_get_mode`.
pub fn get_mode(data: &[u8]) -> i32 {
    let toc = data[0];
    if toc & 0x80 != 0 {
        MODE_CELT_ONLY
    } else if (toc & 0x60) == 0x60 {
        MODE_HYBRID
    } else {
        MODE_SILK_ONLY
    }
}

fn parse_size(data: &[u8], len: i32) -> (i32, i32) {
    if len < 1 {
        (-1, -1)
    } else if data[0] < 252 {
        (data[0] as i32, 1)
    } else if len < 2 {
        (-1, -1)
    } else {
        (4 * data[1] as i32 + data[0] as i32, 2)
    }
}

/// `opus_packet_parse`.
pub fn parse_packet(data: &[u8]) -> Result<Packet<'_>, i32> {
    if data.is_empty() {
        return Err(OPUS_INVALID_PACKET);
    }
    let framesize = get_samples_per_frame(data, 48000);
    let toc = data[0];
    let mut pos = 1usize;
    let mut len = data.len() as i32 - 1;
    let mut size = [0i32; 48];
    let count;
    let mut last_size = len;

    match toc & 0x3 {
        0 => count = 1,
        1 => {
            count = 2;
            if len & 1 != 0 {
                return Err(OPUS_INVALID_PACKET);
            }
            last_size = len / 2;
            size[0] = last_size;
        }
        2 => {
            count = 2;
            let (sz, bytes) = parse_size(&data[pos..], len);
            size[0] = sz;
            len -= bytes;
            if size[0] < 0 || size[0] > len {
                return Err(OPUS_INVALID_PACKET);
            }
            pos += bytes as usize;
            last_size = len - size[0];
        }
        _ => {
            if len < 1 {
                return Err(OPUS_INVALID_PACKET);
            }
            let ch = data[pos];
            pos += 1;
            count = (ch & 0x3F) as i32;
            if count <= 0 || framesize * count > 5760 {
                return Err(OPUS_INVALID_PACKET);
            }
            len -= 1;
            if ch & 0x40 != 0 {
                loop {
                    if len <= 0 {
                        return Err(OPUS_INVALID_PACKET);
                    }
                    let p = data[pos];
                    pos += 1;
                    len -= 1;
                    let tmp = if p == 255 { 254 } else { p as i32 };
                    len -= tmp;
                    if p != 255 {
                        break;
                    }
                }
            }
            if len < 0 {
                return Err(OPUS_INVALID_PACKET);
            }
            let cbr = ch & 0x80 == 0;
            if !cbr {
                last_size = len;
                for slot in size.iter_mut().take((count - 1) as usize) {
                    let (sz, bytes) = parse_size(&data[pos..], len);
                    *slot = sz;
                    len -= bytes;
                    if *slot < 0 || *slot > len {
                        return Err(OPUS_INVALID_PACKET);
                    }
                    pos += bytes as usize;
                    last_size -= bytes + *slot;
                }
                if last_size < 0 {
                    return Err(OPUS_INVALID_PACKET);
                }
            } else {
                last_size = len / count;
                if last_size * count != len {
                    return Err(OPUS_INVALID_PACKET);
                }
                for item in size.iter_mut().take((count - 1) as usize) {
                    *item = last_size;
                }
            }
        }
    }

    if last_size > 1275 {
        return Err(OPUS_INVALID_PACKET);
    }
    size[(count - 1) as usize] = last_size;
    let payload_offset = pos;
    let mut frames = Vec::with_capacity(count as usize);
    for item in size.iter().take(count as usize) {
        let n = *item as usize;
        if pos + n > data.len() {
            return Err(OPUS_INVALID_PACKET);
        }
        frames.push(&data[pos..pos + n]);
        pos += n;
    }
    Ok(Packet {
        toc,
        frames,
        payload_offset,
    })
}
