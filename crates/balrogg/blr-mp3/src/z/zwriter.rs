// SPDX-License-Identifier: GPL-3.0-only

//! Direct MP3 frame writer (single-frame subset of `zwrite.c`).

use crate::header::Header;
use crate::z::bits::{wr32le, BitReader, BitWriter, BITBUF_HALF, OUT_START};
use crate::z::frame::{Mp3Frame, MP3_CRC_BYTES, MP3_HEADER_BYTES};
use crate::z::maindata::mp3_code_main_data;
use crate::z::sideinfo::mp3_code_side_info;
use crate::z::zreader::mp3_crc;

/// Serialise one MPEG frame with its ancillary bytes.
pub fn write_frame(frame: &Mp3Frame, free: u32, ancillary: &[u8]) -> Option<Vec<u8>> {
    let h = frame.header;
    if frame.raw != 0 {
        return None;
    }
    let hdr = Header::parse(h, free)?;
    let fbytes = hdr.fbytes as usize;
    let crc_len = if hdr.crc { MP3_CRC_BYTES as usize } else { 0 };
    let side_len = hdr.sbytes as usize;

    let mut bw = BitWriter::new();
    bw.bitpos = fbytes as i32 * 8;
    let at = (bw.bitpos / 8 - 4) as usize;
    wr32le(&mut bw.buf, at, h);
    bw.bitpos -= MP3_HEADER_BYTES * 8;
    if crc_len != 0 {
        bw.bitpos -= MP3_CRC_BYTES * 8;
    }
    let mut br = BitReader::new();
    if mp3_code_side_info(&mut frame.clone(), false, &mut br, &mut bw) {
        return None;
    }
    if crc_len != 0 {
        let p = (bw.bitpos / 8) as usize;
        let crc = mp3_crc(h, &bw.buf[p..p + side_len]);
        bw.buf[p + side_len..p + side_len + 2].copy_from_slice(&(crc as u16).to_le_bytes());
    }
    if mp3_code_main_data(&mut frame.clone(), false, &mut br, &mut bw) != 0 {
        return None;
    }
    let tail = (bw.bitpos / 8) as usize;
    let n = tail.min(ancillary.len());
    for i in 0..n {
        bw.buf[i] = ancillary[n - 1 - i];
    }
    Some(bw.buf[..fbytes].iter().rev().copied().collect())
}

use crate::z::frame::{hdr_bitrate, hdr_no_crc, hdr_padding};

const MAX_LAG: i32 = 0x2000;
const CLEAR_SPAN: i32 = 0x800;
const RING_MASK: u32 = 511;

#[derive(Clone, Copy)]
struct FrameSlot {
    bytes: [u8; 0x28],
    len: i32,
    main_len: i32,
}

/// Sliding-window frame writer.
pub struct FrameWriter {
    /// Current frame.
    pub frame: Mp3Frame,
    /// Ancillary bytes for the current frame.
    pub anc: [u8; 0x1000],
    /// Ancillary bit count.
    pub anc_bits: i32,
    /// Free-format frame size.
    pub free_bytes: i32,
    bw: BitWriter,
    out: Vec<u8>,
    out_remaining: usize,
    slots: Vec<FrameSlot>,
    slot_head: u32,
    slot_tail: u32,
    bad: bool,
}

impl FrameWriter {
    /// Create a writer for an output of `file_size` bytes.
    pub fn new(file_size: usize) -> Self {
        let mut bw = BitWriter::new();
        bw.bitpos = OUT_START * 8;
        bw.readpos = OUT_START - 1;
        Self {
            frame: Mp3Frame::default(),
            anc: [0; 0x1000],
            anc_bits: -1,
            free_bytes: 0,
            bw,
            out: Vec::with_capacity(file_size),
            out_remaining: file_size,
            slots: vec![
                FrameSlot {
                    bytes: [0; 0x28],
                    len: 0,
                    main_len: 0,
                };
                512
            ],
            slot_head: 0,
            slot_tail: 0,
            bad: false,
        }
    }

    /// Set the ancillary bytes.
    pub fn set_ancillary(&mut self, bytes: &[u8], bits: i32) {
        let n = bytes.len().min(self.anc.len());
        self.anc[..n].copy_from_slice(&bytes[..n]);
        self.anc_bits = bits;
    }

    /// Whether the writer rejected a frame.
    pub fn bad(&self) -> bool {
        self.bad
    }

    /// Number of output bytes produced so far.
    pub fn output_len(&self) -> usize {
        self.out.len()
    }

    /// Append literal bytes between frames.
    pub fn push_literals(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(self.out_remaining);
        self.out_remaining -= n;
        self.out.extend_from_slice(&bytes[..n]);
    }

    fn model_frame_bytes(&self, h: u32) -> i32 {
        if hdr_bitrate(h) != 0 {
            crate::z::frame::mp3_frame_bytes(h)
        } else {
            self.free_bytes + hdr_padding(h) as i32
        }
    }

    fn emit_bytes_at(&mut self, at: usize, n: i32, down: bool) {
        let n = (n as usize).min(self.out_remaining);
        self.out_remaining -= n;
        for i in 0..n {
            let b = if down {
                self.bw.buf[at - i]
            } else {
                self.bw.buf[at + i]
            };
            self.out.push(b);
        }
    }

