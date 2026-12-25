// SPDX-License-Identifier: GPL-3.0-only

//! Minimal Ogg page reader used by the Vorbis packer (`src/fmt/ogg.c`).

/// Minimum Ogg page header size.
pub const HEADER_MIN: usize = 27;
/// Maximum number of lacing values in one page.
pub const MAX_SEGMENTS: usize = 255;

/// One parsed Ogg page.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// Header type flags.
    pub kind: u8,
    /// Granule position.
    pub granule: u64,
    /// Stream serial number.
    pub serial: u32,
    /// Page sequence number.
    pub sequence: u32,
    /// Packet lengths, in bytes.
    pub packets: Vec<usize>,
    /// Whether the last packet continues on the next page.
    pub tail: bool,
    /// Bytes of the incomplete trailing packet (`tail` only).
    pub partial: usize,
    /// Number of packet length entries, including a continued tail.
    pub np: usize,
    /// Explicit packet lengths when decoded from the header model.
    pub lengths: Vec<usize>,
    /// Lacing values, filled by [`Page::pack_lacing`] or a decoder.
    pub lacing: Vec<u8>,
    /// Offset of the page body in the source.
    pub body_at: usize,
    /// Total page size.
    pub len: usize,
}

impl Page {
    /// Number of packet length entries, including a continued tail.
    pub fn np(&self) -> usize {
        self.np
    }

    /// Length of packet `i`, including a continued tail.
    pub fn plen(&self, i: usize) -> usize {
        if !self.lengths.is_empty() {
            self.lengths[i]
        } else if i < self.packets.len() {
            self.packets[i]
        } else {
            self.partial
        }
    }

    /// Set the length of packet `i`.
    pub fn set_plen(&mut self, i: usize, len: usize) {
        if self.lengths.is_empty() {
            self.lengths = (0..self.np).map(|k| self.plen(k)).collect();
        }
        self.lengths[i] = len;
    }

    /// Rebuild the lacing values from the packet lengths.
    pub fn pack_lacing(&mut self) -> Option<()> {
        let mut lace = Vec::new();
        let np = self.np();
        for i in 0..np {
            let mut v = self.plen(i);
            while v >= MAX_SEGMENTS {
                lace.push(MAX_SEGMENTS as u8);
                v -= MAX_SEGMENTS;
            }
            if !(self.tail && i == np - 1) {
                lace.push(v as u8);
            } else if v != 0 {
                return None;
            }
        }
        if lace.len() > MAX_SEGMENTS {
            return None;
        }
        self.lacing = lace;
        Some(())
    }
}

fn crc_byte(mut c: u32, b: u8) -> u32 {
    c ^= u32::from(b) << 24;
    for _ in 0..8 {
        c = if c & 0x8000_0000 != 0 {
            (c << 1) ^ 0x04c1_1db7
        } else {
            c << 1
        };
    }
    c
}

fn crc_run(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c = crc_byte(c, b);
    }
    c
}

/// Ogg page CRC (`ogg_crc_page`).
pub fn crc_page(page: &[u8]) -> u32 {
    if page.len() < 26 {
        return 0;
    }
    let c = crc_run(0, &page[..22]);
    let c = crc_run(c, &[0, 0, 0, 0]);
    crc_run(c, &page[26..])
}

/// Whether a complete page carries a valid CRC.
pub fn crc_ok(page: &[u8]) -> bool {
    page.len() >= HEADER_MIN
        && u32::from_le_bytes(page[22..26].try_into().unwrap()) == crc_page(page)
}

/// Serialise a page header and body, fixing the CRC (`ogg_wrap`).
pub fn write_page(page: &Page, body: &[u8]) -> Option<Vec<u8>> {
    let nseg = page.lacing.len();
    if nseg > MAX_SEGMENTS {
        return None;
    }
    let mut out = vec![0u8; HEADER_MIN + nseg + body.len()];
    out[..4].copy_from_slice(b"OggS");
    out[4] = 0;
    out[5] = page.kind;
    out[6..14].copy_from_slice(&page.granule.to_le_bytes());
    out[14..18].copy_from_slice(&page.serial.to_le_bytes());
    out[18..22].copy_from_slice(&page.sequence.to_le_bytes());
    out[26] = nseg as u8;
    out[HEADER_MIN..HEADER_MIN + nseg].copy_from_slice(&page.lacing);
    out[HEADER_MIN + nseg..].copy_from_slice(body);
    let c = crc_page(&out);
    out[22..26].copy_from_slice(&c.to_le_bytes());
    Some(out)
}

/// Parse one Ogg page at the start of `data`.
pub fn parse(data: &[u8]) -> Option<Page> {
    if data.len() < HEADER_MIN || &data[..4] != b"OggS" || data[4] != 0 {
        return None;
    }
    let kind = data[5];
    let granule = u64::from_le_bytes(data[6..14].try_into().ok()?);
    let serial = u32::from_le_bytes(data[14..18].try_into().ok()?);
    let sequence = u32::from_le_bytes(data[18..22].try_into().ok()?);
    let nseg = data[26] as usize;
    let lace_at = HEADER_MIN;
    let body_at = lace_at + nseg;
    if data.len() < body_at {
        return None;
    }
    let mut packets = Vec::new();
    let mut current = 0usize;
    for &lace in &data[lace_at..body_at] {
        current += lace as usize;
        if lace < 255 {
            packets.push(current);
            current = 0;
        }
    }
    let body_len: usize = data[lace_at..body_at].iter().map(|&v| v as usize).sum();
    let len = body_at + body_len;
    if data.len() < len {
        return None;
    }
    Some(Page {
        kind,
        granule,
        serial,
        sequence,
        tail: current != 0,
        partial: current,
        np: packets.len() + usize::from(current != 0),
        lengths: Vec::new(),
        lacing: Vec::new(),
        packets,
        body_at,
        len,
    })
}

