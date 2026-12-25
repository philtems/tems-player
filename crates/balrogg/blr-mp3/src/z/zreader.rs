// SPDX-License-Identifier: GPL-3.0-only

//! Sliding-window MP3 frame reader (`zread.c`).

#![allow(clippy::needless_range_loop)]

use crate::header::Header;
use crate::z::bits::{rd32le, BitReader, BitWriter, BITBUF_GUARD, BITBUF_HALF, BITBUF_SIZE};
use crate::z::frame::{
    hdr_bitrate, hdr_no_crc, hdr_padding, mp3_frame_bytes, mp3_header_valid, mp3_side_info_bytes,
    part2_3_total, Mp3Frame, MP3_CRC_BYTES, MP3_HEADER_BYTES,
};
use crate::z::maindata::mp3_code_main_data;
use crate::z::sideinfo::mp3_code_side_info;

const FREE_MAX_BYTES: i32 = 1441;
const FREE_SAME_MASK: u32 = 0xfffe_fc00;

fn rd32be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub(crate) fn mp3_crc8(mut c: u32, v: u32) -> u32 {
    for b in (0..8).rev() {
        let x = (c >> 15 ^ v >> b) & 1;
        c = (c << 1) & 0xffff;
        if x != 0 {
            c ^= 0x8005;
        }
    }
    c
}

pub(crate) fn mp3_crc(h: u32, side: &[u8]) -> u32 {
    let mut c = mp3_crc8(mp3_crc8(0xffff, (h >> 8) & 0xff), h & 0xff);
    for &b in side.iter().rev() {
        c = mp3_crc8(c, u32::from(b));
    }
    c
}

/// Sliding-window frame reader.
pub struct FrameReader<'a> {
    data: &'a [u8],
    /// Bytes consumed from the input.
    pos: usize,
    /// Current bstream cursor.
    bs_pos: usize,
    br: BitReader,
    /// Last decoded frame.
    pub frame: Mp3Frame,
    free_bytes: i32,
    in_resync: bool,
    raw_bits: i32,
    main_end: i32,
    anc: [u8; 0x1000],
    anc_bits: i32,
    anc_bits_expected: i32,
    frame_at: usize,
    ancillary: Vec<u8>,
}

impl<'a> FrameReader<'a> {
    /// Create a reader over an MP3 byte stream.
    pub fn new(data: &'a [u8]) -> Self {
        let mut br = BitReader::new();
        br.top = BITBUF_SIZE;
        br.bitpos = 0;
        br.frame_bits = 0;
        Self {
            data,
            pos: 0,
            bs_pos: 0,
            br,
            frame: Mp3Frame::default(),
            free_bytes: 0,
            in_resync: true,
            raw_bits: 0,
            main_end: -1,
            anc: [0; 0x1000],
            anc_bits: -1,
            anc_bits_expected: -1,
            frame_at: 0,
            ancillary: Vec::new(),
        }
    }

    fn fetch_byte(&mut self, zero_at_eof: bool) -> bool {
        let mut c: i32 = -1;
        if self.pos < self.data.len() {
            self.pos += 1;
            if self.bs_pos < self.data.len() {
                c = i32::from(self.data[self.bs_pos]);
                self.bs_pos += 1;
            }
        }
        if c == -1 {
            if !zero_at_eof {
                return true;
            }
            c = 0;
        }
        if self.br.top == 0 {
            self.br.mem.copy_within(
                BITBUF_GUARD..BITBUF_GUARD + BITBUF_HALF,
                BITBUF_GUARD + BITBUF_HALF,
            );
            self.br.top = BITBUF_HALF;
        }
        self.br.top -= 1;
        self.br.mem[BITBUF_GUARD + self.br.top] = c as u8;
        self.br.frame_bits += 8;
        self.br.bitpos += 8;
        false
    }

    fn fetch_bytes(&mut self, mut n: i32) {
        while n > 0 {
            let mut k = n.min((self.data.len() - self.pos) as i32);
            k = k.min((self.data.len() - self.bs_pos) as i32);
            k = k.min(self.br.top as i32);
            if k <= 0 || self.br.top == 0 {
                self.fetch_byte(true);
                n -= 1;
                continue;
            }
            for i in 0..k as usize {
                self.br.mem[BITBUF_GUARD + self.br.top - 1 - i] = self.data[self.bs_pos + i];
            }
            self.bs_pos += k as usize;
            self.pos += k as usize;
            self.br.top -= k as usize;
            self.br.frame_bits += 8 * k;
            self.br.bitpos += 8 * k;
            n -= k;
        }
    }

