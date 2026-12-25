// SPDX-License-Identifier: GPL-3.0-only

//! MP3 frame chains, segmentation and archive sniffing.
//!
//! This is a direct port of `scan_run`, `run_cut`, `run_fwd`, `run_inv`,
//! `segments`, `tags_only` and `incompressible` from `src/mp3/mp3.c`.

use std::sync::OnceLock;

use crate::header::Header;

/// Minimum number of frames in an accepted run.
pub const MIN_RUN: u32 = 6;
/// Largest free-format frame size.
pub const MAX_FREE: u32 = 8192;
/// Raw segment.
pub const SEG_RAW: u8 = 0;
/// MPEG frame run.
pub const SEG_RUN: u8 = 1;
/// Raw segment stored verbatim because it is incompressible.
pub const SEG_STORED: u8 = 2;

/// One contiguous MPEG frame run or raw region.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameRun {
    /// Byte offset of the region.
    pub at: usize,
    /// Region length in bytes.
    pub len: usize,
    /// `SEG_RAW`, `SEG_RUN` or `SEG_STORED`.
    pub run: u8,
    /// Number of frames in a run.
    pub nfr: u32,
    /// Free-format frame size, or zero.
    pub freeb: u32,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Lay {
    pub(crate) pay: i64,
    pub(crate) end: i64,
}

fn rd32be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn getbits(p: &[u8], pos: &mut usize, mut n: i32) -> u32 {
    let mut v = 0u32;
    while n > 0 {
        let at = *pos >> 3;
        v = (v << 1) | u32::from((p[at] >> (7 - (*pos & 7))) & 1);
        *pos += 1;
        n -= 1;
    }
    v
}

pub(crate) fn side_sum(f: &Header, side: &[u8]) -> (i32, i32) {
    let mut pos = 0usize;
    let mdb = getbits(side, &mut pos, if f.lsf { 8 } else { 9 }) as i32;
    pos += if f.lsf {
        f.nch as usize
    } else if f.nch == 1 {
        5
    } else {
        3
    };
    if !f.lsf {
        pos += 4 * f.nch as usize;
    }
    let mut bits = 0i32;
    for _ in 0..if f.lsf { 1 } else { 2 } {
        for _ in 0..f.nch {
            bits += getbits(side, &mut pos, 12) as i32;
            pos += 9 + 8 + if f.lsf { 9 } else { 4 } + 1 + 22 + if f.lsf { 2 } else { 3 };
        }
    }
    (mdb, bits)
}

pub(crate) fn lay_place(l: &mut Lay, f: &Header, mdb: i32, bits: i32) -> (i64, i64, bool) {
    let room = f.fbytes as i64 - f.hbytes as i64;
    let mut s = l.pay - mdb as i64;
    let mut n = ((bits + 7) >> 3) as i64;
    let fits = s >= l.end && s + n <= l.pay + room;
    if !fits {
        s = l.end;
        n = 0;
    }
    l.end = s + n;
    l.pay += room;
    (s, n, fits)
}

fn free_slot(b: &[u8], at: usize, f: &Header) -> u32 {
    let h = rd32be(b, at);
    let mut d = f.hbytes;
    while d < MAX_FREE && at + d as usize + 4 <= b.len() {
        let x = rd32be(b, at + d as usize);
        if (x & 0xFFFE_FC00) == (h & 0xFFFE_FC00) && Header::parse(x, MAX_FREE).is_some() {
            return d - u32::from(f.pad);
        }
        d += 1;
    }
    0
}

