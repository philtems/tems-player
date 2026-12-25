// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis audio packet fields (`audio.c`): codebooks, floors and residues.

#![allow(clippy::needless_range_loop)]
#![allow(clippy::items_after_test_module)]
#![allow(clippy::too_many_arguments)]

use blr_core::rc::{adapt_packed, packed_prob, Decoder, Encoder, RC_ALIM};

use crate::cm::Cm;
use crate::codebook::{vorbis_type_model, Book};
use crate::floor::Floor;
use crate::model::{Model, ModelCfg};
use crate::residue::Residue;

/// Mutable packet bit buffer with LSB-first reads and writes.
#[derive(Clone)]
pub struct BitBuf {
    data: Vec<u8>,
    pos: usize,
}

impl BitBuf {
    /// Wrap an existing packet for reading.
    pub fn new(data: Vec<u8>) -> Self {
        Self { data, pos: 0 }
    }

    /// Allocate a zeroed packet of `len` bytes for writing.
    pub fn with_len(len: usize) -> Self {
        Self {
            data: vec![0; len],
            pos: 0,
        }
    }

    /// Current bit position.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Move to an absolute bit position.
    pub fn seek(&mut self, pos: usize) -> bool {
        if pos > self.data.len() * 8 {
            return false;
        }
        self.pos = pos;
        true
    }

    /// Read `n` bits.
    pub fn get(&mut self, n: u32) -> Option<u32> {
        if n > 32 || self.pos.checked_add(n as usize)? > self.data.len() * 8 {
            return None;
        }
        let mut v = 0u32;
        for i in 0..n as usize {
            let bit = (self.data[(self.pos + i) >> 3] >> ((self.pos + i) & 7)) & 1;
            v |= u32::from(bit) << i;
        }
        self.pos += n as usize;
        Some(v)
    }

    /// Write `n` bits, OR-ing into the buffer.
    pub fn put(&mut self, n: u32, v: u32) -> Option<()> {
        if n > 32 || self.pos.checked_add(n as usize)? > self.data.len() * 8 {
            return None;
        }
        for i in 0..n as usize {
            let bit = (v >> i) & 1;
            self.data[(self.pos + i) >> 3] |= (bit as u8) << ((self.pos + i) & 7);
        }
        self.pos += n as usize;
        Some(())
    }

    /// Packet bytes.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Finish and return the packet bytes.
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    /// Remaining bits.
    pub fn remaining(&self) -> usize {
        self.data.len() * 8 - self.pos
    }

    /// Extend the buffer to `len` bytes with zero padding.
    pub fn grow(&mut self, len: usize) -> Option<()> {
        if len < self.data.len() || self.pos > len * 8 {
            return None;
        }
        self.data.resize(len, 0);
        Some(())
    }

    /// Truncate the buffer to `len` bytes.
    pub fn truncate(&mut self, len: usize) -> Option<()> {
        if len > self.data.len() || self.pos > len * 8 {
            return None;
        }
        self.data.truncate(len);
        Some(())
    }
}

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

/// Decode one codebook entry (`bk_get`).
pub fn bk_get(bits: &mut BitBuf, b: &Book) -> Option<u32> {
    let mut idx = 0usize;
    loop {
        let bit = bits.get(1)? as usize;
        let t = *b.nd.get(2 * idx + bit)?;
        if t == 0 {
            return None;
        }
        if t < 0 {
            return Some((-t - 1) as u32);
        }
        idx = t as usize;
    }
}

/// Emit codebook entry `e` (`bk_put`).
pub fn bk_put(bits: &mut BitBuf, b: &Book, e: u32) -> Option<()> {
    let i = e as usize;
    if i >= b.ent as usize || b.len[i] == 0 {
        return None;
    }
    bits.put(u32::from(b.len[i]), b.rcode[i])
}

/// Parse a floor channel (`fl_get`). Returns whether the floor is used.
pub fn fl_get(
    bits: &mut BitBuf,
    books: &[Book],
    f: &Floor,
    y: &mut [u32; crate::floor::VB_MAXPOST],
    classes: &mut [u32; crate::floor::VB_MAXPART],
    choices: &mut bool,
) -> Option<bool> {
    if bits.get(1)? == 0 {
        return Some(false);
    }
    let p = ilog(f.quant - 1);
    y[0] = bits.get(p)?;
    y[1] = bits.get(p)?;
    let mut post = 2usize;
    for i in 0..f.parts as usize {
        let c = f.pcls[i] as usize;
        let cd = f.cdim[c] as usize;
        let cs = u32::from(f.csub[c]);
        let mut cv = 0u32;
        if cs != 0 {
            let b = f.cbook[c];
            if b < 0 {
                return None;
            }
            cv = bk_get(bits, &books[b as usize])?;
        }
        classes[i] = cv;
        let cv0 = cv;
        for k in 0..cd {
            let sel = (cv & ((1u32 << cs) - 1)) as usize;
            let b = f.csb[c][sel];
            cv >>= cs;
            y[post + k] = if b >= 0 {
                bk_get(bits, &books[b as usize])?
            } else {
                0
            };
        }
        if cs != 0 && cv0 >> (cs * cd as u32) != 0 {
            *choices = true;
        }
        for k in 0..cd {
            let d = (cv0 >> (k as u32 * cs)) & ((1u32 << cs) - 1);
            for j in 0..d as usize {
                let b = f.csb[c][j];
                let mx = if b < 0 { 1 } else { books[b as usize].ent };
                if y[post + k] < mx {
                    *choices = true;
                }
            }
        }
        post += cd;
    }
    Some(true)
}

/// Emit a floor channel (`fl_put`) without class-choice modelling.
pub fn fl_put(
    bits: &mut BitBuf,
    books: &[Book],
    f: &Floor,
    y: &[u32; crate::floor::VB_MAXPOST],
    used: bool,
) -> Option<()> {
    bits.put(1, u32::from(used))?;
    if !used {
        return Some(());
    }
    let p = ilog(f.quant - 1);
    bits.put(p, y[0])?;
    bits.put(p, y[1])?;
    let mut post = 2usize;
    for i in 0..f.parts as usize {
        let c = f.pcls[i] as usize;
        let cd = f.cdim[c] as usize;
        let cs = u32::from(f.csub[c]);
        let mut cv = 0u32;
        if cs != 0 {
            for k in 0..cd {
                let mut j = 0u32;
                while j < 1u32 << cs {
                    let b = f.csb[c][j as usize];
                    let mx = if b < 0 { 1 } else { books[b as usize].ent };
                    if y[post + k] < mx {
                        break;
                    }
                    j += 1;
                }
                if j >= 1u32 << cs {
                    return None;
                }
                cv |= j << (k as u32 * cs);
            }
            bk_put(bits, &books[f.cbook[c] as usize], cv)?;
        }
        for k in 0..cd {
            let sel = (cv & ((1u32 << cs) - 1)) as usize;
            let b = f.csb[c][sel];
            cv >>= cs;
            if b >= 0 {
                bk_put(bits, &books[b as usize], y[post + k])?;
            }
        }
        post += cd;
    }
    Some(())
}

/// Split a residue class word (`cw_split`).
pub fn cw_split(r: &Residue, mut cw: u32, cl: &mut [u32], pv: usize) -> Option<()> {
    for k in (0..pv).rev() {
        let nx = ((u64::from(cw) * u64::from(r.cdmul)) >> r.cdshift) as u32;
        cl[k] = cw - nx * r.ncl;
        cw = nx;
    }
    if cw != 0 {
        return None;
    }
    Some(())
}

/// Combine a residue class word (`cw_put`).
pub fn cw_put(bits: &mut BitBuf, books: &[Book], r: &Residue, cl: &[u32], pv: usize) -> Option<()> {
    let mut cw = 0u32;
    for k in 0..pv {
        cw = cw.wrapping_mul(r.ncl).wrapping_add(cl[k]);
    }
    bk_put(bits, &books[r.cbook as usize], cw)
}

/// Number of codebook entries in one residue partition (`rs_step`).
pub fn rs_step(r: &Residue, b: &Book) -> Option<(u32, u32)> {
    if r.kind != 0 {
        Some((r.psz.div_ceil(b.dim), 1))
    } else {
        let n = r.psz / b.dim;
        if n * b.dim != r.psz {
            return None;
        }
        Some((n, n))
    }
}

/// Map a global residue position to (column, channel) (`rs_pos`).
pub fn rs_pos(g: u32, il: u32) -> (u32, u32) {
    if il == 2 {
        (g >> 1, g & 1)
    } else if il > 2 {
        (g / il, g % il)
    } else {
        (g, 0)
    }
}

struct ResidueWalk<'a, 'b> {
    bits: &'a mut BitBuf,
    books: &'b [Book],
    rec: &'b mut Vec<(u32, u32)>,
    at: usize,
    replay: bool,
}

impl ResidueWalk<'_, '_> {
    fn entry(&mut self, bi: u32) -> Option<u32> {
        if self.replay {
            let (rb, e) = *self.rec.get(self.at)?;
            if rb != bi {
                return None;
            }
            self.at += 1;
            bk_put(self.bits, &self.books[bi as usize], e)?;
            Some(e)
        } else {
            let e = bk_get(self.bits, &self.books[bi as usize])?;
            self.rec.push((bi, e));
            Some(e)
        }
    }
}

/// Walk a residue section, reading entries or replaying them (`residue`).
#[allow(clippy::too_many_arguments)]
pub fn residue_walk(
    bits: &mut BitBuf,
    books: &[Book],
    r: &Residue,
    nz: &[bool],
    cmap: &[u8],
    n: u32,
    rec: &mut Vec<(u32, u32)>,
    replay: bool,
) -> Option<()> {
    let mut jmap = Vec::new();
    for i in 0..nz.len() {
        if nz[i] {
            jmap.push(cmap[i]);
        }
    }
    let nc = jmap.len();
    if nc == 0 {
        return Some(());
    }
    let (il, vch, end) = if r.kind == 2 {
        (nz.len() as u32, 1usize, r.end.min(n * nz.len() as u32))
    } else {
        (0, nc, r.end.min(n))
    };
    let _ = il;
    if end <= r.beg {
        return Some(());
    }
    let np = (end - r.beg) / r.psz;
    if np == 0 {
        return Some(());
    }
    let cb = &books[r.cbook as usize];
    let pv = cb.dim as usize;
    let w = np as usize + pv;
    let mut cl = vec![0u32; vch * w];
    let mut rw = ResidueWalk {
        bits,
        books,
        rec,
        at: 0,
        replay,
    };
    for pass in 0..r.npass as usize {
        let mut pc = 0usize;
        while pc < np as usize {
            if pass == 0 {
                for j in 0..vch {
                    let cw = rw.entry(r.cbook)?;
                    cw_split(r, cw, &mut cl[j * w + pc..j * w + pc + pv], pv)?;
                }
            }
            for _ in 0..pv {
                if pc >= np as usize {
                    break;
                }
                for j in 0..vch {
                    let cls = cl[j * w + pc];
                    if cls >= r.ncl {
                        return None;
                    }
                    let bn = r.book[cls as usize][pass];
                    if bn >= 0 {
                        let b = &books[bn as usize];
                        if r.kind == 0 {
                            let st = r.psz / b.dim;
                            if st * b.dim != r.psz {
                                return None;
                            }
                            for _ in 0..st {
                                rw.entry(bn as u32)?;
                            }
                        } else {
                            let mut i = 0;
                            while i < r.psz {
                                rw.entry(bn as u32)?;
                                i += b.dim;
                            }
                        }
                    }
                }
                pc += 1;
            }
        }
    }
    Some(())
}

/// Probe a raw audio packet for its archive type (`audio_type`).
pub fn probe_type(
    setup: &crate::setup_codec::Setup,
    info: &crate::setup::Info,
    pkt: &[u8],
) -> Option<u32> {
    let mut bits = BitBuf::new(pkt.to_vec());
    if bits.get(1)? != 0 {
        return Some(1);
    }
    let d = ilog(setup.modes.nmode - 1);
    let md = bits.get(d)? as usize;
    if md >= setup.modes.nmode as usize {
        return Some(1);
    }
    let long = setup.modes.blockflag[md] != 0;
    if long && bits.get(2).is_none() {
        return Some(1);
    }
    let mp = &setup.maps[setup.modes.mdmap[md] as usize];
    let ch = info.channels as usize;
    let n = if long { info.block1 } else { info.block0 } / 2;
    let mut nz = vec![false; ch];
    let mut choices = false;
    for k in 0..ch {
        let fno = mp.fl[mp.mux[k] as usize] as usize;
        let f = &setup.floors[fno];
        let mut y = [0u32; crate::floor::VB_MAXPOST];
        let mut classes = [0u32; crate::floor::VB_MAXPART];
        let used = match fl_get(
            &mut bits,
            &setup.books,
            f,
            &mut y,
            &mut classes,
            &mut choices,
        ) {
            Some(u) => u,
            None => return Some(1),
        };
        nz[k] = used;
    }
    for i in 0..mp.nstep as usize {
        let a = mp.mag[i] as usize;
        let b = mp.ang[i] as usize;
        if nz[a] || nz[b] {
            nz[a] = true;
            nz[b] = true;
        }
    }
    for sub in 0..mp.sub as usize {
        let mut cmap = Vec::new();
        let mut snz = Vec::new();
        for j in 0..ch {
            if mp.mux[j] as usize == sub {
                cmap.push(j as u8);
                snz.push(nz[j]);
            }
        }
        if !cmap.is_empty() {
            let mut rec = Vec::new();
            if residue_walk(
                &mut bits,
                &setup.books,
                &setup.residues[mp.rs[sub] as usize],
                &snz,
                &cmap,
                n,
                &mut rec,
                false,
            )
            .is_none()
            {
                return Some(1);
            }
        }
    }
    let rem = bits.remaining();
    let tail = rem >= 8 || (rem > 0 && bits.get(rem as u32)? != 0);
    Some((u32::from(choices) * 2) | (u32::from(tail) * 4))
}

