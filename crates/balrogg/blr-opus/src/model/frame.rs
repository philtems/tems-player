#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::if_same_then_else,
    clippy::identity_op,
    clippy::needless_late_init,
    clippy::unnecessary_cast,
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::manual_memcpy
)]
#![allow(missing_docs)]
// SPDX-License-Identifier: GPL-3.0-only

//! Frame/stream model from `src/opus/frame.c`.
//!
//! `om_frame` stores the patch between the libopus-reconstructed packet and
//! the original packet; the operation stream that follows stores the Ogg
//! container metadata. Both are part of the same model range coder.

use super::{Balrogg, NB};

const K_TOC: u64 = 0x1000_0000 << 32;
const K_HDR: u64 = 0x1100_0000 << 32;
const K_NHDR: u64 = 0x1200_0000 << 32;
const K_LEN: u64 = 0x1300_0000 << 32;
const K_TRL: u64 = 0x1500_0000 << 32;
const K_HTYPE: u64 = 0x1700_0000 << 32;
const K_NSEGS: u64 = 0x1800_0000 << 32;
const K_SEQOK: u64 = 0x1900_0000 << 32;
const K_GDOK: u64 = 0x1A00_0000 << 32;
const K_GDELTA: u64 = 0x1B00_0000 << 32;
const K_RAW: u64 = 0x1D00_0000 << 32;
const K_FSLACK: u64 = 0x1E00_0000 << 32;
const K_FBYTE: u64 = 0x1F00_0000 << 32;
const K_LINK: u64 = 0x2000_0000 << 32;
const K_GAPCLS: u64 = 0x2100_0000 << 32;
const K_FHIT: u64 = 0x2200_0000 << 32;
pub(crate) const K_COUNT: u64 = 0x2300_0000 << 32;
pub(crate) const K_CHOICE: u64 = 0x2500_0000 << 32;

/// Maximum packet size.
pub const OPUS_MAXPKT: i32 = 61440;
const OC_BLOBESC: i32 = 4095;
const OC_HDRESC: i32 = 15;
const OC_HEADMAX: usize = 64;
const FH_N: usize = 4;
const FH_CAP: usize = 1276;

/// `oc_state`.
#[derive(Default, Clone)]
pub struct OcState {
    /// Previous header bytes.
    pub prev_hdr: [u8; 8],
    /// Previous header length.
    pub prev_nhdr: i32,
    /// Previous packet length.
    pub prev_len: i32,
    /// Previous page type.
    pub prev_htype: i32,
    /// Previous page segment count.
    pub prev_nsegs: i32,
    /// Previous page sequence number.
    pub prev_seq: u32,
    /// Previous granule position.
    pub prev_gran: u64,
    /// Previous granule delta.
    pub prev_gdelta: i64,
}

/// Stored Ogg page metadata.
#[derive(Default, Clone, Copy)]
pub struct OPage {
    /// Page type.
    pub htype: i32,
    /// Segment count.
    pub nsegs: i32,
    /// Sequence number.
    pub seqno: u32,
    /// Granule position.
    pub granule: u64,
}

impl Balrogg {
    pub(crate) fn fh_reset(&mut self) {
        self.fh_n = [0; 4];
        self.fh_at = 0;
        self.fh_lo = 0;
        self.fh_span = 0;
    }

    pub(crate) fn oh_reset(&mut self) {
        const DFLT: [u8; 19] = [
            b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 2, 0x38, 1, 0x80, 0xBB, 0, 0, 0, 0,
            0,
        ];
        self.oh_prev = [0; 64];
        self.oh_prev[..19].copy_from_slice(&DFLT);
        self.oh_n = 19;
    }

    fn fh_idx(&self, j: usize) -> usize {
        (self.fh_at + j) % FH_N
    }

    fn fh_get(&self, j: usize, i: usize) -> u8 {
        self.fh[self.fh_idx(j)][i]
    }

    fn fh_len(&self, j: usize) -> u32 {
        self.fh_n[self.fh_idx(j)]
    }