/// Whether packet `index` is complete within its page.
pub fn whole(page: &Page, index: usize) -> bool {
    !(index == 0 && page.kind & 1 != 0) && !(index + 1 == page.np() && page.tail)
}

use crate::model::{Model, ModelCfg};
use blr_core::rc::{Decoder, Encoder};

const FGC: [ModelCfg; 7] = [
    ModelCfg {
        depth: 3,
        sgn: 0,
        shist: 0,
        freeze: 2,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 2,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 1,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 2,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 2,
        freeze: 8,
        bank: 0,
        order: 2,
    },
    ModelCfg {
        depth: 3,
        sgn: 0,
        shist: 0,
        freeze: 8,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 4,
        sgn: 0,
        shist: 0,
        freeze: 32,
        bank: 1,
        order: 0,
    },
];

const CTCFG: ModelCfg = ModelCfg {
    depth: 5,
    sgn: 0,
    shist: 0,
    freeze: 32,
    bank: 1,
    order: 0,
};

/// Ogg page header model (`ogg_hdr` in `src/fmt/ogg.c`).
pub struct OggHdr {
    f: [Model; 7],
    ct: Model,
    tl: u16,
    dp: [u16; 2],
    dh: u8,
    cum: u32,
}

impl Default for OggHdr {
    fn default() -> Self {
        Self::new()
    }
}

impl OggHdr {
    /// Create the header model.
    pub fn new() -> Self {
        let f = std::array::from_fn(|i| Model::new(FGC[i]));
        Self {
            f,
            ct: Model::new(CTCFG),
            tl: 0x8000,
            dp: [0x8000; 2],
            dh: 0,
            cum: 0,
        }
    }

    /// Reset per-link state.
    pub fn reset(&mut self) {
        for m in &mut self.f {
            m.reset();
        }
        self.ct.reset();
        self.dh = 0;
        self.cum = 0;
    }

    /// Encode the page continuation spill length.
    pub fn encode_cont(&mut self, e: &mut Encoder, spill: u32) {
        self.ct.encode(e, spill);
    }

    /// Decode the page continuation spill length.
    pub fn decode_cont(&mut self, d: &mut Decoder<'_>) -> u32 {
        self.ct.decode(d)
    }

    /// Code a stream serial with the page-header serial model.
    pub fn encode_serial(&mut self, e: &mut Encoder, serial: u32) {
        self.f[3].encode(e, serial);
    }

    /// Decode a stream serial with the page-header serial model.
    pub fn decode_serial(&mut self, d: &mut Decoder<'_>) -> u32 {
        self.f[3].decode(d)
    }

    /// Advance the granule cursor.
    pub fn step(&mut self, samples: u32) {
        self.cum = self.cum.wrapping_add(samples);
    }

    /// Encode one page header.
    pub fn encode_page(&mut self, e: &mut Encoder, page: &Page, first: bool, df: &[bool]) {
        let kind = if first { page.kind & !2 } else { page.kind };
        self.f[0].encode(e, u32::from(kind));
        let glo = page.granule as u32;
        let ghi = (page.granule >> 32) as u32;
        self.f[1].encode(e, glo.wrapping_sub(self.cum));
        self.f[2].encode(e, ghi);
        self.f[3].encode(e, page.serial);
        self.f[4].encode(e, page.sequence);
        let np = page.np();
        self.f[5].encode(e, np as u32);
        if np != 0 {
            e.encode_bit(&mut self.tl, page.tail);
        }
        for (i, &bit) in df.iter().enumerate().take(np) {
            if whole(page, i) {
                e.encode_bit(&mut self.dp[self.dh as usize], bit);
                self.dh = u8::from(bit);
                if bit {
                    continue;
                }
            }
            self.f[6].encode(e, page.plen(i) as u32);
        }
    }

    /// Decode one page header; returns the number of audio-length packets.
    pub fn decode_page(
        &mut self,
        d: &mut Decoder<'_>,
        page: &mut Page,
        first: bool,
        df: &mut [bool],
    ) -> usize {
        let mut n = 0usize;
        page.kind = self.f[0].decode(d) as u8;
        if first {
            page.kind |= 2;
        }
        page.granule = u64::from(self.f[1].decode(d).wrapping_add(self.cum))
            | (u64::from(self.f[2].decode(d)) << 32);
        page.serial = self.f[3].decode(d);
        page.sequence = self.f[4].decode(d);
        let np = self.f[5].decode(d) as usize;
        page.np = np;
        page.tail = np != 0 && d.decode_bit(&mut self.tl);
        page.packets.clear();
        page.partial = 0;
        page.lengths = vec![0; np];
        for (i, slot) in df.iter_mut().enumerate().take(np) {
            *slot = false;
            if whole(page, i) {
                *slot = d.decode_bit(&mut self.dp[self.dh as usize]);
                self.dh = u8::from(*slot);
                if *slot {
                    n += 1;
                    continue;
                }
            }
            let plen = self.f[6].decode(d) as usize;
            if page.tail && i + 1 == np {
                page.partial = plen;
            } else {
                page.packets.push(plen);
            }
            page.lengths[i] = plen;
        }
        if n == 0 {
            let _ = page.pack_lacing();
        }
        n
    }
}