fn tags_only(b: &[u8], at: usize) -> bool {
    let mut n = b.len();
    while n > at {
        if n - at >= 128 && &b[n - 128..n - 125] == b"TAG" {
            n -= 128;
        } else if n - at >= 15 && &b[n - 9..n] == b"LYRICS200" {
            let mut k = 0usize;
            for &c in &b[n - 15..n - 9] {
                if !c.is_ascii_digit() {
                    return false;
                }
                k = k * 10 + (c - b'0') as usize;
            }
            if k + 15 > n - at {
                return false;
            }
            n -= k + 15;
        } else if n - at >= 32 && &b[n - 32..n - 24] == b"APETAGEX" {
            let len = u32::from_le_bytes([b[n - 20], b[n - 19], b[n - 18], b[n - 17]]) as usize;
            let k = len + if b[n - 9] & 0x80 != 0 { 32 } else { 0 };
            if len < 32 || k > n - at {
                return false;
            }
            n -= k;
        } else {
            return false;
        }
    }
    true
}

/// Scan one MPEG frame chain starting at `at`.
///
/// `r` is filled even when the scan is rejected, matching the C caller's use
/// of `r.nfr`/`r.len` to skip over a partial run.
pub fn scan_run(data: &[u8], at: usize, whole: bool, r: &mut FrameRun) -> bool {
    *r = FrameRun {
        at,
        ..FrameRun::default()
    };
    let n = data.len();
    if at + 4 > n {
        return false;
    }
    let mut freeb = 0u32;
    if Header::parse(rd32be(data, at), 0).is_none() {
        let Some(f) = Header::parse(rd32be(data, at), MAX_FREE) else {
            return false;
        };
        if f.bri != 0 {
            return false;
        }
        freeb = free_slot(data, at, &f);
        if freeb == 0 {
            return false;
        }
    }
    let mut off = at;
    let mut nfr = 0u32;
    let mut placed = 0u32;
    let mut first: Option<Header> = None;
    let mut lay = Lay::default();
    while off + 4 <= n {
        let Some(f) = Header::parse(rd32be(data, off), freeb) else {
            break;
        };
        if let Some(first) = first {
            if f.lsf != first.lsf || f.m25 != first.m25 || f.sri != first.sri || f.nch != first.nch
            {
                break;
            }
        }
        if f.fbytes as usize > n - off {
            break;
        }
        let side = &data[off + 4 + 2 * usize::from(f.crc)..];
        let (mdb, bits) = side_sum(&f, side);
        if lay_place(&mut lay, &f, mdb, bits).2 {
            placed += 1;
        }
        if first.is_none() {
            first = Some(f);
        }
        off += f.fbytes as usize;
        nfr += 1;
    }
    r.at = at;
    r.len = off - at;
    r.run = SEG_RUN;
    r.nfr = nfr;
    r.freeb = freeb;
    placed != 0 && (nfr >= MIN_RUN || (whole && nfr >= 2 && tags_only(data, off)))
}

/// Trim a run that crosses a window boundary (`run_cut`).
pub fn run_cut(b: &[u8], r: &mut FrameRun, lim: usize) {
    let mut off = r.at;
    let mut cut = 0usize;
    let mut ci = 0u32;
    let mut least = i32::MAX;
    for i in 0..r.nfr {
        let Some(f) = Header::parse(rd32be(b, off), r.freeb) else {
            break;
        };
        if off >= lim && i >= MIN_RUN {
            let (mdb, _bits) = side_sum(&f, &b[off + 4 + 2 * usize::from(f.crc)..]);
            if mdb < least {
                least = mdb;
                ci = i;
                cut = off;
            }
            if mdb == 0 {
                break;
            }
        }
        off += f.fbytes as usize;
    }
    if ci != 0 {
        r.nfr = ci;
        r.len = cut - r.at;
    }
}