    fn fh_push(&mut self, buf: &[u8]) {
        self.fh_at = (self.fh_at + FH_N - 1) % FH_N;
        let n = buf.len().min(FH_CAP);
        let idx = self.fh_at;
        self.fh[idx][..n].copy_from_slice(&buf[..n]);
        self.fh_n[idx] = n as u32;
    }

    fn byte_ctx(&mut self, base: u64, slot: i32, prev: i32, v: &mut i32) {
        let key = base | ((slot as u64) << 16) | ((prev & 0xFF) as u64);
        self.core.om_int(key, 256, 192, 28, 16384, v);
    }

    /// `om_frame`.
    pub(crate) fn om_frame(&mut self, buf: &mut [u8], mir: Option<&[u8]>) {
        let n = buf.len();
        let mut diff = 0i32;
        let mut prev = 0i32;
        let mut last = FH_N as i32;
        let mut lo = 0usize;
        let mut span = 0usize;
        let cls = (self.gap_cls as u64) << 16;
        if !self.decode {
            let m = mir.expect("frame mirror");
            while lo < n && buf[lo] == m[lo] {
                lo += 1;
            }
            if lo < n {
                diff = 1;
                let mut hi = n - 1;
                while buf[hi] == m[hi] {
                    hi -= 1;
                }
                span = hi - lo;
            }
        }
        let init = if self.gap_cls != 1 {
            (65535 - (65536 >> 12)) as u16
        } else {
            0x8000
        };
        self.core.om_bit(K_FSLACK | cls, init, &mut diff);
        if diff == 0 {
            self.fh_push(buf);
            return;
        }
        if self.gap_cls == 1 {
            let mut d = if self.decode {
                lo as i64 - self.fh_lo as i64
            } else {
                lo as i64 - self.fh_lo as i64
            };
            self.resid(K_FHIT | (0xF0 << 8), &mut d);
            lo = (self.fh_lo as i64 + d) as usize;
            d = span as i64 - self.fh_span as i64;
            self.resid(K_FHIT | (0xF1 << 8), &mut d);
            span = (self.fh_span as i64 + d) as usize;
            self.fh_lo = lo as u32;
            self.fh_span = span as u32;
        } else {
            let mut x = lo as u32;
            self.core.p_uniform(&mut x, n as u32);
            lo = x as usize;
            let mut s = span as u32;
            self.core.p_uniform(&mut s, (n - lo) as u32);
            span = s as usize;
        }
        let hi = lo + span;
        for i in lo..=hi {
            let mut v = if self.decode { 0 } else { buf[i] as i32 };
            let mut hit = false;
            let mut j = 0usize;
            while j < FH_N && !hit {
                if i < self.fh_len(j) as usize {
                    let c = self.fh_get(j, i);
                    let mut dup = false;
                    for k in 0..j {
                        if i < self.fh_len(k) as usize && self.fh_get(k, i) == c {
                            dup = true;
                            break;
                        }
                    }
                    if dup {
                        j += 1;
                        continue;
                    }
                    hit = !self.decode && v == c as i32;
                    let key = K_FHIT | cls | ((j as u64) << 8) | last as u64;
                    let mut h = i32::from(hit);
                    self.core.om_bit(key, 0x8000, &mut h);
                    hit = h != 0;
                    if hit {
                        v = c as i32;
                        last = j as i32;
                    }
                }
                j += 1;
            }
            if !hit {
                self.byte_ctx(K_FBYTE, 0, prev, &mut v);
                last = FH_N as i32;
            }
            buf[i] = v as u8;
            prev = v;
        }
        self.fh_push(buf);
    }

