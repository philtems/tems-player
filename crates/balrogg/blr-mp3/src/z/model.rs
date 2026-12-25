// SPDX-License-Identifier: GPL-3.0-only

//! Frame orchestration and ancillary/main-data-gap models (`zmframe.c`).

#![allow(clippy::needless_range_loop)]

use crate::z::coef::{CoefModel, FlatCtr, ZcState};
use crate::z::frame::{
    granule_regions, hdr_bitrate, hdr_channels, hdr_granules, hdr_mode, hdr_mode_ext, hdr_mpeg1,
    hdr_padding, header_bytes, mp3_frame_bytes, mp3_header_valid, part2_3_total, Mp3Frame,
    MP3_LINES,
};
use crate::z::part23::{part23_model_code, Part23Model};
use crate::z::rates::{RATES_W20, RATES_W28, RATES_W40};
use crate::z::rc::{code_bit, code_tree_lt, counters_init, Ctr, Rc};
use crate::z::scf::{lsf_scf_model_code, scf_model_code, LsfModel, ScfModel};
use crate::z::side::{side_model_code, SideModel};
use crate::z::tables::MP3_HUFF_DIMS;

const ANC_LEN_BITS: i32 = 11;
const ANC_MAX_BYTES: i32 = 0x7a2;
const ANC_LAST_POS: usize = 127;
const ANC_HIST_MASK: u32 = 0x7f;
const MDB_BITS: i32 = 9;
const FREE_MAX_BYTES: i32 = 1441;
const Z_CTR: Ctr = Ctr { p: 0, n: 0 };

struct MdbModel {
    mispredicted: Ctr,
    value: [Ctr; 512],
}

struct AncState {
    anc: [u8; 0x1000],
    anc_bits: i32,
    anc_bits_expected: i32,
    prev_main_bits: i32,
    anc_parity: i32,
    anc_ready: [u8; 128],
    anc_bit: Box<[[[[Ctr; 128]; 2]; 8]]>,
    anc_len: Box<[Ctr]>,
    anc_len_same: Ctr,
    mdb: MdbModel,
}

impl AncState {
    fn new() -> Self {
        let mut a = Self {
            anc: [0; 0x1000],
            anc_bits: -1,
            anc_bits_expected: -1,
            prev_main_bits: -1,
            anc_parity: 0,
            anc_ready: [0; 128],
            anc_bit: vec![[[[Z_CTR; 128]; 2]; 8]; 128].into_boxed_slice(),
            anc_len: vec![Z_CTR; 0x800].into_boxed_slice(),
            anc_len_same: Z_CTR,
            mdb: MdbModel {
                mispredicted: Z_CTR,
                value: [Z_CTR; 512],
            },
        };
        counters_init(a.anc_bit.flatten_mut());
        counters_init(a.anc_len.flatten_mut());
        counters_init(std::slice::from_mut(&mut a.anc_len_same));
        counters_init(std::slice::from_mut(&mut a.mdb.mispredicted));
        counters_init(a.mdb.value.flatten_mut());
        a
    }

    fn code_length(&mut self, rc: &mut Rc<'_>, in_resync: bool) {
        let whole_gap = self.anc_bits_expected == self.anc_bits && !in_resync;
        if code_bit(rc, &mut self.anc_len_same, whole_gap, &RATES_W28, 16) {
            self.anc_bits = self.anc_bits_expected;
        } else {
            let bytes = code_tree_lt(
                rc,
                &mut self.anc_len,
                ANC_LEN_BITS,
                (self.anc_bits / 8) as u32,
                ANC_MAX_BYTES,
                &RATES_W28,
                16,
            );
            self.anc_bits =
                (bytes * 8) as i32 + (((-(self.prev_main_bits as i64) as u32) & 7) as i32);
        }
    }

    fn code_bits(&mut self, rc: &mut Rc<'_>) {
        let parity = self.anc_parity as usize;
        let mut hist = 0usize;
        for i in 0..self.anc_bits {
            let pos = ((i / 8) as usize).min(ANC_LAST_POS);
            let b = (i % 8) as usize;
            let byte = (i / 8) as usize;
            if self.anc_ready[pos] == 0 {
                counters_init(self.anc_bit[pos].flatten_mut());
                self.anc_ready[pos] = 1;
            }
            let prior = if i >= 8 {
                Some(self.anc_bit[pos - 1][b][parity][hist])
            } else {
                None
            };
            let c = &mut self.anc_bit[pos][b][parity][hist];
            if let Some(p) = prior {
                if c.n == 1 {
                    *c = p;
                }
            }
            let bit = code_bit(rc, c, (self.anc[byte] >> (7 - b)) & 1 != 0, &RATES_W20, 16);
            self.anc[byte] = (self.anc[byte] & !(0x80u8 >> b)) | (u8::from(bit) << (7 - b));
            hist = ((hist * 2 + usize::from(bit)) as u32 & ANC_HIST_MASK) as usize;
        }
    }