/// Packet-type stream state (`apt` and the type coder).
pub struct TypeEncoder {
    apt: Model,
    apl: Model,
    et: Encoder,
}

impl Default for TypeEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeEncoder {
    /// Create the type coder with a fresh model.
    pub fn new() -> Self {
        Self {
            apt: vorbis_type_model(),
            apl: Model::new(ModelCfg {
                depth: 4,
                sgn: 0,
                shist: 0,
                freeze: 32,
                bank: 1,
                order: 0,
            }),
            et: Encoder::new(),
        }
    }

    /// Code one packet type.
    pub fn code(&mut self, t: u32) {
        self.apt.encode(&mut self.et, t);
    }

    /// Code an open packet length delta.
    pub fn code_len(&mut self, delta: u32) {
        self.apl.encode(&mut self.et, delta);
    }

    /// Swap to a new type stream, keeping the models.
    pub fn set_stream(&mut self, et: Encoder) {
        self.et = et;
    }

    /// Finish the type stream.
    pub fn finish(self) -> Vec<u8> {
        self.et.finish()
    }
}

/// Mode and window encoder state (`am`, `aw` in `vb_ctx`).
pub struct ModeEncoder {
    am: Vec<u16>,
    amc: Vec<u8>,
    aw: [[u16; 2]; 2],
    awc: [[u8; 2]; 2],
    pm: u8,
    pw: [u8; 2],
    em: Encoder,
}

impl Default for ModeEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeEncoder {
    /// Create the mode coder with fresh probabilities.
    pub fn new() -> Self {
        Self::new_with(Encoder::new())
    }

    /// Create the mode coder on an existing stream.
    pub fn new_with(em: Encoder) -> Self {
        Self {
            am: vec![0x8000; 8 * 0x40],
            amc: vec![0; 8 * 0x40],
            aw: [[0x8000; 2]; 2],
            awc: [[0; 2]; 2],
            pm: 0,
            pw: [0; 2],
            em,
        }
    }

    /// The underlying mode stream.
    pub fn stream(&mut self) -> &mut Encoder {
        &mut self.em
    }

    /// Reset per-link state and swap to a new stream.
    pub fn reset_link(&mut self, em: Encoder) {
        self.pm = 0;
        self.pw = [0; 2];
        self.em = em;
    }

    fn cbit_mode(&mut self, s: usize, b: u32) -> u32 {
        self.em
            .encode_bit_ad(&mut self.am[s], &mut self.amc[s], RC_ALIM as i32, b != 0);
        b
    }

    fn cbit_win(&mut self, i: usize, j: usize, b: u32) -> u32 {
        self.em.encode_bit_ad(
            &mut self.aw[i][j],
            &mut self.awc[i][j],
            RC_ALIM as i32,
            b != 0,
        );
        b
    }

    /// Read one audio packet's mode/window and code it (`audio` framing).
    pub fn code(
        &mut self,
        setup: &crate::setup_codec::Setup,
        pkt: &[u8],
        cont: bool,
    ) -> Option<()> {
        let mut bits = BitBuf::new(pkt.to_vec());
        if bits.get(1)? != 0 {
            return None;
        }
        let d = ilog(setup.modes.nmode - 1);
        let md = bits.get(d)?;
        if md >= setup.modes.nmode {
            return None;
        }
        let bank = usize::from(cont) + (self.pm as usize & 1) * 2 + self.pw[1] as usize * 4;
        let mut idx = 1usize;
        for i in (0..d).rev() {
            let b = self.cbit_mode(bank * 0x40 + idx, (md >> i) & 1);
            idx = idx * 2 + b as usize;
        }
        if idx - (1usize << d) != md as usize {
            return None;
        }
        let mut w = [0u8; 2];
        if setup.modes.blockflag[md as usize] != 0 {
            for i in 0..2 {
                let b = bits.get(1)?;
                w[i] = self.cbit_win(i, self.pw[1 - i] as usize, b) as u8;
            }
        }
        self.pm = md as u8;
        self.pw = w;
        Some(())
    }

    /// Finish the mode stream.
    pub fn finish(self) -> Vec<u8> {
        self.em.finish()
    }
}

#[cfg(test)]
fn round_trip_packet(
    ident: &crate::setup::Info,
    setup: &crate::setup_codec::Setup,
    pkt: &[u8],
) -> Option<()> {
    let mut bits = BitBuf::new(pkt.to_vec());
    if bits.get(1)? != 0 {
        return None;
    }
    let d = ilog(setup.modes.nmode - 1);
    let mode = bits.get(d)? as usize;
    if mode >= setup.modes.nmode as usize {
        return None;
    }
    if setup.modes.blockflag[mode] != 0 {
        bits.get(2)?;
    }
    let mp = &setup.maps[setup.modes.mdmap[mode] as usize];
    let n = if setup.modes.blockflag[mode] != 0 {
        ident.block1
    } else {
        ident.block0
    } / 2;
    let start = bits.pos();
    let ch = ident.channels as usize;
    let mut floors = Vec::new();
    let mut nz = vec![false; ch];
    for k in 0..ch {
        let fno = mp.fl[mp.mux[k] as usize] as usize;
        let f = &setup.floors[fno];
        let mut y = [0u32; crate::floor::VB_MAXPOST];
        let mut classes = [0u32; crate::floor::VB_MAXPART];
        let mut choices = false;
        let used = fl_get(
            &mut bits,
            &setup.books,
            f,
            &mut y,
            &mut classes,
            &mut choices,
        )?;
        nz[k] = used;
        floors.push((fno, used, y));
    }
    for i in 0..mp.nstep as usize {
        let a = mp.mag[i] as usize;
        let b = mp.ang[i] as usize;
        if nz[a] || nz[b] {
            nz[a] = true;
            nz[b] = true;
        }
    }
    let mut recs = Vec::new();
    for sub in 0..mp.sub as usize {
        let mut cmap = Vec::new();
        let mut snz = Vec::new();
        for j in 0..ch {
            if mp.mux[j] as usize == sub {
                cmap.push(j as u8);
                snz.push(nz[j]);
            }
        }
        if !cmap.is_empty() {
            let ri = mp.rs[sub] as usize;
            let mut rec = Vec::new();
            residue_walk(
                &mut bits,
                &setup.books,
                &setup.residues[ri],
                &snz,
                &cmap,
                n,
                &mut rec,
                false,
            )?;
            recs.push((ri, cmap, snz, rec));
        }
    }
    let end = bits.pos();
    if !bits.seek(start) {
        return None;
    }
    for (fno, used, y) in &floors {
        fl_put(&mut bits, &setup.books, &setup.floors[*fno], y, *used)?;
    }
    for (ri, cmap, snz, rec) in &recs {
        let mut r2 = rec.clone();
        residue_walk(
            &mut bits,
            &setup.books,
            &setup.residues[*ri],
            snz,
            cmap,
            n,
            &mut r2,
            true,
        )?;
    }
    if bits.pos() != end || bits.data() != pkt {
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup_codec::parse_setup;

    fn first_audio_packet() -> Vec<u8> {
        let d = include_bytes!("../tests/fixtures/vorbis_audio_tone48k.bin");
        d.to_vec()
    }

    #[test]
    fn codebook_round_trip() {
        let setup_pkt = include_bytes!("../tests/fixtures/vorbis_setup_tone48k.bin");
        let setup = parse_setup(setup_pkt, 1).expect("setup");
        for b in &setup.books {
            let entries: Vec<u32> = (0..b.ent).filter(|&i| b.len[i as usize] != 0).collect();
            if entries.is_empty() {
                continue;
            }
            let bits_len: usize = entries.iter().map(|&e| b.len[e as usize] as usize).sum();
            let mut bits = BitBuf::with_len(bits_len.div_ceil(8));
            for &e in &entries {
                bk_put(&mut bits, b, e).expect("bk_put");
            }
            assert!(bits.seek(0));
            for &e in &entries {
                assert_eq!(bk_get(&mut bits, b), Some(e));
            }
        }
    }

    #[test]
    fn packet_round_trip() {
        use crate::setup::parse_ident;
        let ident = parse_ident(include_bytes!("../tests/fixtures/vorbis_ident_tone48k.bin"))
            .expect("ident");
        let setup_pkt = include_bytes!("../tests/fixtures/vorbis_setup_tone48k.bin");
        let setup = parse_setup(setup_pkt, u32::from(ident.channels)).expect("setup");
        let pkt = first_audio_packet();
        round_trip_packet(&ident, &setup, &pkt).expect("round trip");
    }

    fn ogg_packets(data: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut partial = Vec::new();
        let mut at = 0usize;
        while at < data.len() {
            let p = crate::ogg::parse(&data[at..]).expect("ogg page");
            let body = at + p.body_at;
            let body_len = p.len - p.body_at;
            let mut off = 0usize;
            for &len in &p.packets {
                partial.extend_from_slice(&data[body + off..body + off + len]);
                off += len;
                out.push(std::mem::take(&mut partial));
            }
            partial.extend_from_slice(&data[body + off..body + body_len]);
            at += p.len;
        }
        out
    }

    fn check_file(ogg: &[u8]) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut ok = 0;
        let mut bad = Vec::new();
        for (i, p) in packets.iter().enumerate().skip(3) {
            if round_trip_packet(&ident, &setup, p).is_some() {
                ok += 1;
            } else {
                bad.push((i, p.len()));
            }
        }
        assert!(bad.is_empty(), "ok {ok}, failed {bad:?}");
    }

    fn check_mode(ogg: &[u8], coded: &[u8]) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut m = ModeEncoder::new();
        for p in packets.iter().skip(3) {
            m.code(&setup, p, false).expect("mode");
        }
        assert_eq!(m.finish(), coded);
    }

    fn check_type(ogg: &[u8], coded: &[u8]) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut t = TypeEncoder::new();
        for p in packets.iter().skip(3) {
            let ty = probe_type(&setup, &ident, p).expect("probe");
            t.code(ty);
        }
        assert_eq!(t.finish(), coded);
    }

    fn check_bulk(ogg: &[u8], coded: &[u8]) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut e = AudioEncoder::new();
        for p in packets.iter().skip(3) {
            e.code_packet(&setup, &ident, p, false).expect("audio");
        }
        let (bulk, _, _) = e.finish();
        assert_eq!(bulk, coded);
    }

    fn check_decode(ogg: &[u8], bulk: &[u8], mode: &[u8], ty: &[u8]) {
        check_decode_level(ogg, bulk, mode, ty, 0);
    }

    fn check_decode_level(ogg: &[u8], bulk: &[u8], mode: &[u8], ty: &[u8], level: usize) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut d = AudioDecoder::new_level(bulk, mode, ty, level);
        for p in packets.iter().skip(3) {
            let out = d
                .decode_packet(&setup, &ident, p.len(), false)
                .expect("decode");
            assert_eq!(out, *p);
        }
    }

    fn check_bulk_level(ogg: &[u8], coded: &[u8], level: usize) {
        use crate::setup::parse_ident;
        let packets = ogg_packets(ogg);
        let ident = parse_ident(&packets[0]).expect("ident");
        let setup = parse_setup(&packets[2], u32::from(ident.channels)).expect("setup");
        let mut e = AudioEncoder::new_level(level);
        for p in packets.iter().skip(3) {
            e.code_packet(&setup, &ident, p, false).expect("audio");
        }
        let (bulk, _, _) = e.finish();
        assert_eq!(bulk, coded);
    }

    #[test]
    fn level1_bulk_matches_c() {
        check_bulk_level(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k_l1.bin"),
            1,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short_l1.bin"),
            1,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink_l1.bin"),
            1,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51_l1.bin"),
            1,
        );
    }

    #[test]
    fn cm_level3_matches_c() {
        const W0: [[i16; 4]; 5] = [
            [28600, 3700, 3700, 0],
            [25200, 10000, 0, 0],
            [28000, 5600, 500, 0],
            [30500, 5000, 1400, 800],
            [31000, 2700, 0, 300],
        ];
        let expected = include_bytes!("../tests/fixtures/cm_level3.bin");
        let mut c = Cm::new(5, 18, 1000, 20);
        c.prior(&W0, 60);
        c.second(128);
        c.set_dlim(15);
        let mut e = Encoder::new();
        let mut probs = [0u32; 16];
        let mut dqs = [0u32; 16];
        for i in 0..4096u32 {
            let st = (i % 5) as usize;
            let sel = ((i * 7) % 1000) as usize;
            let h = i.wrapping_mul(2_654_435_761);
            let bit = ((i * 37) >> 3 & 1) as i32;
            let pi = (i % 16) as usize;
            let mut dq = dqs[pi];
            c.bit(
                st,
                sel,
                h,
                &mut probs[pi],
                bit,
                Some(&mut e),
                None,
                Some(&mut dq),
            );
            dqs[pi] = dq;
        }
        assert_eq!(e.finish(), &expected[..]);
    }

    #[test]
    fn level3_bulk_matches_c() {
        check_bulk_level(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k_l3.bin"),
            3,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short_l3.bin"),
            3,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink_l3.bin"),
            3,
        );
        check_bulk_level(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51_l3.bin"),
            3,
        );
    }

    #[test]
    fn level1_decoder_round_trips() {
        check_decode_level(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k_l1.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_tone48k.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_tone48k.bin"),
            1,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short_l1.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_short.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_short.bin"),
            1,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink_l1.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_noise_pink.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_noise_pink.bin"),
            1,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51_l1.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_surround51.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_surround51.bin"),
            1,
        );
    }

    #[test]
    fn level3_decoder_round_trips() {
        check_decode_level(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k_l3.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_tone48k.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_tone48k.bin"),
            3,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short_l3.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_short.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_short.bin"),
            3,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink_l3.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_noise_pink.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_noise_pink.bin"),
            3,
        );
        check_decode_level(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51_l3.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_surround51.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_surround51.bin"),
            3,
        );
    }

    #[test]
    fn audio_decoder_round_trips() {
        check_decode(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_tone48k.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_tone48k.bin"),
        );
        check_decode(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_short.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_short.bin"),
        );
        check_decode(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_noise_pink.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_noise_pink.bin"),
        );
        check_decode(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_surround51.bin"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_surround51.bin"),
        );
    }

    #[test]
    fn bulk_stream_matches_c() {
        check_bulk(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_tone48k.bin"),
        );
        check_bulk(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_short.bin"),
        );
        check_bulk(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_noise_pink.bin"),
        );
        check_bulk(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_bulk_surround51.bin"),
        );
    }

    #[test]
    fn type_stream_matches_c() {
        check_type(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_tone48k.bin"),
        );
        check_type(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_short.bin"),
        );
        check_type(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_noise_pink.bin"),
        );
        check_type(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_type_surround51.bin"),
        );
    }

    #[test]
    fn mode_stream_matches_c() {
        check_mode(
            include_bytes!("../../../tests/data/tone48k.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_tone48k.bin"),
        );
        check_mode(
            include_bytes!("../../../tests/data/short.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_short.bin"),
        );
        check_mode(
            include_bytes!("../../../tests/data/noise_pink.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_noise_pink.bin"),
        );
        check_mode(
            include_bytes!("../../../tests/data/surround51.ogg"),
            include_bytes!("../tests/fixtures/vorbis_audio_mode_surround51.bin"),
        );
    }

    #[test]
    fn all_packets_round_trip() {
        check_file(include_bytes!("../../../tests/data/tone48k.ogg"));
        check_file(include_bytes!("../../../tests/data/short.ogg"));
        check_file(include_bytes!("../../../tests/data/noise_pink.ogg"));
        check_file(include_bytes!("../../../tests/data/surround51.ogg"));
    }
}