    fn resid(&mut self, base: u64, v: &mut i64) {
        let mut zero = i32::from(!self.decode && *v == 0);
        let mut sg = i32::from(!self.decode && *v < 0);
        let mut mag = if !self.decode {
            if *v < 0 {
                (-*v) as u64
            } else {
                *v as u64
            }
        } else {
            0
        };
        self.core.om_bit(base | 1, 0x8000, &mut zero);
        if zero != 0 {
            if self.decode {
                *v = 0;
            }
            return;
        }
        self.core.om_bit(base | 2, 0x8000, &mut sg);
        let mut nbits = if !self.decode {
            (63 - mag.leading_zeros()) as i32
        } else {
            0
        };
        self.core.om_int(base | 3, 64, 192, 28, 16384, &mut nbits);
        if nbits > 0 {
            let mut m = 0u64;
            let mut sh = nbits;
            while sh > 0 {
                let k = sh.min(16);
                sh -= k;
                let mut part = if self.decode {
                    0
                } else {
                    ((mag >> sh) & ((1u64 << k) - 1)) as u32
                };
                self.core.p_uniform(&mut part, 1 << k);
                m |= (part as u64) << sh;
            }
            if self.decode {
                mag = (1u64 << nbits) | m;
            }
        } else if self.decode {
            mag = 1;
        }
        if self.decode {
            *v = if sg != 0 { -(mag as i64) } else { mag as i64 };
        }
    }

    fn oc_len(&mut self, key: u64, esc: i32, n: i32) -> i32 {
        let mut v = n.min(esc);
        self.core.om_int(key, esc + 1, 192, 28, 16384, &mut v);
        if v == esc {
            let mut e = if self.decode { 0 } else { (n - esc) as u32 };
            self.core.p_uniform(&mut e, (OPUS_MAXPKT - esc + 1) as u32);
            v += e as i32;
        }
        v
    }

    /// `oc_packet_hdr`.
    pub fn packet_hdr(&mut self, s: &mut OcState, nhdr: &mut i32, hdr: &mut [u8], len: &mut i32) {
        let mut v = self.oc_len(K_NHDR | ((s.prev_nhdr & 15) as u64), OC_HDRESC, *nhdr);
        *nhdr = v;
        s.prev_nhdr = v;
        for i in 0..*nhdr as usize {
            let mut b = if self.decode { 0 } else { hdr[i] as i32 };
            let prev = if i < 8 { s.prev_hdr[i] as i32 } else { 0 };
            self.byte_ctx(
                if i != 0 { K_HDR } else { K_TOC },
                i.min(8) as i32,
                prev,
                &mut b,
            );
            hdr[i] = b as u8;
            if i < 8 {
                s.prev_hdr[i] = b as u8;
            }
        }
        let mut d = if self.decode {
            0
        } else {
            *len as i64 - s.prev_len as i64
        };
        self.resid(K_LEN, &mut d);
        if self.decode {
            *len = (s.prev_len as i64 + d) as i32;
        }
        s.prev_len = *len;
        let _ = &mut v;
    }

    /// `oc_packet_trailer`.
    pub fn packet_trailer(&mut self, t: &mut [u8]) {
        for i in 0..t.len() {
            let mut b = if self.decode { 0 } else { t[i] as i32 };
            self.byte_ctx(
                K_TRL,
                i.min(8) as i32,
                if i != 0 { t[i - 1] as i32 } else { 0 },
                &mut b,
            );
            t[i] = b as u8;
        }
    }

    /// `oc_blob`.
    pub fn blob(&mut self, b: &mut [u8], n: &mut i32) {
        let head = self.cfg.feat & super::OF_HEAD != 0;
        let mut same = i32::from(head && !self.decode && *n == self.oh_n);
        if head {
            self.core.om_bit(K_RAW | 0x30000, 0xF000, &mut same);
        }
        *n = if same != 0 {
            self.oh_n
        } else {
            self.oc_len(K_RAW, OC_BLOBESC, *n)
        };
        for i in 0..*n as usize {
            let mut x = if self.decode { 0 } else { b[i] as i32 };
            let mut hit = false;
            if head && i < self.oh_n as usize {
                hit = !self.decode && x == self.oh_prev[i] as i32;
                let mut h = i32::from(hit);
                self.core
                    .om_bit(K_RAW | 0x20000 | i.min(31) as u64, 0xF000, &mut h);
                hit = h != 0;
                if hit {
                    x = self.oh_prev[i] as i32;
                }
            }
            if !hit {
                self.byte_ctx(
                    K_RAW | 0x10000,
                    0,
                    if i != 0 { b[i - 1] as i32 } else { 0 },
                    &mut x,
                );
            }
            b[i] = x as u8;
        }
        if head && *n as usize <= OC_HEADMAX {
            let n = *n as usize;
            self.oh_prev[..n].copy_from_slice(&b[..n]);
            self.oh_n = n as i32;
        }
    }