/// Reorder a run so that side information and headers precede the main data
/// (`run_fwd`).
pub fn run_fwd(run: &[u8], sg: &FrameRun, t: &mut [u8]) {
    let mut off = 0usize;
    let mut mn = 0usize;
    let mut m = vec![0u8; sg.len.max(1)];
    for _ in 0..sg.nfr {
        let f = Header::parse(rd32be(run, off), sg.freeb).expect("valid frame in run");
        let room = (f.fbytes - f.hbytes) as usize;
        let src = off + f.hbytes as usize;
        m[mn..mn + room].copy_from_slice(&run[src..src + room]);
        mn += room;
        off += f.fbytes as usize;
    }
    let mut lay = Lay::default();
    let mut o = 0usize;
    off = 0;
    for _ in 0..sg.nfr {
        let f = Header::parse(rd32be(run, off), sg.freeb).expect("valid frame in run");
        let prev = lay.end;
        let (mdb, bits) = side_sum(&f, &run[off + 4 + 2 * usize::from(f.crc)..]);
        lay_place(&mut lay, &f, mdb, bits);
        t[o..o + 4].copy_from_slice(&run[off..off + 4]);
        let sbytes = usize::from(f.sbytes);
        let side_at = off + 4 + 2 * usize::from(f.crc);
        t[o + 4..o + 4 + sbytes].copy_from_slice(&run[side_at..side_at + sbytes]);
        if f.crc {
            t[o + 4 + sbytes..o + 6 + sbytes].copy_from_slice(&run[off + 4..off + 6]);
        }
        o += f.hbytes as usize;
        let take = (lay.end - prev) as usize;
        let from = prev as usize;
        t[o..o + take].copy_from_slice(&m[from..from + take]);
        o += take;
        off += f.fbytes as usize;
    }
    let take = mn - lay.end as usize;
    let from = lay.end as usize;
    t[o..o + take].copy_from_slice(&m[from..from + take]);
}

/// Invert [`run_fwd`] and report whether the result is byte-identical
/// (`run_inv`).
pub fn run_inv(t: &[u8], sg: &FrameRun, out: &mut [u8]) -> bool {
    let len = sg.len;
    let mut pos = 0usize;
    let mut mn = 0usize;
    let mut mp = 0usize;
    let mut off = 0usize;
    let mut heads = vec![0usize; sg.nfr.max(1) as usize];
    let mut m = vec![0u8; len.max(1)];
    let mut lay = Lay::default();
    let mut ok = true;
    for h in heads.iter_mut().take(sg.nfr as usize) {
        let prev = lay.end;
        if pos + 4 > len {
            ok = false;
            break;
        }
        let Some(f) = Header::parse(rd32be(t, pos), sg.freeb) else {
            ok = false;
            break;
        };
        if pos + f.hbytes as usize > len {
            ok = false;
            break;
        }
        let (mdb, bits) = side_sum(&f, &t[pos + 4..]);
        lay_place(&mut lay, &f, mdb, bits);
        *h = pos;
        pos += f.hbytes as usize;
        let take = (lay.end - prev) as usize;
        if take > len - pos {
            ok = false;
            break;
        }
        m[mn..mn + take].copy_from_slice(&t[pos..pos + take]);
        mn += take;
        pos += take;
    }
    if ok {
        let rest = len - pos;
        m[mn..mn + rest].copy_from_slice(&t[pos..pos + rest]);
        mn += rest;
    }
    for &h in heads.iter().take(sg.nfr as usize) {
        if !ok {
            break;
        }
        let f = Header::parse(rd32be(t, h), sg.freeb).expect("valid frame in run");
        let room = (f.fbytes - f.hbytes) as usize;
        if mp + room > mn || off + f.fbytes as usize > len {
            ok = false;
            break;
        }
        let sbytes = usize::from(f.sbytes);
        out[off..off + 4].copy_from_slice(&t[h..h + 4]);
        if f.crc {
            out[off + 4..off + 6].copy_from_slice(&t[h + 4 + sbytes..h + 6 + sbytes]);
        }
        let dst = off + 4 + 2 * usize::from(f.crc);
        out[dst..dst + sbytes].copy_from_slice(&t[h + 4..h + 4 + sbytes]);
        let hbytes = f.hbytes as usize;
        out[off + hbytes..off + hbytes + room].copy_from_slice(&m[mp..mp + room]);
        mp += room;
        off += f.fbytes as usize;
    }
    ok && mp == mn && off == len
}