// ---------------------------------------------------------------------------
// Model-coded audio payload (level 0: plain packed-bit residue coder).

const A_USED: usize = 0;
const A_FZERO: usize = 1;
const A_FLEN: usize = 2;
const A_FMAG: usize = 3;
const A_CLASS: usize = 4;
const A_NGLOB: usize = 5;
const A_RZERO: usize = 5;
const A_RSIGN: usize = 6;
const A_RONE: usize = 7;
const A_RLEN: usize = 8;
const A_RMANT: usize = 9;
const A_NTAB: usize = 10;

const AR_HIST2: u32 = 4;
const AR_PLEN: u32 = 8;
const AR_MAGB: usize = 8;
const AR_LOW2: u32 = 4;
const AR_TRI: u32 = 28;
const AR_NRES: u32 = 4;
const AR_NPASS: usize = 8;
const AR_NCH: u32 = 4;
const AR_NPART: u32 = 1024;
const AR_MAXIDX: usize = 0x2000;
const AR_NBIN: u32 = (AR_MAXIDX as u32) / 4;
const AR_ILOG: u32 = 16;
const AR_MCLS: u32 = 16;
const AR_RZCH: u32 = 2 * 2 * 2 * AR_NBIN;

const VB_NSLOT: u32 = 32;
const VB_MAXFLOOR: u32 = 4;
const VB_MAXPOST: u32 = 256;
const VB_TBANK: usize = 8;
const VB_TSIZE: usize = 256;
const VB_MEMSZ: usize = (AR_NRES * AR_NPASS as u32 * AR_MAXIDX as u32 * AR_NCH) as usize;

const AR_TRIB: [u32; AR_MAGB + 1] = [0, 0, 1, 3, 6, 10, 15, 21, 28];

const VB_FZ0: u8 = 0x01;
const VB_FZNZ: u8 = 0x02;
const VB_FZP: u8 = 0x04;
const VB_FZN: u8 = 0x08;
const VB_FZ1: u8 = 0x10;
const VB_FZ2: u8 = 0x20;
const VB_FZALL: u8 = 0x3f;

const CM_NST: usize = 5;
const CM_BITS: u32 = 18;
const CM_SEL: usize = 200;

const VB_DPLIM: i32 = 15;
const VB_DPN: usize = 14;
const VB_DPSZ: usize = AR_NRES as usize * VB_DPN * AR_NCH as usize * AR_MAXIDX;
const VB_GATE_NB: usize = 64;
const VB_GATE_MAX: u32 = 1023;
const VB_GATE_SZ: usize = CM_NST * VB_NSLOT as usize * VB_GATE_NB;
const VB_GATE_T: u32 = 655;

const CM_W0: [[i16; 4]; CM_NST] = [
    [28600, 3700, 3700, 0],
    [25200, 10000, 0, 0],
    [28000, 5600, 500, 0],
    [30500, 5000, 1400, 800],
    [31000, 2700, 0, 300],
];

/// Audio tuning derived from the effort level, stream size and headers.
#[derive(Debug, Clone, Copy)]
pub struct Tune {
    /// Effort level (0, 1 or 3).
    pub level: usize,
    /// Context-mixer history bits.
    pub cm_bits: u32,
    /// Interleave shift.
    pub ish: u32,
    /// Classification partition shift.
    pub csh: u32,
    /// Zero context shift.
    pub zsh: u32,
}

impl Tune {
    /// Defaults for an effort level, as used by the audio-only tests.
    pub fn level(level: usize) -> Self {
        Self {
            level,
            cm_bits: CM_BITS,
            ish: 0,
            csh: 0,
            zsh: 0,
        }
    }
}

fn mcls(v: i32) -> u32 {
    let a = v.unsigned_abs();
    if a == 0 {
        0
    } else if a == 1 {
        1
    } else if a <= 3 {
        2
    } else if a <= 7 {
        3
    } else {
        4
    }
}

fn cm_hpre(a: u32, b: u32, c: u32, d: u32) -> u32 {
    a.wrapping_mul(200_002_979)
        .wrapping_add(b.wrapping_mul(30_005_491))
        .wrapping_add(c.wrapping_mul(50_004_239))
        .wrapping_add(d.wrapping_mul(70_004_807))
}

fn cm_hpx(a: u32, b: u32, c: u32, d: u32) -> u32 {
    (a >> 2) ^ (b >> 3) ^ (c >> 4) ^ (d >> 5)
}

fn cm_hst(base: u32, xr: u32, e: u32) -> u32 {
    let h = base.wrapping_add(e.wrapping_mul(110_002_499));
    h ^ (h >> 9) ^ xr ^ (e >> 6)
}

fn ar_sizes() -> [u32; A_NTAB] {
    let mut s = [0u32; A_NTAB];
    s[A_USED] = AR_HIST2;
    s[A_FZERO] = VB_MAXFLOOR * AR_HIST2 * VB_MAXPOST;
    s[A_FLEN] = VB_MAXFLOOR * AR_PLEN * VB_MAXPOST * 8;
    s[A_FMAG] = VB_MAXFLOOR * VB_MAXPOST * AR_TRI * AR_LOW2;
    s[A_CLASS] = AR_NRES * AR_NPART * 16;
    s[A_RZERO] = AR_NRES * 2 * 2 * 2 * AR_NBIN * AR_NCH;
    s[A_RSIGN] = AR_NRES * 2 * 2 * 2 * AR_HIST2 * AR_ILOG * AR_NCH;
    s[A_RONE] = AR_NRES * 2 * AR_MCLS * 2 * AR_ILOG * AR_NCH;
    s[A_RLEN] = AR_NRES * AR_MCLS * AR_NCH * 8;
    s[A_RMANT] = AR_NRES * AR_MAGB as u32 * AR_MCLS * AR_NCH * AR_LOW2;
    s
}

struct Arena {
    ar: Vec<u32>,
    ab: [u32; A_NTAB],
    sizes: [u32; A_NTAB],
    aglob: u32,
    astep: u32,
    ai: [u8; VB_NSLOT as usize],
    ad: [u8; VB_NSLOT as usize],
}

impl Arena {
    fn new() -> Self {
        let sizes = ar_sizes();
        let mut ab = [0u32; A_NTAB];
        let mut at = 0u32;
        for i in 0..A_NGLOB {
            ab[i] = at;
            at += sizes[i];
        }
        let aglob = at;
        ab[A_RZERO] = 0;
        let astep = sizes[A_RZERO];
        at = aglob + VB_NSLOT * astep;
        for i in A_RZERO + 1..A_NTAB {
            ab[i] = at;
            at += sizes[i] * VB_NSLOT;
        }
        Self {
            ar: vec![0u32; at as usize],
            ab,
            sizes,
            aglob,
            astep,
            ai: [0; VB_NSLOT as usize],
            ad: [0; VB_NSLOT as usize],
        }
    }

    fn mark_clear(&mut self, k: usize) {
        if k < self.ai.len() {
            self.ai[k] = 0;
        }
    }

    fn slot(&mut self, k: u32) -> u32 {
        let at = self.aglob + k * self.astep;
        let ki = k as usize;
        if self.ai[ki] == 0 {
            if self.ad[ki] != 0 {
                let n = self.astep as usize;
                self.ar[at as usize..at as usize + n].fill(0);
                for i in A_RZERO + 1..A_NTAB {
                    let cells = (self.sizes[i] / (AR_NRES * AR_NCH)) as usize;
                    for j in 0..(AR_NRES * AR_NCH) as usize {
                        let base = self.ab[i] as usize + (j * VB_NSLOT as usize + ki) * cells;
                        self.ar[base..base + cells].fill(0);
                    }
                }
            }
            self.ai[ki] = 1;
            self.ad[ki] = 1;
        }
        at
    }

    fn atab(&self, t: usize, idx: u32) -> u32 {
        self.ab[t] + idx
    }

    fn rs_ctx(&mut self, b: &Book, q: u32, pass: u32, ish: u32) -> RsCtx {
        let slot = b.slot;
        let base = self.slot(slot);
        let tab0 = base + q * (self.sizes[A_RZERO] / AR_NRES);
        let mut tab = [0u32; 4];
        let mut cs = [0u32; 4];
        for (idx, i) in (A_RZERO + 1..A_NTAB).enumerate() {
            let cells = self.sizes[i] / (AR_NRES * AR_NCH);
            tab[idx] = self.ab[i] + (q * AR_NCH * VB_NSLOT + slot) * cells;
            cs[idx] = VB_NSLOT * cells;
        }
        let mr = (q as usize * AR_NPASS + if pass != 0 { pass as usize - 1 } else { 0 })
            * AR_MAXIDX
            * AR_NCH as usize;
        let mw = (q as usize * AR_NPASS + pass as usize) * AR_MAXIDX * AR_NCH as usize;
        RsCtx {
            slot,
            dpb: q as usize * VB_DPN * AR_NCH as usize * AR_MAXIDX,
            tab0,
            tab,
            cs,
            mr,
            mw,
            is: ish,
        }
    }
}

struct RsCtx {
    slot: u32,
    dpb: usize,
    tab0: u32,
    tab: [u32; 4],
    cs: [u32; 4],
    mr: usize,
    mw: usize,
    is: u32,
}

/// Level-0 audio payload encoder (`payload` with a plain residue coder).
pub struct BulkEncoder {
    arena: Arena,
    fpl: Vec<u8>,
    hu: u8,
    fh: [u8; 4],
    sh: [u8; 4],
    mh: [u8; 4],
    psl: u32,
    mem: Vec<u8>,
    ys: Vec<u32>,
    cl: Vec<u32>,
    tailp: Vec<u16>,
    tailc: Vec<u8>,
    fclass: Model,
    eb: Encoder,
    cm_mask: u8,
    cm: Option<Cm>,
    nv0: [i32; 4],
    nidx: [u32; 4],
    nrun: [u32; 4],
    nxv: i32,
    npch: i32,
    nstarted: bool,
    gate: Vec<u32>,
    gate_n: Vec<u32>,
    gate_rate: Vec<u32>,
    mavg: Vec<u16>,
    dp: Vec<u32>,
    ish: u32,
    csh: u32,
    zsh: u32,
}

impl Default for BulkEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl BulkEncoder {
    /// Create the payload coder with fresh probabilities.
    pub fn new() -> Self {
        Self::new_level(0)
    }

    /// Create the payload coder for effort `level`.
    pub fn new_level(level: usize) -> Self {
        Self::new_level_with(level, Encoder::new())
    }