    fn code(&mut self, rc: &mut Rc<'_>, in_resync: bool) {
        if self.prev_main_bits < 0 {
            self.anc_bits = -1;
            return;
        }
        self.code_length(rc, in_resync);
        if self.anc_bits > 0 {
            self.code_bits(rc);
            self.anc_parity ^= self.anc_bits & 1;
        }
    }

    fn mdb_code(&mut self, rc: &mut Rc<'_>, frame: &mut Mp3Frame) -> i32 {
        let gap = self.anc_bits_expected;
        let mut mdb = if gap == -1 {
            0
        } else {
            (((gap as u32).wrapping_sub(self.anc_bits as u32)) / 8) as i32
        };
        if code_bit(
            rc,
            &mut self.mdb.mispredicted,
            mdb != frame.main_data_begin,
            &RATES_W28,
            16,
        ) {
            mdb = code_tree_lt(
                rc,
                &mut self.mdb.value,
                MDB_BITS,
                frame.main_data_begin as u32,
                1 << MDB_BITS,
                &RATES_W28,
                16,
            ) as i32;
        }
        frame.main_data_begin = mdb;
        frame.main_data_begin_used = mdb;
        mdb
    }
}

/// Complete frame model state (`model` in C).
pub struct Model {
    /// Current frame.
    pub frame: Mp3Frame,
    /// Set when a decoded frame fails validation.
    pub bad: bool,
    pub(crate) zc: ZcState,
    side: SideModel,
    scf: ScfModel,
    lsf: LsfModel,
    coef: CoefModel,
    part23: Part23Model,
    anc: AncState,
    free_bytes: i32,
    in_resync: bool,
}

impl Model {
    /// Create a frame model for a `z` configuration.
    pub fn new(opt: u32, kshift: i32, nzshift: i32) -> Self {
        Self {
            frame: Mp3Frame::default(),
            bad: false,
            zc: ZcState::new(opt, kshift, nzshift),
            side: SideModel::new(),
            scf: ScfModel::new(),
            lsf: LsfModel::new(),
            coef: CoefModel::new(),
            part23: Part23Model::new(),
            anc: AncState::new(),
            free_bytes: 0,
            in_resync: false,
        }
    }

    /// Update the resynchronisation state from the frame reader.
    pub fn set_in_resync(&mut self, v: bool) {
        self.in_resync = v;
    }

    /// Free-format frame size.
    pub fn free_bytes(&self) -> i32 {
        self.free_bytes
    }

    /// Set the free-format frame size used by the encoder.
    pub fn set_free_bytes(&mut self, v: i32) {
        self.free_bytes = v;
    }

    /// Set the ancillary bytes of the current frame.
    pub fn set_ancillary(&mut self, bytes: &[u8]) {
        self.set_ancillary_bits(bytes, bytes.len() as i32 * 8);
    }

    /// Set ancillary bytes with an explicit bit count.
    pub fn set_ancillary_bits(&mut self, bytes: &[u8], bits: i32) {
        let n = bytes.len().min(self.anc.anc.len());
        self.anc.anc[..n].copy_from_slice(&bytes[..n]);
        self.anc.anc_bits = if bits < 0 { -1 } else { bits };
    }

    /// Ancillary bytes and bit count.
    pub fn ancillary(&self) -> (&[u8], i32) {
        let n = (self.anc.anc_bits.max(0) as usize)
            .div_ceil(8)
            .min(self.anc.anc.len());
        (&self.anc.anc[..n], self.anc.anc_bits)
    }

    /// Code trailing ancillary bits and reset the gap state.
    pub fn anc_trailing(&mut self, rc: &mut Rc<'_>) {
        self.anc.code(rc, self.in_resync);
        self.anc.prev_main_bits = -1;
        self.anc.anc_parity = 0;
    }

    /// Coder state, for callers that need the previous scalefactors.
    pub fn zc(&self) -> &ZcState {
        &self.zc
    }

    fn model_frame_bytes(&self, h: u32) -> i32 {
        if hdr_bitrate(h) != 0 {
            mp3_frame_bytes(h)
        } else {
            self.free_bytes + i32::from(hdr_padding(h) != 0)
        }
    }

    fn check_header(&self) -> bool {
        let h = self.frame.header;
        if !mp3_header_valid(h) || (hdr_bitrate(h) == 0 && self.free_bytes > FREE_MAX_BYTES) {
            return false;
        }
        self.model_frame_bytes(h) >= header_bytes(h)
    }

    fn table_max(t: usize) -> i32 {
        if t == 0 {
            return 0;
        }
        let d = MP3_HUFF_DIMS[t];
        if d[2] != 0 {
            15 + (1 << d[2]) - 1
        } else {
            i32::from(d[0]) - 1
        }
    }