    fn unfetch(&mut self, k: i32) {
        if k <= 0 {
            return;
        }
        self.br.top += k as usize;
        self.br.bitpos -= k * 8;
        self.br.frame_bits -= k * 8;
        if self.main_end >= 0 {
            self.main_end -= k * 8;
        }
        self.pos = self.pos.saturating_sub(k as usize);
        self.bs_pos = self.bs_pos.saturating_sub(k as usize);
    }

    fn need_bits(&mut self, nbits: i32) -> bool {
        while self.br.bitpos < nbits {
            if self.fetch_byte(false) {
                return true;
            }
        }
        false
    }

    fn base(&self) -> usize {
        BITBUF_GUARD + self.br.top
    }

    fn save_ancillary(&mut self, to: i32) {
        self.save_ancillary_at(0, to);
    }

    fn save_ancillary_at(&mut self, base_off: i32, to: i32) {
        let from = self.main_end;
        if from < 0 {
            return;
        }
        self.anc_bits = from - to;
        let base = self.base().wrapping_add(base_off.max(0) as usize);
        let mut i = 0i32;
        while i * 8 <= from - to {
            // Match the C reader: the final partial chunk overlaps the byte
            // before the ancillary region, so `pos` can be negative.
            let pos = from - 8 - i * 8;
            let at = base as i64 + (pos >> 3) as i64;
            if at < 0 {
                break;
            }
            let at = at as usize;
            if at + 4 > self.br.mem.len() {
                break;
            }
            self.anc[i as usize] = (rd32le(&self.br.mem, at) >> (pos & 7)) as u8;
            i += 1;
        }
    }

    fn free_frame_bytes(&self, h: u32, at: usize, min_bytes: i32) -> i32 {
        let pad = hdr_padding(h) as i32;
        let mut last = self.free_bytes;
        let n = (self.data.len() - at) as i32;
        if last < min_bytes {
            last = 0;
        }
        if last > 0
            && last + pad + 4 <= n
            && (rd32be(self.data, at + (last + pad) as usize) & FREE_SAME_MASK)
                == (h & FREE_SAME_MASK)
        {
            return last;
        }
        let mut d = min_bytes;
        while d + 4 <= n && d <= FREE_MAX_BYTES + pad {
            if (rd32be(self.data, at + d as usize) & FREE_SAME_MASK) == (h & FREE_SAME_MASK)
                && d - pad >= min_bytes
            {
                return d - pad;
            }
            d += 1;
        }
        last
    }

    fn skip_byte(&mut self, start_bits: i32) -> i32 {
        self.save_ancillary_at(self.br.frame_bits / 8, start_bits);
        self.main_end = -1;
        self.br.frame_bits -= 8;
        self.br.bitpos = self.br.frame_bits;
        if self.br.frame_bits < 0 {
            return 1;
        }
        self.in_resync = true;
        i32::from(self.br.mem[self.base() + self.br.frame_bits as usize / 8]) - 0x100
    }

    /// Read the next frame. Returns `0` for a frame, `1` for EOF, or a
    /// negative literal byte (`byte - 0x100`).
    pub fn read_frame(&mut self) -> i32 {
        let start_bits = self.br.bitpos;
        let hdr_len = self.read_header_side_info();
        if hdr_len == 0 {
            return self.skip_byte(start_bits);
        }
        let main_bytes = self.model_frame_bytes(self.frame.header) - hdr_len;
        self.drop_header(hdr_len);
        self.unfetch(self.br.bitpos / 8 - main_bytes);
        if self.br.bitpos < main_bytes * 8 {
            self.fetch_bytes((main_bytes * 8 - self.br.bitpos + 7) / 8);
        }
        if self.main_end >= 0 {
            self.main_end += main_bytes * 8;
        }
        let main_start = self.read_main_data(main_bytes);
        self.save_ancillary(main_start);
        self.main_end = self.br.bitpos;
        self.br.bitpos = 0;
        self.br.frame_bits = 0;
        self.in_resync = false;
        self.save_frame_ancillary();
        0
    }

    fn model_frame_bytes(&self, h: u32) -> i32 {
        if hdr_bitrate(h) != 0 {
            mp3_frame_bytes(h)
        } else {
            self.free_bytes + hdr_padding(h) as i32
        }
    }