    /// Create the payload coder for effort `level` on an existing stream.
    pub fn new_level_with(level: usize, eb: Encoder) -> Self {
        Self::new_level_tuned(Tune::level(level), eb)
    }

    /// Create the payload coder from a full tuning record.
    pub fn new_level_tuned(tune: Tune, eb: Encoder) -> Self {
        let level = tune.level;
        let cm_mask = match level {
            0 => 0,
            1 => 5,
            3 => 31,
            _ => panic!("unsupported Vorbis effort level"),
        };
        let (lr, nsel, gate, mavg, dp) = match level {
            0 => (7, CM_SEL, false, false, false),
            1 => (7, CM_SEL, false, false, false),
            3 => (20, CM_SEL * 5, true, true, true),
            _ => panic!("unsupported Vorbis effort level"),
        };
        let mut cm = if cm_mask != 0 {
            Some(Cm::new(CM_NST, tune.cm_bits, nsel, lr))
        } else {
            None
        };
        if let Some(c) = cm.as_mut() {
            if level == 3 {
                c.prior(&CM_W0, 3 * lr);
                c.second(VB_NSLOT * AR_NCH);
                c.set_dlim(VB_DPLIM);
            }
        }
        let gate_rate = if gate {
            (0..=VB_GATE_MAX as usize)
                .map(|i| 131_072 / (2 * i as u32 + 3))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            arena: Arena::new(),
            fpl: vec![0; (VB_MAXFLOOR * VB_MAXPOST) as usize],
            hu: 0,
            fh: [0; 4],
            sh: [0; 4],
            mh: [0; 4],
            psl: 0,
            mem: vec![0; VB_MEMSZ],
            ys: Vec::new(),
            cl: Vec::new(),
            tailp: vec![0x8000; VB_TBANK * VB_TSIZE],
            tailc: vec![0; VB_TBANK * VB_TSIZE],
            fclass: crate::codebook::vorbis_fclass_model(),
            eb,
            cm_mask,
            cm,
            nv0: [0; 4],
            nidx: [0; 4],
            nrun: [0; 4],
            nxv: 0,
            npch: -1,
            nstarted: false,
            gate: if gate {
                vec![0; VB_GATE_SZ]
            } else {
                Vec::new()
            },
            gate_n: if gate {
                vec![0; VB_GATE_SZ]
            } else {
                Vec::new()
            },
            gate_rate,
            mavg: if mavg { vec![0; VB_MEMSZ] } else { Vec::new() },
            dp: if dp { vec![0; VB_DPSZ] } else { Vec::new() },
            ish: tune.ish,
            csh: tune.csh,
            zsh: tune.zsh,
        }
    }

    /// Reset per-link state while keeping the models and tuned shifts.
    pub fn reset_link(&mut self, eb: Encoder) {
        self.fpl.fill(0);
        self.hu = 0;
        self.fh = [0; 4];
        self.sh = [0; 4];
        self.mh = [0; 4];
        self.psl = 0;
        self.mem.fill(0);
        self.ys.clear();
        self.cl.clear();
        self.eb = eb;
        self.mavg.fill(0);
    }

    /// Update the tier shifts for subsequent packets.
    pub fn set_shifts(&mut self, ish: u32, csh: u32, zsh: u32) {
        self.ish = ish;
        self.csh = csh;
        self.zsh = zsh;
    }

    /// Clear arena state for slots replaced by a new setup.
    pub fn clear_slots(&mut self, clears: &[bool]) {
        for (k, &c) in clears.iter().enumerate() {
            if c {
                self.arena.mark_clear(k);
            }
        }
    }

    fn abit(&mut self, at: u32, bit: u32) -> u32 {
        let p = &mut self.arena.ar[at as usize];
        self.eb.encode_bit_packed(p, 8, bit != 0);
        bit
    }

    fn rbit(&mut self, at: u32, bit: u32) -> u32 {
        let p = &mut self.arena.ar[at as usize];
        self.eb.encode_bit_packed(p, RC_ALIM as i32, bit != 0);
        bit
    }

    fn cbit_tail(&mut self, s: usize, b: u32) -> u32 {
        self.eb.encode_bit_ad(
            &mut self.tailp[s],
            &mut self.tailc[s],
            RC_ALIM as i32,
            b != 0,
        );
        b
    }

    fn fl_val(&mut self, f: u32, i: u32, h: &mut u8, v: u32) -> u32 {
        let pl_idx = (f * VB_MAXPOST + i) as usize;
        let o = self
            .arena
            .atab(A_FZERO, (f * AR_HIST2 + u32::from(*h)) * VB_MAXPOST + i);
        let b = self.abit(o, u32::from(v != 0));
        *h = ((b as u8) + *h * 2) & 3;
        if b == 0 {
            self.fpl[pl_idx] = 0;
            return 0;
        }
        let mut nb = ilog(v >> 1);
        let o = self.arena.atab(
            A_FLEN,
            ((f * AR_PLEN + u32::from(self.fpl[pl_idx])) * VB_MAXPOST + i) * 8,
        );
        let mut idx = 1u32;
        for k in (0..3).rev() {
            let b = self.abit(o + idx, (nb >> k) & 1);
            idx = idx * 2 + b;
        }
        nb = idx - 8;
        self.fpl[pl_idx] = nb as u8;
        let o = self.arena.atab(
            A_FMAG,
            ((f * VB_MAXPOST + i) * AR_TRI + AR_TRIB[nb as usize]) * AR_LOW2,
        );
        let mut r = 1u32;
        let mut a = 0u32;
        for t in 0..nb {
            let k = nb - 1 - t;
            let b = self.abit(o + t * AR_LOW2 + a, (v >> k) & 1);
            r = r * 2 + b;
            a = (a * 2 + b) & 3;
        }
        r
    }

    fn rs_cls(&mut self, q: u32, p: u32, v: u32) -> u32 {
        let p = p.min(AR_NPART - 1) >> self.csh;
        let o = self.arena.atab(A_CLASS, (q * AR_NPART + p) * 16);
        let mut idx = 1u32;
        for k in (0..4).rev() {
            let b = self.abit(o + idx, (v >> k) & 1);
            idx = idx * 2 + b;
        }
        idx - 16
    }

    fn rs_init(&mut self, b: &Book, q: u32, pass: u32) -> RsCtx {
        self.arena.rs_ctx(b, q, pass, self.ish)
    }

    fn rs_val(&mut self, s: &RsCtx, c: u32, ch: u32, v: i32, f: u8) -> i32 {
        if self.cm_mask == 0 {
            self.rs_val_plain(s, c, ch, v)
        } else if self.cm_mask == 5 {
            self.rs_val_cm(s, c, ch, v, f)
        } else {
            self.rs_val_cm3(s, c, ch, v, f)
        }
    }

    fn cm_step(&mut self, ch: u32, c: u32, rv: i32) {
        self.nv0[ch as usize] = rv;
        self.nidx[ch as usize] = c;
        self.nxv = rv;
        self.npch = ch as i32;
        self.nstarted = true;
    }

    fn rs_val_plain(&mut self, s: &RsCtx, c: u32, ch: u32, v: i32) -> i32 {
        let la = u32::from(self.fh[0]);
        let zb = (c / 4) >> self.zsh;
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        let t = self.rbit(o, u32::from(v != 0));
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        let mut mag = v.unsigned_abs();
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = self.rbit(o, u32::from(v < 0));
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = self.rbit(o, u32::from(mag == 1));
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            let mut nb = ilog(mag) - 2;
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for k in (0..3).rev() {
                let t = self.rbit(o + idx, (nb >> k) & 1);
                idx = idx * 2 + t;
            }
            nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a = 1u32;
            for k in (0..=nb).rev() {
                let t = self.rbit(o + (a & 3), (mag >> k) & 1);
                a = a * 2 + t;
            }
            mag = a;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        if sg != 0 {
            -(mag as i32)
        } else {
            mag as i32
        }
    }

    fn rs_val_cm(&mut self, s: &RsCtx, c: u32, ch: u32, v: i32, f: u8) -> i32 {
        let la = u32::from(self.fh[0]);
        let zb = (c / 4) >> self.zsh;
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        if self.nstarted && self.nidx[ch as usize] + 1 == c {
            self.nrun[ch as usize] += 1;
        } else {
            self.nrun[ch as usize] = 0;
        }
        let c1 = if self.nrun[ch as usize] >= 1 {
            mcls(self.nv0[ch as usize])
        } else {
            0
        };
        let cx = if self.nstarted && self.npch != ch as i32 {
            mcls(self.nxv)
        } else {
            0
        };
        let memf = (m & 3) + 4 * (m >> 7);
        let psel = (((c1 * 5 + cx) * 2 + (ch & 1)) * 4 + (m & 3)) as usize;
        let phb = cm_hpre(s.slot, ch, c, memf);
        let phx = cm_hpx(s.slot, ch, c, memf);
        let t = if (f & (VB_FZ0 | VB_FZNZ)) != (VB_FZ0 | VB_FZNZ) {
            u32::from(f & VB_FZ0 == 0)
        } else {
            let cm = self.cm.as_mut().unwrap();
            u32::from(
                cm.plain(
                    0,
                    psel,
                    cm_hst(phb, phx, 0),
                    &mut self.arena.ar[o as usize],
                    i32::from(v != 0),
                    Some(&mut self.eb),
                    None,
                ) != 0,
            )
        };
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            self.cm_step(ch, c, 0);
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        let mut mag = v.unsigned_abs();
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = if (f & (VB_FZP | VB_FZN)) != (VB_FZP | VB_FZN) {
            u32::from(f & VB_FZP == 0)
        } else {
            self.rbit(o, u32::from(v < 0))
        };
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = if (f & (VB_FZ1 | VB_FZ2)) != (VB_FZ1 | VB_FZ2) {
            u32::from(f & VB_FZ2 == 0)
        } else {
            let cm = self.cm.as_mut().unwrap();
            u32::from(
                cm.plain(
                    2,
                    psel,
                    cm_hst(phb, phx, 2),
                    &mut self.arena.ar[o as usize],
                    i32::from(mag == 1),
                    Some(&mut self.eb),
                    None,
                ) != 0,
            )
        };
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            let mut nb = ilog(mag) - 2;
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for k in (0..3).rev() {
                let t = self.rbit(o + idx, (nb >> k) & 1);
                idx = idx * 2 + t;
            }
            nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a = 1u32;
            for k in (0..=nb).rev() {
                let t = self.rbit(o + (a & 3), (mag >> k) & 1);
                a = a * 2 + t;
            }
            mag = a;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        let rv = if sg != 0 { -(mag as i32) } else { mag as i32 };
        self.cm_step(ch, c, rv);
        rv
    }

    #[allow(clippy::too_many_arguments)]
    fn gate_bit_impl(
        gate: &mut [u32],
        gate_n: &mut [u32],
        gate_rate: &[u32],
        eb: &mut Encoder,
        st: usize,
        slot: u32,
        p: &mut u32,
        p0: u32,
        bit: u32,
    ) -> u32 {
        if std::env::var_os("GDBG").is_some() {
            eprintln!("G {} {} {}", st, p0, bit);
        }
        let side = p0 < 32768;
        let q = if side { p0 } else { 65536 - p0 };
        let lg = ilog(q);
        let b = lg * 2 + if lg >= 2 { (q >> (lg - 2)) & 1 } else { 0 };
        let idx = st * VB_NSLOT as usize * VB_GATE_NB
            + slot as usize * VB_GATE_NB
            + usize::from(side) * (VB_GATE_NB / 2)
            + b as usize;
        if gate_n[idx] == 0 {
            gate[idx] = (65536 - p0) << 12;
        }
        let p1 = (gate[idx] >> 12).clamp(16, 65520);
        eb.encode_bit_raw(65536 - p1, bit != 0);
        let dlt = (if bit != 0 { 1i64 << 28 } else { 0 }) - i64::from(gate[idx]);
        gate[idx] = (i64::from(gate[idx])
            + ((dlt * i64::from(gate_rate[gate_n[idx] as usize])) >> 16))
            as u32;
        if gate_n[idx] < VB_GATE_MAX {
            gate_n[idx] += 1;
        }
        *p = adapt_packed(*p, RC_ALIM as i32, bit != 0);
        bit
    }

    #[allow(clippy::too_many_arguments)]
    fn cm3_bit(
        &mut self,
        st: usize,
        sel: usize,
        h: u32,
        o: u32,
        bit: u32,
        dq: usize,
        slot: u32,
    ) -> u32 {
        let o = o as usize;
        let p0 = packed_prob(self.arena.ar[o]);
        if !(VB_GATE_T..=65536 - VB_GATE_T).contains(&p0) {
            Self::gate_bit_impl(
                &mut self.gate,
                &mut self.gate_n,
                &self.gate_rate,
                &mut self.eb,
                st,
                slot,
                &mut self.arena.ar[o],
                p0,
                bit,
            )
        } else {
            u32::from(
                self.cm.as_mut().unwrap().bit(
                    st,
                    sel,
                    h,
                    &mut self.arena.ar[o],
                    bit as i32,
                    Some(&mut self.eb),
                    None,
                    Some(&mut self.dp[dq]),
                ) != 0,
            )
        }
    }

