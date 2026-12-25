// SPDX-License-Identifier: GPL-3.0-only

//! The non-`z` MP3 walker engines (direct and symbolic).

mod fz;
mod mc;
mod mw;
mod tables;

use crate::scan::{segments_with_transform, FrameRun, SEG_RUN, SEG_STORED};
use blr_core::rc::{Decoder, Encoder};

use fz::Fz;

const MP_WIN: usize = 1 << 21;
const MP_LOOK: usize = 1 << 17;

/// Walker engine flavour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkEngine {
    /// Direct context-mixing coder (configured by `MP_DIRECT`).
    Direct,
    /// Symbolic coder without sign modeling.
    Sym0,
    /// Symbolic coder with sign modeling.
    Sym1,
}

fn put_var(out: &mut Vec<u8>, mut v: u64) {
    while v >= 128 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

struct VarReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> VarReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn get(&mut self) -> Option<u64> {
        let mut v = 0u64;
        let mut sh = 0u32;
        loop {
            let c = *self.data.get(self.pos)?;
            self.pos += 1;
            v |= u64::from(c & 127) << sh;
            if c & 128 == 0 {
                return Some(v);
            }
            sh += 7;
            if sh >= 64 {
                return None;
            }
        }
    }
}

fn write_table(out: &mut Vec<u8>, segs: &[FrameRun]) {
    put_var(out, segs.len() as u64);
    for s in segs {
        put_var(out, ((s.len as u64) << 2) | u64::from(s.run));
        if s.run == SEG_RUN {
            put_var(out, u64::from(s.nfr));
            put_var(out, u64::from(s.freeb));
        }
    }
}

fn read_table(vr: &mut VarReader<'_>, cap: usize) -> Option<(Vec<FrameRun>, usize)> {
    let ns = vr.get()? as usize;
    if ns == 0 || ns > cap {
        return None;
    }
    let mut segs = Vec::with_capacity(ns);
    let mut at = 0usize;
    for _ in 0..ns {
        let v = vr.get()?;
        let run = (v & 3) as u8;
        let len = (v >> 2) as usize;
        if run > SEG_STORED || len > cap - at {
            return None;
        }
        let (nfr, freeb) = if run == SEG_RUN {
            (vr.get()? as u32, vr.get()? as u32)
        } else {
            (0, 0)
        };
        if u64::from(nfr) > len as u64 {
            return None;
        }
        segs.push(FrameRun {
            at,
            len,
            run,
            nfr,
            freeb,
        });
        at += len;
    }
    if at == 0 {
        return None;
    }
    Some((segs, at))
}

/// Compress `input` with a walker engine. Returns the engine payload (the
/// bytes following the 23-byte archive header).
pub fn pack(input: &[u8], engine: WalkEngine) -> Option<Vec<u8>> {
    let cap = MP_WIN + MP_WIN.min(MP_LOOK);
    let mut out = Vec::new();
    let mut buf: Vec<u8> = Vec::with_capacity(cap);
    let mut src = 0usize;
    let mut first = true;
    let mut mc = mc::Mc::new();
    let mut fz = match engine {
        WalkEngine::Sym0 => Some(Fz::new(false, input.len() as u64, false)),
        WalkEngine::Sym1 => Some(Fz::new(false, input.len() as u64, true)),
        WalkEngine::Direct => None,
    };

    loop {
        while buf.len() < cap && src < input.len() {
            let n = (cap - buf.len()).min(input.len() - src);
            buf.extend_from_slice(&input[src..src + n]);
            src += n;
        }
        if buf.is_empty() {
            break;
        }
        let eof = buf.len() < cap;
        let lim = if eof { buf.len() } else { MP_WIN };
        let (segs, used, trans) = segments_with_transform(&buf, lim, eof && first);
        first = false;
        if used == 0 || used > buf.len() {
            return None;
        }
        write_table(&mut out, &segs);

        for s in &segs {
            if s.run == SEG_STORED {
                out.extend_from_slice(&buf[s.at..s.at + s.len]);
            }
        }

        match engine {
            WalkEngine::Direct => {
                let mut enc = Encoder::new();
                for s in &segs {
                    if s.run == SEG_STORED {
                        continue;
                    }
                    let data = if s.run == SEG_RUN {
                        &trans[s.at..s.at + s.len]
                    } else {
                        &buf[s.at..s.at + s.len]
                    };
                    mc.encode_segment(s, data, &mut enc);
                }
                let c = enc.finish();
                put_var(&mut out, c.len() as u64);
                out.extend_from_slice(&c);
            }
            WalkEngine::Sym0 | WalkEngine::Sym1 => {
                let fz = fz.as_mut().unwrap();
                fz.reset_chunk();
                for s in &segs {
                    if s.run == SEG_STORED {
                        continue;
                    }
                    let data = if s.run == SEG_RUN {
                        &trans[s.at..s.at + s.len]
                    } else {
                        &buf[s.at..s.at + s.len]
                    };
                    if !fz.segment_enc(data, s) {
                        return None;
                    }
                }
                let c = fz.finish();
                put_var(&mut out, c.len() as u64);
                out.extend_from_slice(&c);
                let r = fz.residual();
                put_var(&mut out, r.len() as u64);
                out.extend_from_slice(&r);
            }
        }

        buf.drain(..used);
    }
    Some(out)
}