    fn emit_frame(&mut self) {
        let tail = self.slot_tail as usize;
        let slot = self.slots[tail];
        let n = (slot.len as usize).min(self.out_remaining);
        self.out_remaining -= n;
        self.out.extend_from_slice(&slot.bytes[..n]);
        let at = self.bw.readpos as usize;
        self.emit_bytes_at(at, slot.main_len, true);
        self.bw.readpos -= slot.main_len;
        self.slot_tail = (self.slot_tail + 1) & RING_MASK;
    }

    fn put_ancillary(&mut self, end: i32) {
        if end + self.anc_bits.max(0) > (self.bw.readpos + 1) * 8 {
            self.bad = true;
            return;
        }
        self.bw.bitpos = end + self.anc_bits.max(0);
        let mut i = 0usize;
        while self.bw.bitpos > end {
            let n = (self.bw.bitpos - end).min(8);
            self.bw.put(n, u32::from(self.anc[i]) >> (8 - n));
            i += 1;
        }
    }

    /// Flush all queued frames and ancillary bits.
    pub fn flush_all(&mut self) {
        if self.slot_head != self.slot_tail {
            self.put_ancillary(self.bw.bitpos);
        }
        while self.slot_head != self.slot_tail && !self.bad {
            self.emit_frame();
        }
    }

    fn clear_ahead(&mut self, frame_start: i32) {
        let at = frame_start / 8 - 1 - CLEAR_SPAN;
        if at >= 0 {
            let at = at as usize;
            let end = (at + CLEAR_SPAN as usize + 1).min(self.bw.buf.len());
            self.bw.buf[at..end].fill(0);
        }
    }

    fn put_header_side_info(&mut self, frame_start: i32) -> i32 {
        let h = self.frame.header;
        self.bw.bitpos = frame_start - crate::z::frame::MP3_HEADER_BYTES * 8;
        crate::z::bits::wr32le(&mut self.bw.buf, (self.bw.bitpos / 8) as usize, h);
        let mut hdr_len = crate::z::frame::MP3_HEADER_BYTES;
        if hdr_no_crc(h) == 0 {
            self.bw.bitpos -= crate::z::frame::MP3_CRC_BYTES * 8;
            hdr_len += crate::z::frame::MP3_CRC_BYTES;
        }
        let mut br = BitReader::new();
        let _ = mp3_code_side_info(&mut self.frame, false, &mut br, &mut self.bw);
        let side_len = crate::z::frame::mp3_side_info_bytes(h);
        if hdr_no_crc(h) == 0 {
            let p = (self.bw.bitpos / 8) as usize;
            let crc = crate::z::zreader::mp3_crc(h, &self.bw.buf[p..p + side_len as usize]);
            self.bw.buf[p + side_len as usize..p + side_len as usize + 2]
                .copy_from_slice(&(crc as u16).to_le_bytes());
        }
        hdr_len + side_len
    }

    fn queue_header(&mut self, hdr_len: i32) -> i32 {
        let head = self.slot_head as usize;
        let p = (self.bw.bitpos / 8) as usize;
        let mut slot = self.slots[head];
        for i in 0..hdr_len as usize {
            slot.bytes[hdr_len as usize - 1 - i] = self.bw.buf[p + i];
            self.bw.buf[p + i] = 0;
        }
        slot.len = hdr_len;
        slot.main_len = self.model_frame_bytes(self.frame.header) - hdr_len;
        self.slots[head] = slot;
        self.slot_head = (self.slot_head + 1) & RING_MASK;
        slot.main_len
    }

    fn put_main_data(&mut self, frame_start: i32) {
        let mdb = if self.frame.raw != 0 {
            0
        } else {
            self.frame.main_data_begin_used
        };
        self.put_ancillary(frame_start + mdb * 8);
        if self.frame.raw == 0 && !self.bad {
            let mut br = BitReader::new();
            let _ = crate::z::maindata::mp3_code_main_data(
                &mut self.frame,
                false,
                &mut br,
                &mut self.bw,
            );
        }
    }

    fn emit_complete_frames(&mut self) {
        loop {
            let head = self.slot_head;
            let tail = self.slot_tail;
            let full = ((head + 1) & RING_MASK) == tail;
            let lagging = tail != head && self.bw.readpos + 1 > self.bw.bitpos / 8 + MAX_LAG;
            if !full && !lagging {
                break;
            }
            self.emit_frame();
        }
    }

    fn recentre(&mut self) {
        if self.bw.readpos < BITBUF_HALF as i32 {
            let half = BITBUF_HALF;
            self.bw.buf.copy_within(0..half, half);
            self.bw.bitpos += half as i32 * 8;
            self.bw.readpos += half as i32;
        }
    }

    /// Write the current frame.
    pub fn write_frame(&mut self) {
        let frame_start = self.bw.bitpos;
        self.clear_ahead(frame_start);
        let hdr_len = self.put_header_side_info(frame_start);
        let main_len = self.queue_header(hdr_len);
        self.put_main_data(frame_start);
        self.bw.bitpos = frame_start - main_len * 8;
        self.emit_complete_frames();
        self.recentre();
    }

    /// Consume the output bytes.
    pub fn into_bytes(mut self) -> Vec<u8> {
        self.flush_all();
        self.out
    }
}