    fn rs_val_cm3(&mut self, s: &RsCtx, c: u32, ch: u32, v: i32, f: u8) -> i32 {
        let la = u32::from(self.fh[0]);
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let a = self.mavg[mw];
        let ab = if a < 16 {
            0u32
        } else if a < 112 {
            1
        } else if a < 224 {
            2
        } else if a < 560 {
            3
        } else {
            4
        };
        let zb = c / 16 * 4 + ab.min(3);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        if self.nstarted && self.nidx[ch as usize] + 1 == c {
            self.nrun[ch as usize] += 1;
        } else {
            self.nrun[ch as usize] = 0;
        }
        let c1 = if self.nrun[ch as usize] >= 1 {
            mcls(self.nv0[ch as usize])
        } else {
            0
        };
        let cx = if self.nstarted && self.npch != ch as i32 {
            mcls(self.nxv)
        } else {
            0
        };
        let memf = (m & 3) + 4 * (m >> 7);
        let psg = (((c1 * 5 + cx) * 2 + (ch & 1)) * 4 + (m & 3)) as usize;
        let psel = psg + CM_SEL * ab as usize;
        let phb = cm_hpre(s.slot, ch, c, memf);
        let phx = cm_hpx(s.slot, ch, c, memf);
        let h0 = cm_hst(phb, phx, 0);
        let h1 = cm_hst(phb, phx, 1);
        let h2 = cm_hst(phb, phx, 2);
        let h3 = cm_hst(phb, phx, 3);
        let h4 = cm_hst(phb, phx, 4);
        self.cm.as_mut().unwrap().set_sel2(s.slot * AR_NCH + ch);
        let dpq = s.dpb + ch as usize * AR_MAXIDX + c as usize;
        let dqstep = AR_NCH as usize * AR_MAXIDX;
        let t = if (f & (VB_FZ0 | VB_FZNZ)) != (VB_FZ0 | VB_FZNZ) {
            u32::from(f & VB_FZ0 == 0)
        } else {
            self.cm3_bit(0, psel, h0, o, u32::from(v != 0), dpq, s.slot)
        };
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            self.mavg[mw] = (u32::from(self.mavg[mw]) * 6 / 7) as u16;
            self.cm_step(ch, c, 0);
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        let mut mag = v.unsigned_abs();
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = if (f & (VB_FZP | VB_FZN)) != (VB_FZP | VB_FZN) {
            u32::from(f & VB_FZP == 0)
        } else {
            self.cm3_bit(1, psg, h1, o, u32::from(v < 0), dpq + dqstep, s.slot)
        };
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = if (f & (VB_FZ1 | VB_FZ2)) != (VB_FZ1 | VB_FZ2) {
            u32::from(f & VB_FZ2 == 0)
        } else {
            self.cm3_bit(
                2,
                psel,
                h2,
                o,
                u32::from(mag == 1),
                dpq + 2 * dqstep,
                s.slot,
            )
        };
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            let mut nb = ilog(mag) - 2;
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for k in (0..3).rev() {
                let dq = dpq + (2 + idx as usize) * dqstep;
                let b = self.cm3_bit(3, psel, h3, o + idx, (nb >> k) & 1, dq, s.slot);
                idx = idx * 2 + b;
            }
            nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a2 = 1u32;
            for k in (0..=nb).rev() {
                let dq = dpq + (10 + (a2 & 3) as usize) * dqstep;
                let b = self.cm3_bit(4, psel, h4, o + (a2 & 3), (mag >> k) & 1, dq, s.slot);
                a2 = a2 * 2 + b;
            }
            mag = a2;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        self.mavg[mw] = (u32::from(self.mavg[mw]) * 6 / 7 + mag * 32) as u16;
        let rv = if sg != 0 { -(mag as i32) } else { mag as i32 };
        self.cm_step(ch, c, rv);
        rv
    }

    fn rs_sym(
        &mut self,
        bits: &mut BitBuf,
        books: &[Book],
        bi: u32,
        s: &RsCtx,
        g: u32,
        st: u32,
        il: u32,
    ) -> Option<()> {
        let b = &books[bi as usize];
        let e = bk_get(bits, b)?;
        let mut t = e;
        let (mut c, mut ch) = rs_pos(g, il);
        let fz = if self.cm_mask != 0 {
            &b.fz[..]
        } else {
            &[][..]
        };
        let fm = if self.cm_mask != 0 { b.fzm } else { VB_FZALL };
        let mut fw = 1u32;
        if !fz.is_empty() {
            for _ in 0..b.dim.saturating_sub(1) {
                fw *= b.nv;
            }
        }
        let mut pre = 0u32;
        let mut np = 1u32;
        for k in 0..b.dim as usize {
            let chc = ch.min(3);
            let d = if !b.dig.is_empty() {
                b.dig[e as usize * b.dim as usize + k] as i32
            } else {
                let next = ((u64::from(t) * u64::from(b.divmul)) >> b.divshift) as u32;
                let d = b.mult[(t - next * b.nv) as usize] as i32 - b.off as i32;
                t = next;
                d
            };
            let f = if !fz.is_empty() {
                fz[(k as u32 * fw + pre) as usize]
            } else {
                fm
            };
            self.rs_val(s, c, chc, d, f);
            if !fz.is_empty() {
                let di = d + b.off as i32;
                if di < 0 || di >= b.base as i32 {
                    return None;
                }
                pre += b.inv[di as usize] * np;
                np *= b.nv;
            }
            if il != 0 {
                ch += st;
                while ch >= il {
                    ch -= il;
                    c += 1;
                }
            } else {
                c += st;
            }
        }
        Some(())
    }