    /// `oc_u32`.
    pub fn oc_u32(&mut self, v: &mut u32) {
        let mut hi = if self.decode { 0 } else { *v >> 16 };
        let mut lo = if self.decode { 0 } else { *v & 0xFFFF };
        self.core.p_uniform(&mut hi, 65536);
        self.core.p_uniform(&mut lo, 65536);
        if self.decode {
            *v = hi << 16 | lo;
        }
    }

    /// `oc_count`.
    pub fn count(&mut self, base: u64, v: &mut u32) {
        if self.cfg.feat & super::OF_COUNT == 0 {
            self.oc_u32(v);
            return;
        }
        let mut d = if self.decode { 0 } else { *v as i64 };
        self.resid(base, &mut d);
        *v = d as u32;
    }

    /// `oc_page`.
    pub fn page(&mut self, s: &mut OcState, p: &mut OPage) {
        let mut v = if self.decode { 0 } else { p.htype };
        self.core
            .om_int(K_HTYPE | s.prev_htype as u64, 256, 192, 28, 16384, &mut v);
        p.htype = v;
        s.prev_htype = v;

        v = if self.decode { 0 } else { p.nsegs };
        self.core
            .om_int(K_NSEGS | s.prev_nsegs as u64, 256, 192, 28, 16384, &mut v);
        p.nsegs = v;
        s.prev_nsegs = v;

        v = if self.decode {
            0
        } else {
            i32::from(p.seqno == s.prev_seq.wrapping_add(1))
        };
        self.core.om_bit(K_SEQOK, 0xF000, &mut v);
        if v != 0 {
            if self.decode {
                p.seqno = s.prev_seq.wrapping_add(1);
            }
        } else {
            self.oc_u32(&mut p.seqno);
        }
        s.prev_seq = p.seqno;

        v = if self.decode {
            0
        } else {
            i32::from(p.granule == u64::MAX)
        };
        self.core.om_bit(K_GDOK | 1, 0x0400, &mut v);
        if v != 0 {
            if self.decode {
                p.granule = u64::MAX;
            }
            return;
        }
        let mut d = if self.decode {
            0
        } else {
            (p.granule as i64)
                .wrapping_sub(s.prev_gran as i64)
                .wrapping_sub(s.prev_gdelta)
        };
        self.resid(K_GDELTA, &mut d);
        if self.decode {
            p.granule = (s.prev_gran as i64)
                .wrapping_add(s.prev_gdelta)
                .wrapping_add(d) as u64;
        }
        s.prev_gdelta = p.granule as i64 - s.prev_gran as i64;
        s.prev_gran = p.granule;
    }

    /// `om_bit(K_LINK, ...)`.
    pub fn link(&mut self, more: &mut i32) {
        self.core.om_bit(K_LINK, 0x8000, more);
    }

    /// `om_bit(K_CHOICE, ...)`.
    pub fn choice(&mut self, own: &mut i32) {
        self.core.om_bit(K_CHOICE, 0x2000, own);
    }

    /// Encode the gap class (`om_int(K_GAPCLS, ...)`).
    pub fn encode_gap_class(&mut self, g: &mut i32) {
        self.core.om_int(K_GAPCLS, 3, 192, 28, 16384, g);
    }

    /// Read/write the gap class.
    pub fn gap_class(&mut self) {
        let mut g = 0;
        self.core.om_int(K_GAPCLS, 3, 192, 28, 16384, &mut g);
        self.gap_cls = g;
    }

    /// PVQ choice bit for `pvq_choice`.
    pub fn pvq_free(&self) -> bool {
        self.cfg.act != 0
    }

    /// Current tier (`om_tier`).
    pub fn tier(&self) -> i32 {
        self.tier
    }

    /// Reset the per-link stream model (`om_reset`).
    pub fn reset_link(&mut self) {
        self.reset();
    }
}

const _: () = {
    assert!(NB == 21);
    assert!(K_COUNT != 0);
};