    fn check_spectrum(&self) -> bool {
        let f = &self.frame;
        let ngr = hdr_granules(f.header) as usize;
        let nch = hdr_channels(f.header) as usize;
        for gr in 0..ngr {
            for ch in 0..nch {
                let g = &f.gr[gr][ch];
                let co = &f.coef[gr][ch];
                let r = granule_regions(f.header, g);
                let bound = [0, r.end0, r.end1, r.big_end];
                if g.window_switching == 0 && g.region0_count + 2 + g.region1_count > 22 {
                    return false;
                }
                for k in 0..3usize {
                    let t = g.table_select[k] as usize;
                    let mx = Self::table_max(t);
                    if t == 4 || t == 14 {
                        return false;
                    }
                    let mut i = bound[k];
                    while i < bound[k + 1] {
                        if i32::from(co[i as usize]) > mx || i32::from(co[i as usize]) < -mx {
                            return false;
                        }
                        i += 1;
                    }
                }
                let mut i = r.big_end;
                while i < MP3_LINES as i32 {
                    if co[i as usize] > 1 || co[i as usize] < -1 {
                        return false;
                    }
                    i += 1;
                }
            }
        }
        true
    }

    fn check_layout(&self) -> bool {
        let f = &self.frame;
        let h = f.header;
        if hdr_mpeg1(h) == 0 && f.main_data_begin > 0xff {
            return false;
        }
        if f.raw != 0 {
            return true;
        }
        let mut total = 0;
        for i in 0..hdr_granules(h) as usize {
            for j in 0..hdr_channels(h) as usize {
                let n = f.gr[i][j].part2_3_length;
                if !(0..=0xfff).contains(&n) {
                    return false;
                }
                total += n;
            }
        }
        total <= (self.model_frame_bytes(h) - header_bytes(h) + f.main_data_begin_used) * 8
    }

    fn dup_allowed(&self, gr: usize) -> bool {
        let f = &self.frame;
        let h = f.header;
        let a = &f.gr[gr][0];
        let b = &f.gr[gr][1];
        if hdr_channels(h) != 2 || (hdr_mode(h) == 1 && hdr_mode_ext(h) != 0) {
            return false;
        }
        if a.scalefac_compress != b.scalefac_compress
            || a.window_switching != b.window_switching
            || a.block_type != b.block_type
            || a.mixed_block != b.mixed_block
            || (hdr_mpeg1(h) != 0 && a.preflag != b.preflag)
            || a.scalefac_scale != b.scalefac_scale
        {
            return false;
        }
        if gr == 1 && hdr_mpeg1(h) != 0 {
            for i in 0..4 {
                if f.scfsi[0][i] != f.scfsi[1][i] {
                    return false;
                }
            }
        }
        true
    }

    fn dup_same(&self, gr: usize) -> bool {
        let f = &self.frame;
        let a = &f.gr[gr][0];
        let b = &f.gr[gr][1];
        f.scalefac[gr][0] == f.scalefac[gr][1]
            && f.coef[gr][0] == f.coef[gr][1]
            && a.big_values == b.big_values
            && a.region0_count == b.region0_count
            && a.region1_count == b.region1_count
            && a.table_select == b.table_select
    }

    fn dup_code(&mut self, rc: &mut Rc<'_>) {
        let ngr = hdr_granules(self.frame.header) as usize;
        for i in 0..ngr {
            self.zc.dup[i] = false;
            if !self.dup_allowed(i) {
                continue;
            }
            let same = !rc.is_decoding() && self.dup_same(i);
            let last = self.zc.dup_last as usize;
            self.zc.dup[i] = code_bit(rc, &mut self.zc.dup_flag[last], same, &RATES_W40, 16);
            self.zc.dup_last = i32::from(self.zc.dup[i]);
        }
    }

    fn frame_gap(&self, mdb: i32) -> i32 {
        let h = self.frame.header;
        let bytes = self.model_frame_bytes(h) - header_bytes(h) + mdb;
        bytes * 8 - part2_3_total(&self.frame)
    }

    /// Code one complete frame (`model_code_frame`).
    pub fn code_frame(&mut self, rc: &mut Rc<'_>) {
        if rc.is_decoding() {
            self.frame = Mp3Frame::default();
        }
        side_model_code(
            &mut self.frame,
            rc,
            &mut self.zc,
            &mut self.side,
            &mut self.free_bytes,
        );
        if rc.is_decoding() && !self.check_header() {
            self.bad = true;
            return;
        }
        self.dup_code(rc);
        if hdr_mpeg1(self.frame.header) != 0 {
            scf_model_code(&mut self.frame, rc, &mut self.zc, &mut self.scf);
        } else {
            lsf_scf_model_code(&mut self.frame, rc, &mut self.zc, &mut self.lsf);
        }
        self.coef.code(&mut self.frame, rc, &mut self.zc);
        if rc.is_decoding() && !self.check_spectrum() {
            self.bad = true;
            return;
        }
        part23_model_code(&mut self.frame, rc, &mut self.part23);
        self.anc.code(rc, self.in_resync);
        self.anc.prev_main_bits = part2_3_total(&self.frame);
        let mdb = self.anc.mdb_code(rc, &mut self.frame);
        if rc.is_decoding() && !self.check_layout() {
            self.bad = true;
            return;
        }
        self.anc.anc_bits_expected = self.frame_gap(mdb);
    }
}