    fn rs_part(
        &mut self,
        bits: &mut BitBuf,
        books: &[Book],
        r: &Residue,
        bi: u32,
        q: u32,
        pass: u32,
        g: u32,
        il: u32,
    ) -> Option<()> {
        let b = &books[bi as usize];
        let s = self.rs_init(b, q, pass);
        if r.kind == 0 {
            let st = r.psz / b.dim;
            if st * b.dim != r.psz {
                return None;
            }
            for i in 0..st {
                self.rs_sym(bits, books, bi, &s, g + i, st, il)?;
            }
        } else {
            let mut i = 0;
            while i < r.psz {
                self.rs_sym(bits, books, bi, &s, g + i, 1, il)?;
                i += b.dim;
            }
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn residue(
        &mut self,
        setup: &crate::setup_codec::Setup,
        bits: &mut BitBuf,
        rno: u32,
        r: &Residue,
        nz: &[bool],
        cmap: &[u8],
        n: u32,
    ) -> Option<()> {
        let cb = &setup.books[r.cbook as usize];
        let mut jmap = Vec::new();
        for i in 0..nz.len() {
            if nz[i] {
                jmap.push(cmap[i]);
            }
        }
        let nc = jmap.len();
        if nc == 0 {
            return Some(());
        }
        let (il, vch, end) = if r.kind == 2 {
            (nz.len() as u32, 1usize, r.end.min(n * nz.len() as u32))
        } else {
            (0, nc, r.end.min(n))
        };
        if end <= r.beg {
            return Some(());
        }
        let np = (end - r.beg) / r.psz;
        if np == 0 {
            return Some(());
        }
        let pv = cb.dim as usize;
        if std::env::var_os("RESDBG").is_some() {
            eprintln!(
                "RES {} np {} pv {} vch {} npass {} kind {} ncl {} beg {} end {} cbook {}",
                rno, np, pv, vch, r.npass, r.kind, r.ncl, r.beg, r.end, r.cbook
            );
        }
        let w = np as usize + pv;
        self.cl.resize(vch * w, 0);
        self.cl[vch * w - 1] = 0;
        let q = rno & 3;
        for pass in 0..r.npass {
            let mut pc = 0usize;
            while pc < np as usize {
                if pass == 0 {
                    for j in 0..vch {
                        let cw = bk_get(bits, cb)?;
                        cw_split(r, cw, &mut self.cl[j * w + pc..j * w + pc + pv], pv)?;
                        for k in 0..pv {
                            self.cl[j * w + pc + k] =
                                self.rs_cls(q, (pc + k) as u32, self.cl[j * w + pc + k]);
                        }
                    }
                }
                for _ in 0..pv {
                    if pc >= np as usize {
                        break;
                    }
                    for j in 0..vch {
                        let cls = self.cl[j * w + pc];
                        if cls >= r.ncl {
                            return None;
                        }
                        let bn = r.book[cls as usize][pass as usize];
                        if bn >= 0 {
                            self.rs_part(
                                bits,
                                &setup.books,
                                r,
                                bn as u32,
                                q,
                                pass,
                                r.beg + pc as u32 * r.psz,
                                il,
                            )?;
                        }
                    }
                    pc += 1;
                }
            }
        }
        Some(())
    }

    fn fl_put_choices(
        &mut self,
        setup: &crate::setup_codec::Setup,
        f: &Floor,
        y: &[u32; crate::floor::VB_MAXPOST],
        classes: &[u32; crate::floor::VB_MAXPART],
    ) -> Option<()> {
        let mut post = 2usize;
        for i in 0..f.parts as usize {
            let c = f.pcls[i] as usize;
            let cd = f.cdim[c] as usize;
            let cs = u32::from(f.csub[c]);
            let mut cv = 0u32;
            if cs != 0 {
                for k in 0..cd {
                    let mut j = 0u32;
                    while j < 1u32 << cs {
                        let b = f.csb[c][j as usize];
                        let mx = if b < 0 {
                            1
                        } else {
                            setup.books[b as usize].ent
                        };
                        if y[post + k] < mx {
                            break;
                        }
                        j += 1;
                    }
                    if j >= 1u32 << cs {
                        return None;
                    }
                    cv |= j << (k as u32 * cs);
                }
                self.fclass
                    .encode(&mut self.eb, classes[i].wrapping_sub(cv));
            }
            let _ = cv;
            post += cd;
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn payload(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        bits: &mut BitBuf,
        md: usize,
        choices: bool,
    ) -> Option<()> {
        let mp = &setup.maps[setup.modes.mdmap[md] as usize];
        let long = setup.modes.blockflag[md] != 0;
        let n = if long { info.block1 } else { info.block0 } / 2;
        let ch = info.channels as usize;
        if self.ys.len() < ch * VB_MAXPOST as usize {
            self.ys = vec![0; ch * VB_MAXPOST as usize];
        }
        let mut nz = vec![false; ch];
        for k in 0..ch {
            let fno = u32::from(mp.fl[mp.mux[k] as usize]);
            let f = &setup.floors[fno as usize];
            let mut classes = [0u32; crate::floor::VB_MAXPART];
            let mut chc = choices;
            let mut y = [0u32; crate::floor::VB_MAXPOST];
            let u = fl_get(bits, &setup.books, f, &mut y, &mut classes, &mut chc)?;
            let u = self.abit(self.arena.atab(A_USED, u32::from(self.hu)), u32::from(u)) != 0;
            self.hu = ((u as u8) + self.hu * 2) & 3;
            nz[k] = u;
            if u {
                let mut h = 0u8;
                for i in 0..f.posts as usize {
                    let p = f.srt[i] as u32;
                    let v = y[p as usize];
                    y[p as usize] = self.fl_val(fno, p, &mut h, v);
                }
            }
            if chc {
                self.fl_put_choices(setup, f, &y, &classes)?;
            }
        }
        for i in 0..mp.nstep as usize {
            let a = mp.mag[i] as usize;
            let b = mp.ang[i] as usize;
            if nz[a] || nz[b] {
                nz[a] = true;
                nz[b] = true;
            }
        }
        for sub in 0..mp.sub as usize {
            let mut cmap = Vec::new();
            let mut snz = Vec::new();
            for j in 0..ch {
                if mp.mux[j] as usize == sub {
                    cmap.push(j as u8);
                    snz.push(nz[j]);
                }
            }
            if !cmap.is_empty() {
                let rno = u32::from(mp.rs[sub]);
                self.residue(
                    setup,
                    bits,
                    rno,
                    &setup.residues[rno as usize],
                    &snz,
                    &cmap,
                    n,
                )?;
            }
        }
        Some(())
    }

    fn packet_tail(&mut self, bits: &mut BitBuf) -> Option<()> {
        let mut prev = 0u32;
        while bits.remaining() > 0 {
            let n = bits.remaining().min(8) as u32;
            let val = bits.get(n)?;
            let mut idx = 1u32;
            let bank = (prev >> 4).min(VB_TBANK as u32 - 1) as usize * VB_TSIZE;
            for k in (0..n).rev() {
                let b = self.cbit_tail(bank + idx as usize, (val >> k) & 1);
                idx = idx * 2 + b;
            }
            prev = idx - (1u32 << n);
        }
        Some(())
    }

    /// Code one audio packet's payload (`payload` in `audio`).
    pub fn code_packet(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        pkt: &[u8],
        ty: u32,
    ) -> Option<usize> {
        let mut bits = BitBuf::new(pkt.to_vec());
        if bits.get(1)? != 0 {
            return None;
        }
        let d = ilog(setup.modes.nmode - 1);
        let md = bits.get(d)? as usize;
        if md >= setup.modes.nmode as usize {
            return None;
        }
        let long = setup.modes.blockflag[md] != 0;
        if long {
            bits.get(2)?;
        }
        let choices = ty & 2 != 0;
        self.payload(setup, info, &mut bits, md, choices)?;
        if ty & 4 != 0 {
            self.packet_tail(&mut bits)?;
        } else {
            if bits.remaining() >= 8 {
                return None;
            }
            if bits.remaining() > 0 {
                let v = bits.get(bits.remaining() as u32)?;
                if v != 0 {
                    return None;
                }
            }
        }
        Some(bits.pos().div_ceil(8))
    }

    /// Code a peeled packet (type 1) as a raw tail.
    pub fn code_peeled(&mut self, pkt: &[u8]) -> Option<()> {
        let mut bits = BitBuf::new(pkt.to_vec());
        self.packet_tail(&mut bits)
    }

    /// Bytes flushed into the bulk stream so far.
    pub fn len(&self) -> usize {
        self.eb.len()
    }

    /// Whether the bulk stream is still empty.
    pub fn is_empty(&self) -> bool {
        self.eb.is_empty()
    }

    /// Finish the bulk stream.
    pub fn finish(self) -> Vec<u8> {
        self.eb.finish()
    }
}

/// Level-0 audio encoder for the three archive streams.
pub struct AudioEncoder {
    /// Packet-type stream.
    pub ty: TypeEncoder,
    /// Mode/window stream.
    pub mode: ModeEncoder,
    /// Bulk payload stream.
    pub bulk: BulkEncoder,
}

impl Default for AudioEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEncoder {
    /// Create the audio encoder with fresh state.
    pub fn new() -> Self {
        Self::new_level(0)
    }

    /// Create the audio encoder for effort `level`.
    pub fn new_level(level: usize) -> Self {
        Self::new_level_with(level, Encoder::new())
    }

    /// Create the audio encoder for effort `level` on an existing bulk stream.
    pub fn new_level_with(level: usize, eb: Encoder) -> Self {
        Self::new_level_tuned(Tune::level(level), eb)
    }

    /// Create the audio encoder from a full tuning record.
    pub fn new_level_tuned(tune: Tune, eb: Encoder) -> Self {
        Self::new_level_tuned_with(tune, eb, Encoder::new())
    }

    /// Create the audio encoder from a tuning record and existing streams.
    pub fn new_level_tuned_with(tune: Tune, eb: Encoder, em: Encoder) -> Self {
        Self {
            ty: TypeEncoder::new(),
            mode: ModeEncoder::new_with(em),
            bulk: BulkEncoder::new_level_tuned(tune, eb),
        }
    }

    /// Code one raw audio packet.
    pub fn code_packet(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        pkt: &[u8],
        cont: bool,
    ) -> Option<()> {
        let ty = probe_type(setup, info, pkt)?;
        self.ty.code(ty);
        if ty == 1 {
            self.bulk.code_peeled(pkt)?;
            return Some(());
        }
        self.mode.code(setup, pkt, cont)?;
        self.bulk.code_packet(setup, info, pkt, ty).map(|_| ())
    }

    /// Code one raw audio packet, recording its length in the type stream.
    pub fn code_packet_open(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        pkt: &[u8],
        cont: bool,
        open: bool,
    ) -> Option<()> {
        let ty = probe_type(setup, info, pkt)?;
        self.ty.code(ty);
        if ty == 1 {
            if open {
                self.ty.code_len(pkt.len() as u32);
            }
            self.bulk.code_peeled(pkt)?;
            return Some(());
        }
        self.mode.code(setup, pkt, cont)?;
        let used = self.bulk.code_packet(setup, info, pkt, ty)?;
        if ty & 4 != 0 && open {
            self.ty.code_len((pkt.len() - used) as u32);
        }
        Some(())
    }

    /// Reset per-link state and swap to fresh streams.
    pub fn reset_link(&mut self, eb: Encoder, em: Encoder, et: Encoder) {
        self.ty.set_stream(et);
        self.mode.reset_link(em);
        self.bulk.reset_link(eb);
    }

    /// Update the tier shifts for subsequent packets.
    pub fn set_shifts(&mut self, ish: u32, csh: u32, zsh: u32) {
        self.bulk.set_shifts(ish, csh, zsh);
    }

    /// Clear arena state for slots replaced by a new setup.
    pub fn clear_slots(&mut self, clears: &[bool]) {
        self.bulk.clear_slots(clears);
    }

    /// Tag the three underlying streams with their archive ids.
    pub fn set_log_ids(&mut self, et: Option<u32>, em: Option<u32>, eb: Option<u32>) {
        self.ty.et.set_log_id(et);
        self.mode.em.set_log_id(em);
        self.bulk.eb.set_log_id(eb);
    }

    /// Take the current bulk stream out, leaving an empty encoder.
    pub fn take_stream(&mut self) -> Encoder {
        std::mem::replace(&mut self.bulk.eb, Encoder::new())
    }

    /// Install a bulk stream carrying this link's header bits.
    pub fn set_stream(&mut self, eb: Encoder) {
        self.bulk.eb = eb;
    }

    /// Finish the current link's streams without dropping the models.
    pub fn finish_link(&mut self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let eb = std::mem::replace(&mut self.bulk.eb, Encoder::new());
        let em = std::mem::replace(&mut self.mode.em, Encoder::new());
        let et = std::mem::replace(&mut self.ty.et, Encoder::new());
        (eb.finish(), em.finish(), et.finish())
    }

    /// Finish the bulk, mode and type streams.
    pub fn finish(self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        (self.bulk.finish(), self.mode.finish(), self.ty.finish())
    }
}

// ---------------------------------------------------------------------------
// Level-0 audio decoder.

/// Level-0 audio payload decoder (`payload` in decode mode).
pub struct BulkDecoder<'a> {
    arena: Arena,
    fpl: Vec<u8>,
    hu: u8,
    fh: [u8; 4],
    sh: [u8; 4],
    mh: [u8; 4],
    psl: u32,
    mem: Vec<u8>,
    cl: Vec<u32>,
    tailp: Vec<u16>,
    tailc: Vec<u8>,
    fclass: Model,
    db: Decoder<'a>,
    cm_mask: u8,
    cm: Option<Cm>,
    nv0: [i32; 4],
    nidx: [u32; 4],
    nrun: [u32; 4],
    nxv: i32,
    npch: i32,
    nstarted: bool,
    gate: Vec<u32>,
    gate_n: Vec<u32>,
    gate_rate: Vec<u32>,
    mavg: Vec<u16>,
    dp: Vec<u32>,
    ish: u32,
    csh: u32,
    zsh: u32,
}

impl<'a> BulkDecoder<'a> {
    /// Create the payload decoder over the bulk stream.
    pub fn new(data: &'a [u8]) -> Self {
        Self::new_level(data, 0)
    }

    /// Create the payload decoder for effort `level`.
    pub fn new_level(data: &'a [u8], level: usize) -> Self {
        Self::new_level_with(level, Decoder::new(data))
    }

    /// Create the payload decoder for effort `level` on an existing stream.
    pub fn new_level_with(level: usize, db: Decoder<'a>) -> Self {
        Self::new_level_tuned(Tune::level(level), db)
    }

    /// Create the payload decoder from a full tuning record.
    pub fn new_level_tuned(tune: Tune, db: Decoder<'a>) -> Self {
        let level = tune.level;
        let cm_mask = match level {
            0 => 0,
            1 => 5,
            3 => 31,
            _ => panic!("unsupported Vorbis effort level"),
        };
        let (lr, nsel, gate, mavg, dp) = match level {
            0 => (7, CM_SEL, false, false, false),
            1 => (7, CM_SEL, false, false, false),
            3 => (20, CM_SEL * 5, true, true, true),
            _ => panic!("unsupported Vorbis effort level"),
        };
        let mut cm = if cm_mask != 0 {
            Some(Cm::new(CM_NST, tune.cm_bits, nsel, lr))
        } else {
            None
        };
        if let Some(c) = cm.as_mut() {
            if level == 3 {
                c.prior(&CM_W0, 3 * lr);
                c.second(VB_NSLOT * AR_NCH);
                c.set_dlim(VB_DPLIM);
            }
        }
        let gate_rate = if gate {
            (0..=VB_GATE_MAX as usize)
                .map(|i| 131_072 / (2 * i as u32 + 3))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            arena: Arena::new(),
            fpl: vec![0; (VB_MAXFLOOR * VB_MAXPOST) as usize],
            hu: 0,
            fh: [0; 4],
            sh: [0; 4],
            mh: [0; 4],
            psl: 0,
            mem: vec![0; VB_MEMSZ],
            cl: Vec::new(),
            tailp: vec![0x8000; VB_TBANK * VB_TSIZE],
            tailc: vec![0; VB_TBANK * VB_TSIZE],
            fclass: crate::codebook::vorbis_fclass_model(),
            db,
            cm_mask,
            cm,
            nv0: [0; 4],
            nidx: [0; 4],
            nrun: [0; 4],
            nxv: 0,
            npch: -1,
            nstarted: false,
            gate: if gate {
                vec![0; VB_GATE_SZ]
            } else {
                Vec::new()
            },
            gate_n: if gate {
                vec![0; VB_GATE_SZ]
            } else {
                Vec::new()
            },
            gate_rate,
            mavg: if mavg { vec![0; VB_MEMSZ] } else { Vec::new() },
            dp: if dp { vec![0; VB_DPSZ] } else { Vec::new() },
            ish: tune.ish,
            csh: tune.csh,
            zsh: tune.zsh,
        }
    }

    /// Reset per-link state while keeping the models and tuned shifts.
    pub fn reset_link(&mut self, db: Decoder<'a>) {
        self.fpl.fill(0);
        self.hu = 0;
        self.fh = [0; 4];
        self.sh = [0; 4];
        self.mh = [0; 4];
        self.psl = 0;
        self.mem.fill(0);
        self.cl.clear();
        self.db = db;
        self.mavg.fill(0);
    }

    /// Update the tier shifts for subsequent packets.
    pub fn set_shifts(&mut self, ish: u32, csh: u32, zsh: u32) {
        self.ish = ish;
        self.csh = csh;
        self.zsh = zsh;
    }

    /// Clear arena state for slots replaced by a new setup.
    pub fn clear_slots(&mut self, clears: &[bool]) {
        for (k, &c) in clears.iter().enumerate() {
            if c {
                self.arena.mark_clear(k);
            }
        }
    }

    fn dabit(&mut self, at: u32) -> u32 {
        u32::from(
            self.db
                .decode_bit_packed(&mut self.arena.ar[at as usize], 8),
        )
    }

    fn drbit(&mut self, at: u32) -> u32 {
        u32::from(
            self.db
                .decode_bit_packed(&mut self.arena.ar[at as usize], RC_ALIM as i32),
        )
    }

    fn dbit_tail(&mut self, s: usize) -> u32 {
        u32::from(
            self.db
                .decode_bit_ad(&mut self.tailp[s], &mut self.tailc[s], RC_ALIM as i32),
        )
    }

    fn fl_val_dec(&mut self, f: u32, i: u32, h: &mut u8) -> u32 {
        let pl_idx = (f * VB_MAXPOST + i) as usize;
        let o = self
            .arena
            .atab(A_FZERO, (f * AR_HIST2 + u32::from(*h)) * VB_MAXPOST + i);
        let b = self.dabit(o);
        *h = ((b as u8) + *h * 2) & 3;
        if b == 0 {
            self.fpl[pl_idx] = 0;
            return 0;
        }
        let o = self.arena.atab(
            A_FLEN,
            ((f * AR_PLEN + u32::from(self.fpl[pl_idx])) * VB_MAXPOST + i) * 8,
        );
        let mut idx = 1u32;
        for _ in 0..3 {
            idx = idx * 2 + self.dabit(o + idx);
        }
        let nb = idx - 8;
        self.fpl[pl_idx] = nb as u8;
        let o = self.arena.atab(
            A_FMAG,
            ((f * VB_MAXPOST + i) * AR_TRI + AR_TRIB[nb as usize]) * AR_LOW2,
        );
        let mut r = 1u32;
        let mut a = 0u32;
        for t in 0..nb {
            let b = self.dabit(o + t * AR_LOW2 + a);
            r = r * 2 + b;
            a = (a * 2 + b) & 3;
        }
        r
    }

    fn rs_cls_dec(&mut self, q: u32, p: u32) -> u32 {
        let p = p.min(AR_NPART - 1) >> self.csh;
        let o = self.arena.atab(A_CLASS, (q * AR_NPART + p) * 16);
        let mut idx = 1u32;
        for _ in 0..4 {
            idx = idx * 2 + self.dabit(o + idx);
        }
        idx - 16
    }

    fn rs_val_dec(&mut self, s: &RsCtx, c: u32, ch: u32, f: u8) -> i32 {
        if self.cm_mask == 0 {
            self.rs_val_dec_plain(s, c, ch)
        } else if self.cm_mask == 5 {
            self.rs_val_dec_cm(s, c, ch, f)
        } else {
            self.rs_val_dec_cm3(s, c, ch, f)
        }
    }

    fn cm_step(&mut self, ch: u32, c: u32, rv: i32) {
        self.nv0[ch as usize] = rv;
        self.nidx[ch as usize] = c;
        self.nxv = rv;
        self.npch = ch as i32;
        self.nstarted = true;
    }

    fn rs_val_dec_plain(&mut self, s: &RsCtx, c: u32, ch: u32) -> i32 {
        let la = u32::from(self.fh[0]);
        let zb = (c / 4) >> self.zsh;
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        let t = self.drbit(o);
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = self.drbit(o);
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = self.drbit(o);
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        let mag;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for _ in 0..3 {
                idx = idx * 2 + self.drbit(o + idx);
            }
            let nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a = 1u32;
            for _ in 0..=nb {
                a = a * 2 + self.drbit(o + (a & 3));
            }
            mag = a;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        if sg != 0 {
            -(mag as i32)
        } else {
            mag as i32
        }
    }

    fn rs_val_dec_cm(&mut self, s: &RsCtx, c: u32, ch: u32, f: u8) -> i32 {
        let la = u32::from(self.fh[0]);
        let zb = (c / 4) >> self.zsh;
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        if self.nstarted && self.nidx[ch as usize] + 1 == c {
            self.nrun[ch as usize] += 1;
        } else {
            self.nrun[ch as usize] = 0;
        }
        let c1 = if self.nrun[ch as usize] >= 1 {
            mcls(self.nv0[ch as usize])
        } else {
            0
        };
        let cx = if self.nstarted && self.npch != ch as i32 {
            mcls(self.nxv)
        } else {
            0
        };
        let memf = (m & 3) + 4 * (m >> 7);
        let psel = (((c1 * 5 + cx) * 2 + (ch & 1)) * 4 + (m & 3)) as usize;
        let phb = cm_hpre(s.slot, ch, c, memf);
        let phx = cm_hpx(s.slot, ch, c, memf);
        let t = if (f & (VB_FZ0 | VB_FZNZ)) != (VB_FZ0 | VB_FZNZ) {
            u32::from(f & VB_FZ0 == 0)
        } else {
            let cm = self.cm.as_mut().unwrap();
            u32::from(
                cm.plain(
                    0,
                    psel,
                    cm_hst(phb, phx, 0),
                    &mut self.arena.ar[o as usize],
                    0,
                    None,
                    Some(&mut self.db),
                ) != 0,
            )
        };
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            self.cm_step(ch, c, 0);
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = if (f & (VB_FZP | VB_FZN)) != (VB_FZP | VB_FZN) {
            u32::from(f & VB_FZP == 0)
        } else {
            self.drbit(o)
        };
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = if (f & (VB_FZ1 | VB_FZ2)) != (VB_FZ1 | VB_FZ2) {
            u32::from(f & VB_FZ2 == 0)
        } else {
            let cm = self.cm.as_mut().unwrap();
            u32::from(
                cm.plain(
                    2,
                    psel,
                    cm_hst(phb, phx, 2),
                    &mut self.arena.ar[o as usize],
                    0,
                    None,
                    Some(&mut self.db),
                ) != 0,
            )
        };
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        let mag;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for _ in 0..3 {
                idx = idx * 2 + self.drbit(o + idx);
            }
            let nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a = 1u32;
            for _ in 0..=nb {
                a = a * 2 + self.drbit(o + (a & 3));
            }
            mag = a;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        let rv = if sg != 0 { -(mag as i32) } else { mag as i32 };
        self.cm_step(ch, c, rv);
        rv
    }

    fn gate_bit_dec(&mut self, st: usize, slot: u32, o: usize, p0: u32) -> u32 {
        let side = p0 < 32768;
        let q = if side { p0 } else { 65536 - p0 };
        let lg = ilog(q);
        let b = lg * 2 + if lg >= 2 { (q >> (lg - 2)) & 1 } else { 0 };
        let idx = st * VB_NSLOT as usize * VB_GATE_NB
            + slot as usize * VB_GATE_NB
            + usize::from(side) * (VB_GATE_NB / 2)
            + b as usize;
        if self.gate_n[idx] == 0 {
            self.gate[idx] = (65536 - p0) << 12;
        }
        let p1 = (self.gate[idx] >> 12).clamp(16, 65520);
        let bit = u32::from(self.db.decode_bit_raw(65536 - p1));
        let dlt = (if bit != 0 { 1i64 << 28 } else { 0 }) - i64::from(self.gate[idx]);
        self.gate[idx] = (i64::from(self.gate[idx])
            + ((dlt * i64::from(self.gate_rate[self.gate_n[idx] as usize])) >> 16))
            as u32;
        if self.gate_n[idx] < VB_GATE_MAX {
            self.gate_n[idx] += 1;
        }
        self.arena.ar[o] = adapt_packed(self.arena.ar[o], RC_ALIM as i32, bit != 0);
        bit
    }

    #[allow(clippy::too_many_arguments)]
    fn cm3_bit_dec(&mut self, st: usize, sel: usize, h: u32, o: u32, dq: usize, slot: u32) -> u32 {
        let o = o as usize;
        let p0 = packed_prob(self.arena.ar[o]);
        if !(VB_GATE_T..=65536 - VB_GATE_T).contains(&p0) {
            self.gate_bit_dec(st, slot, o, p0)
        } else {
            u32::from(
                self.cm.as_mut().unwrap().bit(
                    st,
                    sel,
                    h,
                    &mut self.arena.ar[o],
                    0,
                    None,
                    Some(&mut self.db),
                    Some(&mut self.dp[dq]),
                ) != 0,
            )
        }
    }

    fn rs_val_dec_cm3(&mut self, s: &RsCtx, c: u32, ch: u32, f: u8) -> i32 {
        let la = u32::from(self.fh[0]);
        let mw = s.mw + c as usize * AR_NCH as usize + ch as usize;
        let m = u32::from(self.mem[s.mr + c as usize * AR_NCH as usize + ch as usize]);
        let a = self.mavg[mw];
        let ab = if a < 16 {
            0u32
        } else if a < 112 {
            1
        } else if a < 224 {
            2
        } else if a < 560 {
            3
        } else {
            4
        };
        let zb = c / 16 * 4 + ab.min(3);
        let mut ax = u32::from(self.psl == s.slot);
        ax = ax * 2 + u32::from((m & 7) == 0);
        ax = ax * 2 + la;
        ax = ax * AR_NBIN + zb;
        let o =
            s.tab0 + (ch >> 1) * 2 * AR_RZCH + ((ax % AR_NBIN) * 8 + ax / AR_NBIN) * 2 + (ch & 1);
        if self.nstarted && self.nidx[ch as usize] + 1 == c {
            self.nrun[ch as usize] += 1;
        } else {
            self.nrun[ch as usize] = 0;
        }
        let c1 = if self.nrun[ch as usize] >= 1 {
            mcls(self.nv0[ch as usize])
        } else {
            0
        };
        let cx = if self.nstarted && self.npch != ch as i32 {
            mcls(self.nxv)
        } else {
            0
        };
        let memf = (m & 3) + 4 * (m >> 7);
        let psg = (((c1 * 5 + cx) * 2 + (ch & 1)) * 4 + (m & 3)) as usize;
        let psel = psg + CM_SEL * ab as usize;
        let phb = cm_hpre(s.slot, ch, c, memf);
        let phx = cm_hpx(s.slot, ch, c, memf);
        let h0 = cm_hst(phb, phx, 0);
        let h1 = cm_hst(phb, phx, 1);
        let h2 = cm_hst(phb, phx, 2);
        let h3 = cm_hst(phb, phx, 3);
        let h4 = cm_hst(phb, phx, 4);
        self.cm.as_mut().unwrap().set_sel2(s.slot * AR_NCH + ch);
        let dpq = s.dpb + ch as usize * AR_MAXIDX + c as usize;
        let dqstep = AR_NCH as usize * AR_MAXIDX;
        let t = if (f & (VB_FZ0 | VB_FZNZ)) != (VB_FZ0 | VB_FZNZ) {
            u32::from(f & VB_FZ0 == 0)
        } else {
            self.cm3_bit_dec(0, psel, h0, o, dpq, s.slot)
        };
        self.psl = s.slot;
        if t == 0 {
            self.fh[ch as usize] = 0;
            self.mh[ch as usize] = 0;
            self.mem[mw] = 0;
            self.mavg[mw] = (u32::from(self.mavg[mw]) * 6 / 7) as u16;
            self.cm_step(ch, c, 0);
            return 0;
        }
        let il = ilog(c) >> s.is;
        self.fh[ch as usize] = 1;
        ax = u32::from(m != 0);
        ax = ax * 2 + (m >> 7 & 1);
        ax = ax * 2 + la;
        ax = ax * AR_HIST2 + u32::from(self.sh[ch as usize]);
        ax = ax * AR_ILOG + il;
        let o = s.tab[0] + ch * s.cs[0] + ax;
        let sg = if (f & (VB_FZP | VB_FZN)) != (VB_FZP | VB_FZN) {
            u32::from(f & VB_FZP == 0)
        } else {
            self.cm3_bit_dec(1, psg, h1, o, dpq + dqstep, s.slot)
        };
        ax = u32::from(m != 0);
        ax = ax * AR_MCLS + u32::from(self.mh[0]);
        ax = ax * 2 + sg;
        ax = ax * AR_ILOG + il;
        let o = s.tab[1] + ch * s.cs[1] + ax;
        let t = if (f & (VB_FZ1 | VB_FZ2)) != (VB_FZ1 | VB_FZ2) {
            u32::from(f & VB_FZ2 == 0)
        } else {
            self.cm3_bit_dec(2, psel, h2, o, dpq + 2 * dqstep, s.slot)
        };
        self.sh[ch as usize] = ((sg + u32::from(self.sh[ch as usize]) * 2) & 3) as u8;
        let mag;
        if t != 0 {
            self.mh[ch as usize] = 1;
            self.mem[mw] = ((sg << 7) + 1) as u8;
            mag = 1;
        } else {
            ax = u32::from(self.mh[0]);
            let o = s.tab[2] + ch * s.cs[2] + ax * 8;
            let mut idx = 1u32;
            for _ in 0..3 {
                let dq = dpq + (2 + idx as usize) * dqstep;
                let b = self.cm3_bit_dec(3, psel, h3, o + idx, dq, s.slot);
                idx = idx * 2 + b;
            }
            let nb = idx - 8;
            ax = nb;
            ax = ax * AR_MCLS + u32::from(self.mh[0]);
            let o = s.tab[3] + ch * s.cs[3] + ax * AR_LOW2;
            let mut a = 1u32;
            for _ in 0..=nb {
                let dq = dpq + (10 + (a & 3) as usize) * dqstep;
                let b = self.cm3_bit_dec(4, psel, h4, o + (a & 3), dq, s.slot);
                a = a * 2 + b;
            }
            mag = a;
            self.mh[ch as usize] = (nb + 2) as u8;
            self.mem[mw] = ((sg << 7) + 2 + nb) as u8;
        }
        self.mavg[mw] = (u32::from(self.mavg[mw]) * 6 / 7 + mag * 32) as u16;
        let rv = if sg != 0 { -(mag as i32) } else { mag as i32 };
        self.cm_step(ch, c, rv);
        rv
    }

    #[allow(clippy::too_many_arguments)]
    fn rs_sym_dec(
        &mut self,
        bits: &mut BitBuf,
        books: &[Book],
        bi: u32,
        s: &RsCtx,
        g: u32,
        st: u32,
        il: u32,
    ) -> Option<()> {
        let b = &books[bi as usize];
        let (mut c, mut ch) = rs_pos(g, il);
        let fz = if self.cm_mask != 0 {
            &b.fz[..]
        } else {
            &[][..]
        };
        let fm = if self.cm_mask != 0 { b.fzm } else { VB_FZALL };
        let mut fw = 1u32;
        if !fz.is_empty() {
            for _ in 0..b.dim.saturating_sub(1) {
                fw *= b.nv;
            }
        }
        let mut e = 0u32;
        let mut np = 1u32;
        for k in 0..b.dim {
            let chc = ch.min(3);
            let f = if !fz.is_empty() {
                fz[(k * fw + e) as usize]
            } else {
                fm
            };
            let d = self.rs_val_dec(s, c, chc, f);
            let di = d + b.off as i32;
            if di < 0 || di >= b.base as i32 {
                return None;
            }
            let p = b.inv[di as usize];
            if p == u32::MAX {
                return None;
            }
            e += p * np;
            np *= b.nv;
            if il != 0 {
                ch += st;
                while ch >= il {
                    ch -= il;
                    c += 1;
                }
            } else {
                c += st;
            }
        }
        if e >= b.ent {
            return None;
        }
        bk_put(bits, b, e)
    }

    #[allow(clippy::too_many_arguments)]
    fn rs_part_dec(
        &mut self,
        bits: &mut BitBuf,
        books: &[Book],
        r: &Residue,
        bi: u32,
        q: u32,
        pass: u32,
        g: u32,
        il: u32,
    ) -> Option<()> {
        let b = &books[bi as usize];
        let s = self.arena.rs_ctx(b, q, pass, self.ish);
        if r.kind == 0 {
            let st = r.psz / b.dim;
            if st * b.dim != r.psz {
                return None;
            }
            for i in 0..st {
                self.rs_sym_dec(bits, books, bi, &s, g + i, st, il)?;
            }
        } else {
            let mut i = 0;
            while i < r.psz {
                self.rs_sym_dec(bits, books, bi, &s, g + i, 1, il)?;
                i += b.dim;
            }
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn residue_dec(
        &mut self,
        setup: &crate::setup_codec::Setup,
        bits: &mut BitBuf,
        rno: u32,
        r: &Residue,
        nz: &[bool],
        cmap: &[u8],
        n: u32,
    ) -> Option<()> {
        let cb = &setup.books[r.cbook as usize];
        let mut jmap = Vec::new();
        for i in 0..nz.len() {
            if nz[i] {
                jmap.push(cmap[i]);
            }
        }
        let nc = jmap.len();
        if nc == 0 {
            return Some(());
        }
        let (il, vch, end) = if r.kind == 2 {
            (nz.len() as u32, 1usize, r.end.min(n * nz.len() as u32))
        } else {
            (0, nc, r.end.min(n))
        };
        if end <= r.beg {
            return Some(());
        }
        let np = (end - r.beg) / r.psz;
        if np == 0 {
            return Some(());
        }
        let pv = cb.dim as usize;
        let w = np as usize + pv;
        self.cl.resize(vch * w, 0);
        self.cl[vch * w - 1] = 0;
        let q = rno & 3;
        for pass in 0..r.npass {
            let mut pc = 0usize;
            while pc < np as usize {
                if pass == 0 {
                    for j in 0..vch {
                        for k in 0..pv {
                            self.cl[j * w + pc + k] = self.rs_cls_dec(q, (pc + k) as u32);
                        }
                        cw_put(
                            bits,
                            &setup.books,
                            r,
                            &self.cl[j * w + pc..j * w + pc + pv],
                            pv,
                        )?;
                    }
                }
                for _ in 0..pv {
                    if pc >= np as usize {
                        break;
                    }
                    for j in 0..vch {
                        let cls = self.cl[j * w + pc];
                        if cls >= r.ncl {
                            return None;
                        }
                        let bn = r.book[cls as usize][pass as usize];
                        if bn >= 0 {
                            self.rs_part_dec(
                                bits,
                                &setup.books,
                                r,
                                bn as u32,
                                q,
                                pass,
                                r.beg + pc as u32 * r.psz,
                                il,
                            )?;
                        }
                    }
                    pc += 1;
                }
            }
        }
        Some(())
    }

    fn fl_put_dec(
        &mut self,
        setup: &crate::setup_codec::Setup,
        bits: &mut BitBuf,
        f: &Floor,
        y: &[u32; crate::floor::VB_MAXPOST],
        used: bool,
        choices: bool,
    ) -> Option<()> {
        bits.put(1, u32::from(used))?;
        if !used {
            return Some(());
        }
        let p = ilog(f.quant - 1);
        bits.put(p, y[0])?;
        bits.put(p, y[1])?;
        let mut post = 2usize;
        for i in 0..f.parts as usize {
            let c = f.pcls[i] as usize;
            let cd = f.cdim[c] as usize;
            let cs = u32::from(f.csub[c]);
            let mut cv = 0u32;
            if cs != 0 {
                for k in 0..cd {
                    let mut j = 0u32;
                    while j < 1u32 << cs {
                        let b = f.csb[c][j as usize];
                        let mx = if b < 0 {
                            1
                        } else {
                            setup.books[b as usize].ent
                        };
                        if y[post + k] < mx {
                            break;
                        }
                        j += 1;
                    }
                    if j >= 1u32 << cs {
                        return None;
                    }
                    cv |= j << (k as u32 * cs);
                }
                if choices {
                    cv = self.fclass.decode(&mut self.db).wrapping_add(cv);
                }
                bk_put(bits, &setup.books[f.cbook[c] as usize], cv)?;
            }
            for k in 0..cd {
                let sel = (cv & ((1u32 << cs) - 1)) as usize;
                let b = f.csb[c][sel];
                cv >>= cs;
                if b >= 0 {
                    bk_put(bits, &setup.books[b as usize], y[post + k])?;
                }
            }
            post += cd;
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn payload_dec(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        bits: &mut BitBuf,
        md: usize,
        choices: bool,
    ) -> Option<()> {
        let mp = &setup.maps[setup.modes.mdmap[md] as usize];
        let long = setup.modes.blockflag[md] != 0;
        let n = if long { info.block1 } else { info.block0 } / 2;
        let ch = info.channels as usize;
        let mut nz = vec![false; ch];
        for k in 0..ch {
            let fno = u32::from(mp.fl[mp.mux[k] as usize]);
            let f = &setup.floors[fno as usize];
            let u = self.dabit(self.arena.atab(A_USED, u32::from(self.hu))) != 0;
            self.hu = ((u as u8) + self.hu * 2) & 3;
            nz[k] = u;
            let mut y = [0u32; crate::floor::VB_MAXPOST];
            if u {
                let mut h = 0u8;
                for i in 0..f.posts as usize {
                    let p = f.srt[i] as u32;
                    y[p as usize] = self.fl_val_dec(fno, p, &mut h);
                }
            }
            self.fl_put_dec(setup, bits, f, &y, u, choices)?;
        }
        for i in 0..mp.nstep as usize {
            let a = mp.mag[i] as usize;
            let b = mp.ang[i] as usize;
            if nz[a] || nz[b] {
                nz[a] = true;
                nz[b] = true;
            }
        }
        for sub in 0..mp.sub as usize {
            let mut cmap = Vec::new();
            let mut snz = Vec::new();
            for j in 0..ch {
                if mp.mux[j] as usize == sub {
                    cmap.push(j as u8);
                    snz.push(nz[j]);
                }
            }
            if !cmap.is_empty() {
                let rno = u32::from(mp.rs[sub]);
                self.residue_dec(
                    setup,
                    bits,
                    rno,
                    &setup.residues[rno as usize],
                    &snz,
                    &cmap,
                    n,
                )?;
            }
        }
        Some(())
    }

    fn packet_tail_dec(&mut self, bits: &mut BitBuf) -> Option<()> {
        let mut prev = 0u32;
        while bits.remaining() > 0 {
            let n = bits.remaining().min(8) as u32;
            let mut idx = 1u32;
            let bank = (prev >> 4).min(VB_TBANK as u32 - 1) as usize * VB_TSIZE;
            for _ in 0..n {
                idx = idx * 2 + self.dbit_tail(bank + idx as usize);
            }
            prev = idx - (1u32 << n);
            bits.put(n, prev)?;
        }
        Some(())
    }
}

/// Mode and window decoder state.
pub struct ModeDecoder<'a> {
    am: Vec<u16>,
    amc: Vec<u8>,
    aw: [[u16; 2]; 2],
    awc: [[u8; 2]; 2],
    pm: u8,
    pw: [u8; 2],
    dm: Decoder<'a>,
}

impl<'a> ModeDecoder<'a> {
    /// Create the mode decoder over the mode stream.
    pub fn new(data: &'a [u8]) -> Self {
        Self::new_with(Decoder::new(data))
    }

    /// The underlying mode stream.
    pub fn stream(&mut self) -> &mut Decoder<'a> {
        &mut self.dm
    }

    /// Reset per-link state and swap to a new stream.
    pub fn reset_link(&mut self, dm: Decoder<'a>) {
        self.pm = 0;
        self.pw = [0; 2];
        self.dm = dm;
    }

    /// Create the mode decoder on an existing stream.
    pub fn new_with(dm: Decoder<'a>) -> Self {
        Self {
            am: vec![0x8000; 8 * 0x40],
            amc: vec![0; 8 * 0x40],
            aw: [[0x8000; 2]; 2],
            awc: [[0; 2]; 2],
            pm: 0,
            pw: [0; 2],
            dm,
        }
    }

    fn dbit_mode(&mut self, s: usize) -> u32 {
        u32::from(
            self.dm
                .decode_bit_ad(&mut self.am[s], &mut self.amc[s], RC_ALIM as i32),
        )
    }

    fn dbit_win(&mut self, i: usize, j: usize) -> u32 {
        u32::from(
            self.dm
                .decode_bit_ad(&mut self.aw[i][j], &mut self.awc[i][j], RC_ALIM as i32),
        )
    }

    /// Decode one packet's mode/window and write it to `bits`.
    pub fn code(
        &mut self,
        bits: &mut BitBuf,
        setup: &crate::setup_codec::Setup,
        cont: bool,
    ) -> Option<u32> {
        let d = ilog(setup.modes.nmode - 1);
        let bank = usize::from(cont) + (self.pm as usize & 1) * 2 + self.pw[1] as usize * 4;
        let mut idx = 1usize;
        for _ in 0..d {
            let b = self.dbit_mode(bank * 0x40 + idx);
            idx = idx * 2 + b as usize;
        }
        let md = (idx - (1usize << d)) as u32;
        if md >= setup.modes.nmode {
            return None;
        }
        bits.put(d, md)?;
        let mut w = [0u8; 2];
        if setup.modes.blockflag[md as usize] != 0 {
            for i in 0..2 {
                let b = self.dbit_win(i, self.pw[1 - i] as usize);
                bits.put(1, b)?;
                w[i] = b as u8;
            }
        }
        self.pm = md as u8;
        self.pw = w;
        Some(md)
    }
}

/// Packet-type decoder.
pub struct TypeDecoder<'a> {
    apt: Model,
    apl: Model,
    dt: Decoder<'a>,
}

impl<'a> TypeDecoder<'a> {
    /// Create the type decoder over the type stream.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            apt: vorbis_type_model(),
            apl: Model::new(ModelCfg {
                depth: 4,
                sgn: 0,
                shist: 0,
                freeze: 32,
                bank: 1,
                order: 0,
            }),
            dt: Decoder::new(data),
        }
    }

    /// Decode one packet type.
    pub fn code(&mut self) -> u32 {
        self.apt.decode(&mut self.dt)
    }

    /// Decode an open packet length delta.
    pub fn decode_len(&mut self) -> usize {
        self.apl.decode(&mut self.dt) as usize
    }

    /// Swap to a new type stream, keeping the models.
    pub fn set_stream(&mut self, dt: Decoder<'a>) {
        self.dt = dt;
    }
}

/// Level-0 audio decoder for the three archive streams.
pub struct AudioDecoder<'a> {
    /// Packet-type stream.
    pub ty: TypeDecoder<'a>,
    /// Mode/window stream.
    pub mode: ModeDecoder<'a>,
    /// Bulk payload stream.
    pub bulk: BulkDecoder<'a>,
}

impl<'a> AudioDecoder<'a> {
    /// Create the audio decoder over the three coded streams.
    pub fn new(bulk: &'a [u8], mode: &'a [u8], ty: &'a [u8]) -> Self {
        Self::new_level(bulk, mode, ty, 0)
    }