fn logm_table() -> &'static [u8; 256] {
    static LOGM: OnceLock<[u8; 256]> = OnceLock::new();
    LOGM.get_or_init(|| {
        let mut t = [0u8; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut x = (256 + i as u64) << 16;
            let mut r = 0u8;
            for _ in 0..8 {
                x = (x * x) >> 24;
                r <<= 1;
                if x >= 2u64 << 24 {
                    x >>= 1;
                    r |= 1;
                }
            }
            *slot = r;
        }
        t
    })
}

fn ilog8(x: u64) -> i32 {
    if x == 0 {
        return 0;
    }
    let e = 63 - x.leading_zeros() as i32;
    let idx = (if e >= 8 { x >> (e - 8) } else { x << (8 - e) }) as usize & 255;
    e * 256 + i32::from(logm_table()[idx])
}

fn incompressible(b: &[u8]) -> bool {
    let n = b.len();
    if n < 4096 {
        return false;
    }
    let mut c = [0usize; 256];
    for &x in b {
        c[x as usize] += 1;
    }
    let mut h = 0i64;
    let ln = i64::from(ilog8(n as u64));
    for &ci in &c {
        if ci != 0 {
            h += ci as i64 * (ln - i64::from(ilog8(ci as u64)));
        }
    }
    h >= n as i64 * 2022
}

/// Split `b[..lim]` into frame runs and raw regions (`segments`).
///
/// `whole` allows short runs at the end of the input when only tags follow.
/// Returns the segments and the number of bytes consumed.
pub fn segments(b: &[u8], lim: usize, whole: bool) -> (Vec<FrameRun>, usize) {
    let (s, used, _) = segments_with_transform(b, lim, whole);
    (s, used)
}

/// Like [`segments`], but also returns the forward-transformed run buffer.
///
/// Transformed runs are written at their original segment offsets, matching
/// the shared `t` buffer in the C walker.
pub fn segments_with_transform(
    b: &[u8],
    lim: usize,
    whole: bool,
) -> (Vec<FrameRun>, usize, Vec<u8>) {
    let n = b.len();
    let mut out = Vec::new();
    let mut t = vec![0u8; n];
    let mut at = 0usize;
    let mut raw = 0usize;
    while at < lim {
        let mut r = FrameRun::default();
        let mut ok = b[at] == 0xFF && scan_run(b, at, whole && out.is_empty(), &mut r);
        if ok {
            if lim < n && at + r.len + MAX_FREE as usize > n {
                run_cut(b, &mut r, lim);
            }
            run_fwd(&b[at..], &r, &mut t[at..]);
            let mut chk = vec![0u8; r.len];
            ok = run_inv(&t[at..], &r, &mut chk) && chk == b[at..at + r.len];
        }
        if !ok {
            at += if r.nfr >= MIN_RUN { r.len } else { 1 };
            continue;
        }
        if at > raw {
            out.push(FrameRun {
                at: raw,
                len: at - raw,
                run: SEG_RAW,
                nfr: 0,
                freeb: 0,
            });
        }
        out.push(r);
        at += r.len;
        raw = at;
    }
    if at > raw {
        out.push(FrameRun {
            at: raw,
            len: at - raw,
            run: SEG_RAW,
            nfr: 0,
            freeb: 0,
        });
    }
    for s in out.iter_mut() {
        if s.run == SEG_RAW && incompressible(&b[s.at..s.at + s.len]) {
            s.run = SEG_STORED;
        }
    }
    (out, at, t)
}

/// `mp3_sniff`.
pub fn sniff(data: &[u8], eof: bool) -> bool {
    if data.len() >= 10 && &data[..3] == b"ID3" && data[3] < 0xFF && data[4] < 0xFF {
        return true;
    }
    let lim = data.len().min(65536);
    let mut at = 0usize;
    while at + 4 <= lim {
        if data[at] == 0xFF {
            let mut r = FrameRun::default();
            if scan_run(data, at, eof, &mut r) {
                return true;
            }
        }
        at += 1;
    }
    false
}