fn run_inv_at(t: &[u8], s: &FrameRun, out: &mut [u8]) -> bool {
    crate::scan::run_inv(&t[s.at..s.at + s.len], s, out)
}

/// Expand a walker payload into `size` output bytes.
pub fn unpack(payload: &[u8], size: usize, engine: WalkEngine) -> Option<Vec<u8>> {
    let cap = MP_WIN + MP_WIN.min(MP_LOOK);
    let mut out = Vec::with_capacity(size);
    let mut pos = 0usize;
    let mut vr = VarReader::new(payload, 0);
    let mut mc = mc::Mc::new();
    let mut fz = match engine {
        WalkEngine::Sym0 => Some(Fz::new(true, size as u64, false)),
        WalkEngine::Sym1 => Some(Fz::new(true, size as u64, true)),
        WalkEngine::Direct => None,
    };

    while pos < size {
        let (segs, wl) = read_table(&mut vr, cap)?;
        if wl > size - pos {
            return None;
        }
        let mut o = vec![0u8; wl];
        let mut t = vec![0u8; wl + 8];
        for s in &segs {
            if s.run == SEG_STORED {
                let at = vr.pos;
                if at + s.len > payload.len() {
                    return None;
                }
                o[s.at..s.at + s.len].copy_from_slice(&payload[at..at + s.len]);
                vr.pos += s.len;
            }
        }
        let cl = vr.get()? as usize;
        let at = vr.pos;
        if at + cl > payload.len() {
            return None;
        }
        let cd = &payload[at..at + cl];
        vr.pos += cl;

        match engine {
            WalkEngine::Direct => {
                let mut dec = Decoder::new(cd);
                for s in &segs {
                    if s.run == SEG_STORED {
                        continue;
                    }
                    if s.run == SEG_RUN {
                        mc.decode_segment(s, &mut t[s.at..s.at + s.len], &mut dec);
                        if !run_inv_at(&t, s, &mut o[s.at..s.at + s.len]) {
                            return None;
                        }
                    } else {
                        mc.decode_segment(s, &mut o[s.at..s.at + s.len], &mut dec);
                    }
                }
                if dec.spent() {
                    return None;
                }
            }
            WalkEngine::Sym0 | WalkEngine::Sym1 => {
                let fz = fz.as_mut().unwrap();
                if !fz.load_chunk(cd, cl) {
                    return None;
                }
                let rl = vr.get()? as usize;
                let rat = vr.pos;
                if rat + rl > payload.len() {
                    return None;
                }
                fz.load_residual(&payload[rat..], rl);
                vr.pos += rl;
                for s in &segs {
                    if s.run == SEG_STORED {
                        continue;
                    }
                    if s.run == SEG_RUN {
                        if !fz.segment_dec(&mut t[s.at..s.at + s.len], s) {
                            return None;
                        }
                        if !run_inv_at(&t, s, &mut o[s.at..s.at + s.len]) {
                            return None;
                        }
                    } else if !fz.segment_dec(&mut o[s.at..s.at + s.len], s) {
                        return None;
                    }
                }
                if fz.is_bad() {
                    return None;
                }
            }
        }
        out.extend_from_slice(&o);
        pos += wl;
    }
    if vr.pos != payload.len() || out.len() != size {
        return None;
    }
    Some(out)
}