    /// Create the audio decoder for effort `level`.
    pub fn new_level(bulk: &'a [u8], mode: &'a [u8], ty: &'a [u8], level: usize) -> Self {
        Self::new_level_streams(level, Decoder::new(bulk), mode, ty)
    }

    /// Create the audio decoder for effort `level` on an existing bulk stream.
    pub fn new_level_streams(level: usize, db: Decoder<'a>, mode: &'a [u8], ty: &'a [u8]) -> Self {
        Self::new_level_streams_tuned(Tune::level(level), db, mode, ty)
    }

    /// Create the audio decoder from a full tuning record.
    pub fn new_level_streams_tuned(
        tune: Tune,
        db: Decoder<'a>,
        mode: &'a [u8],
        ty: &'a [u8],
    ) -> Self {
        Self::new_level_streams_tuned_with(tune, db, ModeDecoder::new(mode), ty)
    }

    /// Create the audio decoder from a tuning record and an existing mode coder.
    pub fn new_level_streams_tuned_with(
        tune: Tune,
        db: Decoder<'a>,
        mode: ModeDecoder<'a>,
        ty: &'a [u8],
    ) -> Self {
        Self {
            ty: TypeDecoder::new(ty),
            mode,
            bulk: BulkDecoder::new_level_tuned(tune, db),
        }
    }