    fn read_header_side_info(&mut self) -> i32 {
        if self.need_bits(MP3_HEADER_BYTES * 8) {
            return 0;
        }
        let at = self.pos as i64 - i64::from(self.br.bitpos / 8);
        self.frame_at = at.max(0) as usize;
        self.br.bitpos -= MP3_HEADER_BYTES * 8;
        let base = self.base();
        let h = rd32le(&self.br.mem, base + (self.br.bitpos / 8) as usize);
        self.frame.header = h;
        if !mp3_header_valid(h) {
            return 0;
        }
        let crc_len = if hdr_no_crc(h) != 0 { 0 } else { MP3_CRC_BYTES };
        let side_len = mp3_side_info_bytes(h);
        if hdr_bitrate(h) == 0 {
            let n =
                self.free_frame_bytes(h, at.max(0) as usize, MP3_HEADER_BYTES + crc_len + side_len);
            if n == 0 {
                return 0;
            }
            self.free_bytes = n;
        }
        if self.need_bits((crc_len + side_len) * 8) {
            return 0;
        }
        if crc_len != 0 {
            let crc = self.br.read(crc_len * 8);
            let at = self.base() as i32 + self.br.bitpos / 8 - side_len;
            self.frame.crc_computed =
                mp3_crc(h, &self.br.mem[at as usize..(at + side_len) as usize]) as u16;
            if crc != u32::from(self.frame.crc_computed) {
                return 0;
            }
        }
        self.frame.raw = 0;
        let mut bw = BitWriter::new();
        if mp3_code_side_info(&mut self.frame, true, &mut self.br, &mut bw) {
            return 0;
        }
        MP3_HEADER_BYTES + crc_len + side_len
    }

    fn drop_header(&mut self, hdr_len: i32) {
        let len = self.br.bitpos / 8;
        let base = self.base();
        self.br
            .mem
            .copy_within(base..base + len as usize, base + hdr_len as usize);
        self.br.top += hdr_len as usize;
    }

    fn make_raw(&mut self) {
        let f = &mut self.frame;
        f.raw = 1;
        f.main_data_begin_used = 0;
        for i in 0..2 {
            for j in 0..2 {
                f.gr[i][j].raw_part2_3_length = f.gr[i][j].part2_3_length;
                f.gr[i][j].part2_3_length = 0;
            }
        }
    }

    fn read_main_data(&mut self, main_bytes: i32) -> i32 {
        self.frame.main_data_begin_used = if self.in_resync {
            0
        } else {
            self.frame.main_data_begin
        };
        let slot_start = self.br.bitpos;
        let main_start = self.br.bitpos + self.frame.main_data_begin_used * 8;
        self.br.bitpos = main_start;
        for i in 0..2 {
            for j in 0..2 {
                self.frame.coef[i][j] = [0; crate::z::frame::MP3_LINES];
            }
        }
        let missing = self.frame.main_data_begin >= 1 && self.in_resync;
        let too_long =
            (main_bytes + self.frame.main_data_begin_used) * 8 < part2_3_total(&self.frame);
        let overlaps = self.main_end >= 0 && main_start > self.main_end;
        let mut bw = BitWriter::new();
        if !missing && !too_long && !overlaps {
            let err = mp3_code_main_data(&mut self.frame, true, &mut self.br, &mut bw);
            if err == 0 {
                return main_start;
            }
        }
        self.raw_bits += part2_3_total(&self.frame);
        self.make_raw();
        self.br.bitpos = slot_start;
        slot_start
    }

    fn save_frame_ancillary(&mut self) {
        self.ancillary.clear();
        let Some(hdr) = Header::parse(self.frame.header, self.free_bytes.max(0) as u32) else {
            return;
        };
        let fbytes = hdr.fbytes as usize;
        let hbytes = hdr.hbytes as usize;
        if fbytes < hbytes || self.frame_at + fbytes > self.data.len() {
            return;
        }
        let main_len = fbytes - hbytes;
        let used = ((part2_3_total(&self.frame) + 7) / 8) as usize;
        let anc_len = main_len.saturating_sub(used);

        if anc_len != 0 {
            self.ancillary =
                self.data[self.frame_at + fbytes - anc_len..self.frame_at + fbytes].to_vec();
        }
    }

    /// Input offset of the frame just read.
    pub fn frame_at(&self) -> usize {
        self.frame_at
    }

    /// Ancillary bytes of the frame just read.
    pub fn ancillary(&self) -> &[u8] {
        &self.ancillary
    }

    /// Number of raw bytes discarded so far.
    pub fn raw_bits(&self) -> i32 {
        self.raw_bits
    }

    /// Expected ancillary bit count for the next frame.
    pub fn anc_bits_expected(&self) -> i32 {
        self.anc_bits_expected
    }

    /// Current ancillary bytes.
    pub fn anc(&self) -> &[u8; 0x1000] {
        &self.anc
    }

    /// Free-format frame payload size.
    pub fn free_bytes(&self) -> i32 {
        self.free_bytes
    }

    /// Current ancillary bit count.
    pub fn anc_bits(&self) -> i32 {
        self.anc_bits
    }

    /// Set the expected ancillary bit count.
    pub fn set_anc_bits_expected(&mut self, v: i32) {
        self.anc_bits_expected = v;
    }

    /// Whether the reader is currently resynchronising over junk bytes.
    pub fn in_resync(&self) -> bool {
        self.in_resync
    }
}