    /// Reset per-link state and swap to fresh streams.
    pub fn reset_link(&mut self, db: Decoder<'a>, dm: Decoder<'a>, dt: Decoder<'a>) {
        self.ty.set_stream(dt);
        self.mode.reset_link(dm);
        self.bulk.reset_link(db);
    }

    /// Update the tier shifts for subsequent packets.
    pub fn set_shifts(&mut self, ish: u32, csh: u32, zsh: u32) {
        self.bulk.set_shifts(ish, csh, zsh);
    }

    /// Clear arena state for slots replaced by a new setup.
    pub fn clear_slots(&mut self, clears: &[bool]) {
        self.bulk.clear_slots(clears);
    }

    /// Decode one audio packet of `len` bytes.
    pub fn decode_packet(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        len: usize,
        cont: bool,
    ) -> Option<Vec<u8>> {
        self.decode_packet_open(setup, info, len, cont, false)
    }

    /// Decode one audio packet, reading its length from the type stream.
    pub fn decode_packet_open(
        &mut self,
        setup: &crate::setup_codec::Setup,
        info: &crate::setup::Info,
        len: usize,
        cont: bool,
        open: bool,
    ) -> Option<Vec<u8>> {
        let ty = self.ty.code();
        if ty == 1 {
            let n = if open { self.ty.decode_len() } else { len };
            let mut bits = BitBuf::with_len(n);
            self.bulk.packet_tail_dec(&mut bits)?;
            if n == 0 || bits.data()[0] & 1 != 0 {
                return None;
            }
            return Some(bits.into_data());
        }
        let mut bits = BitBuf::with_len(len);
        bits.put(1, 0)?;
        let md = self.mode.code(&mut bits, setup, cont)?;
        self.bulk
            .payload_dec(setup, info, &mut bits, md as usize, ty & 2 != 0)?;
        if ty & 4 != 0 {
            if open {
                let at = bits.pos().div_ceil(8);
                let n = at + self.ty.decode_len();
                bits.grow(n)?;
            }
            self.bulk.packet_tail_dec(&mut bits)?;
        } else {
            let n = if open { bits.pos().div_ceil(8) } else { len };
            bits.truncate(n)?;
            if bits.remaining() >= 8 {
                return None;
            }
        }
        Some(bits.into_data())
    }
}
