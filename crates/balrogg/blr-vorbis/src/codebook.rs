// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis setup codebooks (`book`, `lengths`, `bk_*` in `setup.c`).

#![allow(missing_docs)]
#![allow(clippy::manual_rotate)]
#![allow(clippy::needless_range_loop)]
#![allow(clippy::manual_checked_ops)]
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::manual_div_ceil)]

use blr_core::rc::{Decoder, Encoder, RC_ALIM};

use crate::dict::dict;
use crate::model::{Model, ModelCfg};

/// Number of adaptive setup models.
pub const M_N: usize = 44;
/// Number of small tree-probability slots.
pub const F_NSLOT: usize = 56;
/// Maximum number of codebook slots.
pub const VB_NSLOT: usize = 32;
/// Maximum dictionary-sized codebook entries.
const VB_DIGTAB: u64 = 8192;
/// Maximum fast zero lookup size.
const VB_FZMAX: u64 = 1 << 22;

/// Model indexes from `vb.h`.
pub mod m {
    pub const CH: usize = 0;
    pub const RATE: usize = 1;
    pub const BRMAX: usize = 2;
    pub const BRNOM: usize = 3;
    pub const BRMIN: usize = 4;
    pub const BLK: usize = 5;
    pub const FRAME: usize = 6;
    pub const NBOOK: usize = 7;
    pub const DIM: usize = 8;
    pub const ENT: usize = 9;
    pub const ORDF: usize = 10;
    pub const ORDR: usize = 11;
    pub const LEN: usize = 12;
    pub const VBITS: usize = 13;
    pub const MULT: usize = 14;
    pub const NTIME: usize = 15;
    pub const NFLOOR: usize = 16;
    pub const PART: usize = 17;
    pub const PCLS: usize = 18;
    pub const MBOOK: usize = 19;
    pub const SBOOK: usize = 20;
    pub const FX: usize = 21;
    pub const NRES: usize = 22;
    pub const RBEG: usize = 23;
    pub const REND: usize = 24;
    pub const RPSZ: usize = 25;
    pub const RNCL: usize = 26;
    pub const CASC: usize = 27;
    pub const RBOOK: usize = 28;
    pub const NMAP: usize = 29;
    pub const SUBM: usize = 30;
    pub const CSTEP: usize = 31;
    pub const MAGANG: usize = 32;
    pub const MUX: usize = 33;
    pub const SMT: usize = 34;
    pub const SMF: usize = 35;
    pub const SMR: usize = 36;
    pub const NMODE: usize = 37;
    pub const MDMAP: usize = 38;
    pub const FMANT: usize = 39;
    pub const FEXP0: usize = 40;
    pub const FEXP1: usize = 41;
    pub const MULTW: usize = 42;
    pub const FCLASS: usize = 43;
}

/// Tree-probability indexes from `vb.h`.
pub mod f {
    pub const ORD: usize = 0;
    pub const SPARSE: usize = 1;
    pub const USE0: usize = 2;
    pub const USEU: usize = 3;
    pub const USED: usize = 4;
    pub const LOOK: usize = 8;
    pub const SEQ: usize = 12;
    pub const FLTYPE: usize = 13;
    pub const CDIM: usize = 16;
    pub const CSUB: usize = 24;
    pub const FMUL: usize = 28;
    pub const RANGE: usize = 32;
    pub const RSTYPE: usize = 48;
    pub const BLKF: usize = 52;
    pub const MINSG: usize = 53;
    pub const DLTSG: usize = 54;
    pub const NSLOT: usize = 56;
}

const CFG: [ModelCfg; M_N] = [
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 1,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 2,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 0,
        shist: 0,
        freeze: 32,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 3,
        sgn: 0,
        shist: 0,
        freeze: 8,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 5,
        sgn: 0,
        shist: 0,
        freeze: 8,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 1,
        order: 1,
    },
    ModelCfg {
        depth: 2,
        sgn: 1,
        shist: 1,
        freeze: 2,
        bank: 1,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 2,
        sgn: 1,
        shist: 1,
        freeze: 2,
        bank: 1,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 1,
        bank: 1,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 3,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 32,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 2,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 4,
        sgn: 1,
        shist: 1,
        freeze: 2,
        bank: 0,
        order: 1,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 8,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 32,
        bank: 0,
        order: 1,
    },
];

/// One codebook slot used by the setup pool.
#[derive(Clone, Default)]
pub struct Slot {
    /// Entry count.
    pub ent: u32,
    /// Lookup multiplicand count.
    pub nv: u32,
    /// Mantissa.
    pub dm: u32,
    /// Exponent.
    pub de: i32,
    /// Sign.
    pub ds: i32,
    /// Usage count.
    pub use_count: u32,
    /// Normalised length vector.
    pub len: Vec<u8>,
}

/// One Vorbis codebook.
#[derive(Clone, Default)]
pub struct Book {
    /// Dimension.
    pub dim: u32,
    /// Entry count.
    pub ent: u32,
    /// Code lengths.
    pub len: Vec<u8>,
    /// Canonical codes.
    pub code: Vec<u32>,
    /// Reversed codes.
    pub rcode: Vec<u32>,
    /// Decode tree.
    pub nd: Vec<i32>,
    /// Lookup type.
    pub look: u8,
    /// Mantissa.
    pub dm: u32,
    /// Exponent.
    pub de: i32,
    /// Sign.
    pub ds: i32,
    /// Multiplicand count.
    pub nv: u32,
    /// Multiplicands.
    pub mult: Vec<u32>,
    /// Division multiplier.
    pub divmul: u32,
    /// Division shift.
    pub divshift: u32,
    /// Lookup base.
    pub base: u32,
    /// Lookup offset.
    pub off: u32,
    /// Multiplicand inverse map.
    pub inv: Vec<u32>,
    /// Precomputed digits.
    pub dig: Vec<i16>,
    /// Fast-zero flags.
    pub fz: Vec<u8>,
    /// Fast-zero mask.
    pub fzm: u8,
    /// Slot index.
    pub slot: u32,
}

/// Setup parsing state.
pub struct Ctx {
    /// Adaptive setup models.
    pub m: Vec<Model>,
    /// Small tree probabilities.
    pub f: [u16; F_NSLOT],
    /// Small tree counters.
    pub fc: [u8; F_NSLOT],
    /// Codebook slots.
    pub sl: [Slot; VB_NSLOT],
    /// Number of active slots.
    pub nsl: usize,
    /// Slot touched flags.
    pub st: [u8; VB_NSLOT],
    /// Slots whose arenas must be cleared before reuse.
    pub clear: [bool; VB_NSLOT],
    /// Previous book index.
    pub pb: u32,
    /// Vector-quantiser probabilities.
    pub vq: [u16; vq::N],
    /// Vector-quantiser counters.
    pub vqc: [u8; vq::N],
}

impl Default for Ctx {
    fn default() -> Self {
        Self::new()
    }
}

impl Ctx {
    /// Finish a link: decay unused slot usage and clear touched flags.
    pub fn endlink(&mut self) {
        for i in 0..self.nsl {
            if self.st[i] == 0 && self.sl[i].use_count != 0 {
                self.sl[i].use_count -= 1;
            }
        }
        self.st = [0; VB_NSLOT];
    }

    /// Create setup models and tree probabilities.
    pub fn new() -> Self {
        Self {
            m: CFG.iter().copied().map(Model::new).collect(),
            f: [0x8000; F_NSLOT],
            fc: [0; F_NSLOT],
            sl: std::array::from_fn(|_| Slot::default()),
            nsl: 0,
            st: [0; VB_NSLOT],
            clear: [false; VB_NSLOT],
            pb: 0,
            vq: [0x8000; vq::N],
            vqc: [0; vq::N],
        }
    }
}

enum Coder<'a> {
    Enc(Encoder),
    Dec(Decoder<'a>),
}

pub(crate) struct Reader<'a, 'c> {
    buf: Vec<u8>,
    pos: usize,
    coder: Coder<'a>,
    ctx: &'c mut Ctx,
    enc: bool,
    quiet: u8,
}

impl<'a, 'c> Reader<'a, 'c> {
    pub(crate) fn new_at(data: &'a [u8], pos: usize, ctx: &'c mut Ctx) -> Self {
        assert!(pos <= data.len() * 8, "setup bit position out of range");
        Self {
            buf: data.to_vec(),
            pos,
            coder: Coder::Enc(Encoder::new()),
            ctx,
            enc: true,
            quiet: 0,
        }
    }

    pub(crate) fn new_owned(data: &'a [u8], pos: usize, ctx: &'c mut Ctx, e: Encoder) -> Self {
        assert!(pos <= data.len() * 8, "setup bit position out of range");
        Self {
            buf: data.to_vec(),
            pos,
            coder: Coder::Enc(e),
            ctx,
            enc: true,
            quiet: 0,
        }
    }

    pub(crate) fn new_dec(data: &'a [u8], len: usize, ctx: &'c mut Ctx) -> Self {
        Self {
            buf: vec![0u8; len],
            pos: 0,
            coder: Coder::Dec(Decoder::new(data)),
            ctx,
            enc: false,
            quiet: 0,
        }
    }

    pub(crate) fn new_dec_owned(len: usize, ctx: &'c mut Ctx, d: Decoder<'a>) -> Self {
        Self {
            buf: vec![0u8; len],
            pos: 0,
            coder: Coder::Dec(d),
            ctx,
            enc: false,
            quiet: 0,
        }
    }

    pub(crate) fn into_encoder(self) -> Option<Encoder> {
        match self.coder {
            Coder::Enc(e) => Some(e),
            Coder::Dec(_) => None,
        }
    }

    pub(crate) fn into_decoder(self) -> Option<(Decoder<'a>, Vec<u8>)> {
        match self.coder {
            Coder::Dec(d) => Some((d, self.buf)),
            Coder::Enc(_) => None,
        }
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn pb(&self) -> u32 {
        self.ctx.pb
    }

    pub(crate) fn set_pb(&mut self, v: u32) {
        self.ctx.pb = v;
    }

    pub(crate) fn enc_flag(&self) -> bool {
        self.enc
    }

    fn is_enc(&self) -> bool {
        matches!(self.coder, Coder::Enc(_))
    }

    pub(crate) fn bget(&mut self, n: u32) -> Option<u32> {
        if n > 32 || self.pos.checked_add(n as usize)? > self.buf.len() * 8 {
            return None;
        }
        let mut v = 0u32;
        for i in 0..n as usize {
            let bit = (self.buf[(self.pos + i) >> 3] >> ((self.pos + i) & 7)) & 1;
            v |= u32::from(bit) << i;
        }
        self.pos += n as usize;
        Some(v)
    }

    pub(crate) fn bput(&mut self, n: u32, v: u32) -> Option<()> {
        if n > 32 || self.pos.checked_add(n as usize)? > self.buf.len() * 8 {
            return None;
        }
        for i in 0..n as usize {
            let bit = (v >> i) & 1;
            self.buf[(self.pos + i) >> 3] |= (bit as u8) << ((self.pos + i) & 7);
        }
        self.pos += n as usize;
        Some(())
    }

    fn bwin(&self) -> u64 {
        let at = self.pos >> 3;
        let mut w = 0u64;
        let end = (at + 8).min(self.buf.len());
        for (i, &b) in self.buf[at..end].iter().enumerate() {
            w |= u64::from(b) << (8 * i);
        }
        w >> (self.pos & 7)
    }

    pub(crate) fn cbit(&mut self, s: usize, b: u32) -> u32 {
        match &mut self.coder {
            Coder::Enc(e) => {
                e.encode_bit_ad(
                    &mut self.ctx.f[s],
                    &mut self.ctx.fc[s],
                    RC_ALIM as i32,
                    b != 0,
                );
                b
            }
            Coder::Dec(d) => {
                u32::from(d.decode_bit_ad(&mut self.ctx.f[s], &mut self.ctx.fc[s], RC_ALIM as i32))
            }
        }
    }

    pub(crate) fn mv(&mut self, k: usize, v: u32, p: u32) -> u32 {
        if self.quiet != 0 {
            return v;
        }
        match &mut self.coder {
            Coder::Enc(e) => {
                self.ctx.m[k].encode(e, v.wrapping_sub(p));
                v
            }
            Coder::Dec(d) => self.ctx.m[k].decode(d).wrapping_add(p),
        }
    }

    pub(crate) fn tv(&mut self, s: usize, d: u32, v: u32) -> u32 {
        if self.quiet != 0 {
            return v;
        }
        let mut idx = 1u32;
        for i in (0..d).rev() {
            let b = self.cbit(s + idx as usize, (v >> i) & 1);
            idx = idx * 2 + b;
        }
        idx - (1u32 << d)
    }

    pub(crate) fn fld(&mut self, k: usize, n: u32, p: u32) -> Option<u32> {
        let v = if self.enc { self.bget(n)? } else { 0 };
        let v = self.mv(k, v, p);
        if !self.enc {
            self.bput(n, v)?;
        }
        Some(v)
    }

    pub(crate) fn tfld(&mut self, k: usize, d: u32, n: u32) -> Option<u32> {
        let v = if self.enc { self.bget(n)? } else { 0 };
        let v = self.tv(F_NSLOT_BASE + k, d, v);
        if !self.enc {
            self.bput(n, v)?;
        }
        Some(v)
    }

    pub(crate) fn set_quiet(&mut self, on: bool) {
        if on {
            self.quiet = if self.enc { 1 } else { 2 };
            self.enc = true;
        } else {
            self.enc = self.quiet == 1;
            self.quiet = 0;
        }
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        let Reader { coder, buf, .. } = self;
        match coder {
            Coder::Enc(e) => e.finish(),
            Coder::Dec(_) => buf,
        }
    }

    fn cbit_vq(&mut self, q: usize, b: u32) -> u32 {
        match &mut self.coder {
            Coder::Enc(e) => {
                e.encode_bit_ad(
                    &mut self.ctx.vq[q],
                    &mut self.ctx.vqc[q],
                    RC_ALIM as i32,
                    b != 0,
                );
                b
            }
            Coder::Dec(d) => u32::from(d.decode_bit_ad(
                &mut self.ctx.vq[q],
                &mut self.ctx.vqc[q],
                RC_ALIM as i32,
            )),
        }
    }

    fn vd_bits(&mut self, n: u32, v: u32) -> u32 {
        match &mut self.coder {
            Coder::Enc(e) => {
                e.encode_bits(u64::from(v), n);
                v
            }
            Coder::Dec(d) => d.decode_bits(n) as u32,
        }
    }

    fn same_at(&self, at: usize, d: &[u8], n: usize) -> bool {
        if at + n > self.buf.len() * 8 {
            return false;
        }
        for i in 0..n {
            let x = (self.buf[(at + i) >> 3] >> ((at + i) & 7)) & 1;
            let y = (d[i >> 3] >> (i & 7)) & 1;
            if x != y {
                return false;
            }
        }
        true
    }

    fn vd_put(&mut self, at: usize, d: &[u8], n: usize) -> Option<()> {
        if at + n > self.buf.len() * 8 {
            return None;
        }
        for i in 0..n {
            let bit = (d[i >> 3] >> (i & 7)) & 1;
            self.buf[(at + i) >> 3] |= bit << ((at + i) & 7);
        }
        Some(())
    }

    fn vd_build(&mut self, k: usize) -> Option<()> {
        let b = dict().build(k);
        if b.len() != self.buf.len() {
            return None;
        }
        self.buf.copy_from_slice(&b);
        Some(())
    }

    fn vd_fits(&self, tail: bool, i: usize) -> bool {
        let d = dict();
        if tail {
            (self.pos + d.tail_bits(i) as usize + 7) >> 3 == self.buf.len()
        } else {
            d.setup_len(i) == self.buf.len()
        }
    }

    pub(crate) fn vd_pick(&mut self, tail: bool) -> bool {
        let d = dict();
        let nc = if tail { d.tails() } else { d.setups() };
        let fits: Vec<usize> = (0..nc).filter(|&i| self.vd_fits(tail, i)).collect();
        if fits.is_empty() {
            return false;
        }
        let mut hit = false;
        let mut k = 0u32;
        if self.is_enc() {
            let pos = self.pos;
            for &i in &fits {
                if tail {
                    if self.same_at(pos, d.tail_data(i), d.tail_bits(i) as usize) {
                        hit = true;
                        break;
                    }
                } else if d.is(i, &self.buf) {
                    hit = true;
                    break;
                }
                k += 1;
            }
        }
        if self.cbit_vq(if tail { vq::TAIL } else { vq::WHOLE }, u32::from(hit)) == 0 {
            return false;
        }
        let n = fits.len() as u32;
        let k = self.vd_bits(ilog(n - 1), k);
        if k as usize >= fits.len() {
            return false;
        }
        if !self.is_enc() {
            let i = fits[k as usize];
            let ok = if tail {
                self.vd_put(self.pos, d.tail_data(i), d.tail_bits(i) as usize)
                    .is_some()
            } else {
                self.vd_build(i).is_some()
            };
            if !ok {
                return false;
            }
        }
        true
    }

    fn vd_book(&mut self, next: &mut u32) -> u32 {
        let d = dict();
        let nb = d.books();
        let p = if *next < nb as u32 { *next } else { 0 };
        let mut i = 0u32;
        let mut hit = false;
        if self.is_enc() {
            let w = self.bwin();
            for j in 0..nb {
                if d.book_key(j) == w
                    && self.same_at(self.pos, d.book_data(j), d.book_bits(j) as usize)
                {
                    i = j as u32;
                    hit = true;
                    break;
                }
            }
        }
        if self.cbit_vq(vq::BOOK, u32::from(hit)) == 0 {
            return 0;
        }
        let next_bit = if self.is_enc() { u32::from(i == p) } else { 0 };
        if self.cbit_vq(vq::NEXT, next_bit) == 0 {
            i = self.vd_bits(ilog(nb as u32 - 1), i);
            if i >= nb as u32 {
                return 0;
            }
        } else {
            i = p;
        }
        if !self.is_enc()
            && self
                .vd_put(
                    self.pos,
                    d.book_data(i as usize),
                    d.book_bits(i as usize) as usize,
                )
                .is_none()
        {
            return 0;
        }
        *next = i + 1;
        i + 1
    }

    pub(crate) fn cst(&mut self, n: u32, k: u32) -> Option<()> {
        if self.enc {
            if self.bget(n)? != k {
                return None;
            }
        } else {
            self.bput(n, k)?;
        }
        Some(())
    }
}

/// Packet-type model (`apt` in `vb_ctx`).
pub(crate) fn vorbis_type_model() -> Model {
    Model::new(CFG[m::CH])
}

/// Floor-class-choice model (`M_FCLASS` in `vb_ctx`).
pub(crate) fn vorbis_fclass_model() -> Model {
    Model::new(CFG[m::FCLASS])
}

const F_NSLOT_BASE: usize = 0;

/// Vector-quantiser probability slots (`VQ_*` in `vb.h`).
pub mod vq {
    pub const WHOLE: usize = 0;
    pub const BOOK: usize = 1;
    pub const NEXT: usize = 2;
    pub const TAIL: usize = 3;
    pub const N: usize = 4;
}

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

fn rev32(mut x: u32) -> u32 {
    x = (x >> 1 & 0x5555_5555) | (x & 0x5555_5555) << 1;
    x = (x >> 2 & 0x3333_3333) | (x & 0x3333_3333) << 2;
    x = (x >> 4 & 0x0F0F_0F0F) | (x & 0x0F0F_0F0F) << 4;
    x = (x >> 8 & 0x00FF_00FF) | (x & 0x00FF_00FF) << 8;
    x >> 16 | x << 16
}

fn bk_words(b: &mut Book) {
    let mut mk = [0u32; 33];
    for i in 0..b.ent as usize {
        let l = b.len[i] as usize;
        if l == 0 {
            continue;
        }
        let mut e = mk[l];
        assert!(l >= 32 || e >> l == 0, "over-populated codebook");
        b.code[i] = e;
        b.rcode[i] = if l < 32 {
            rev32(e) >> (32 - l)
        } else {
            rev32(e)
        };
        let mut j = l;
        while j > 0 {
            if mk[j] & 1 != 0 {
                mk[j] = if j == 1 { mk[1] + 1 } else { mk[j - 1] << 1 };
                break;
            }
            mk[j] += 1;
            j -= 1;
        }
        let mut j = l + 1;
        while j < 33 {
            if mk[j] >> 1 != e {
                break;
            }
            e = mk[j];
            mk[j] = mk[j - 1] << 1;
            j += 1;
        }
    }
}

fn bk_tree(b: &mut Book) {
    let used = b.len.iter().filter(|&&l| l != 0).count() as u32;
    let cap = (used + 2) as usize;
    b.nd = vec![0i32; 2 * cap];
    let mut n = 1i32;
    for i in 0..b.ent as usize {
        if b.len[i] == 0 {
            continue;
        }
        let mut idx = 0usize;
        for k in (2..=b.len[i] as u32).rev() {
            let c = 2 * idx + ((b.code[i] >> (k - 1)) & 1) as usize;
            let mut t = b.nd[c];
            if t == 0 {
                assert!((n as usize) < cap, "codebook tree overflows");
                t = n;
                n += 1;
                b.nd[c] = t;
            }
            assert!(t > 0, "codebook is not prefix free");
            idx = t as usize;
        }
        idx = 2 * idx + (b.code[i] & 1) as usize;
        assert!(b.nd[idx] == 0, "codebook is not prefix free");
        b.nd[idx] = -(i as i32 + 1);
    }
}

fn lk1(entries: u32, dim: u32) -> u32 {
    let mut v = 0u32;
    loop {
        let mut p = 1u64;
        let mut over = false;
        for _ in 0..dim {
            if p > u64::from(entries) / (u64::from(v) + 1) {
                over = true;
                break;
            }
            p *= u64::from(v) + 1;
        }
        if over || p > u64::from(entries) {
            return v;
        }
        v += 1;
    }
}

fn bk_look(b: &mut Book) {
    b.divshift = 24 + ilog(b.nv - 1);
    b.divmul = (((1u64 << b.divshift) + u64::from(b.nv) - 1) / u64::from(b.nv)) as u32;
    let mx = *b.mult.iter().max().unwrap_or(&0);
    b.base = mx + 1;
    b.off = b.base >> 1;
    b.inv = vec![u32::MAX; b.base as usize];
    for (i, &v) in b.mult.iter().enumerate() {
        assert!(b.inv[v as usize] == u32::MAX, "duplicate multiplicand");
        b.inv[v as usize] = i as u32;
    }
    b.dig.clear();
    if u64::from(b.ent) * u64::from(b.dim) <= VB_DIGTAB && b.base <= 32768 {
        b.dig = vec![0i16; b.ent as usize * b.dim as usize];
        for i in 0..b.ent as usize {
            let mut t = i as u32;
            for k in 0..b.dim as usize {
                let next = ((u64::from(t) * u64::from(b.divmul)) >> b.divshift) as u32;
                b.dig[i * b.dim as usize + k] =
                    (b.mult[(t - next * b.nv) as usize] as i32 - b.off as i32) as i16;
                t = next;
            }
        }
    }
    let mut np = 1u64;
    if b.nv > 1 {
        for _ in 0..b.dim {
            np *= u64::from(b.nv);
        }
    }
    for i in 0..b.ent as usize {
        if b.len[i] != 0 && i as u64 >= np {
            panic!("codebook entry exceeds lookup grid");
        }
    }
    b.fz.clear();
    b.fzm = 0;
    let w = (np / u64::from(b.nv.max(1))) as usize;
    if b.dim != 0 && u64::from(b.dim) * w as u64 <= VB_FZMAX {
        b.fz = vec![0u8; b.dim as usize * w];
        for i in 0..b.ent as usize {
            if b.len[i] == 0 {
                continue;
            }
            let mut t = i as u32;
            let mut pw = 1usize;
            for k in 0..b.dim as usize {
                let next = ((u64::from(t) * u64::from(b.divmul)) >> b.divshift) as u32;
                let d = b.mult[(t - next * b.nv) as usize] as i32 - b.off as i32;
                let fz = if d != 0 { 0x02 } else { 0x01 }
                    | if d > 0 {
                        0x04
                    } else if d < 0 {
                        0x08
                    } else {
                        0
                    }
                    | if d == 1 || d == -1 {
                        0x10
                    } else if d != 0 {
                        0x20
                    } else {
                        0
                    };
                b.fz[k * w + i % pw] |= fz as u8;
                t = next;
                pw *= b.nv as usize;
            }
        }
        let mut settles = false;
        for &f in &b.fz {
            b.fzm |= f;
            if f != 0 && ((f & 0x03) != 0x03 || (f & 0x02 != 0 && (f & 0x0c) != 0x0c)) {
                settles = true;
            }
        }
        if !settles {
            b.fz.clear();
        }
    }
    if b.fzm == 0 {
        b.fzm = 0x3f;
    }
}

fn pool_slot(ctx: &mut Ctx, b: &Book) -> u32 {
    let mut buf = vec![0u8; b.ent as usize];
    let all = b.len.iter().all(|&l| l != 0);
    for (i, &l) in b.len.iter().enumerate() {
        buf[i] = if l != 0 { l } else { 0xff };
    }
    let len = if all { &b.len[..] } else { &buf[..] };
    let mut best = 0usize;
    let mut bd = u32::MAX;
    for i in 0..ctx.nsl {
        let s = &ctx.sl[i];
        if s.ent != b.ent || s.nv != b.nv || s.dm != b.dm || s.de != b.de || s.ds != b.ds {
            continue;
        }
        let d = s
            .len
            .iter()
            .zip(len)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        if d < bd {
            bd = d;
            best = i;
            if d == 0 {
                break;
            }
        }
    }
    let nu = b.len.iter().filter(|&&l| l != 0).count() as u32;
    let nrm = if bd >= 0x0100_0000 {
        u32::MAX
    } else if nu != 0 {
        (bd << 8) / nu
    } else if bd != 0 {
        u32::MAX
    } else {
        0
    };
    if nrm <= 0x100 {
        ctx.sl[best].use_count += 1;
        ctx.st[best] = 1;
        return best as u32;
    }
    let k;
    if ctx.nsl < VB_NSLOT {
        k = ctx.nsl;
        ctx.nsl += 1;
    } else if nrm > 0xffe {
        k = (0..VB_NSLOT).min_by_key(|&i| ctx.sl[i].use_count).unwrap();
        ctx.clear[k] = true;
    } else {
        k = best;
    }
    if ctx.nsl == VB_NSLOT {
        let mut sum = 0u32;
        for i in 0..ctx.nsl {
            if i != k {
                sum = sum.saturating_add(ctx.sl[i].use_count);
            }
        }
        ctx.sl[k].use_count = sum >> ilog((VB_NSLOT >> 1) as u32);
    }
    let s = &mut ctx.sl[k];
    s.ent = b.ent;
    s.nv = b.nv;
    s.dm = b.dm;
    s.de = b.de;
    s.ds = b.ds;
    s.len.clear();
    s.len.extend_from_slice(len);
    ctx.st[k] = 1;
    k as u32
}

fn f32(b: &mut Book, w: u32) {
    b.dm = w & 0x1f_ffff;
    b.de = ((w >> 21) & 0x3ff) as i32 - 788;
    b.ds = (w >> 31) as i32;
    if b.dm == 0 {
        b.de = 0;
        b.ds = 0;
        return;
    }
    while b.dm & 1 == 0 {
        b.dm >>= 1;
        b.de += 1;
    }
}

impl<'a, 'c> Reader<'a, 'c> {
    pub(crate) fn lengths(&mut self, b: &mut Book) -> Option<()> {
        let ent = b.ent as usize;
        b.len = vec![0u8; ent];
        if self.tfld(f::ORD, 1, 1)? != 0 {
            let mut got = 0usize;
            let mut cur = self.fld(m::ORDF, 5, 0)? + 1;
            while got < ent {
                let n = self.fld(m::ORDR, ilog((ent - got) as u32), 0)? as usize;
                if n > ent - got || cur > 32 {
                    return None;
                }
                for slot in &mut b.len[got..got + n] {
                    *slot = cur as u8;
                }
                got += n;
                cur += 1;
            }
            return Some(());
        }
        if self.tfld(f::SPARSE, 1, 1)? == 0 {
            for i in 0..ent {
                b.len[i] = (self.fld(m::LEN, 5, 0)? + 1) as u8;
            }
            return Some(());
        }
        let mut used = self.tfld(f::USE0, 1, 1)? != 0;
        for i in 0..ent {
            if i != 0 {
                let prev = used;
                used = self.tfld(if prev { f::USED } else { f::USEU }, 1, 1)? != 0;
            }
            if used {
                b.len[i] = (self.fld(m::LEN, 5, 0)? + 1) as u8;
            }
        }
        Some(())
    }

    pub(crate) fn flt(&mut self, expblk: usize, sgn: usize) -> Option<u32> {
        let w = if self.enc { self.bget(32)? } else { 0 };
        let s = self.tv(sgn, 1, w >> 31);
        let e = self.mv(expblk, (w >> 21) & 0x3ff, 0);
        let m = self.mv(m::FMANT, w & 0x1f_ffff, 0);
        let w = (s << 31) | ((e & 0x3ff) << 21) | (m & 0x1f_ffff);
        if !self.enc {
            self.bput(32, w)?;
        }
        Some(w)
    }

    pub(crate) fn book(&mut self, j: u32, room: &mut usize) -> Option<Book> {
        self.cst(24, 0x56_43_42)?;
        let mut b = Book::default();
        b.dim = self.fld(m::DIM, 16, 0)?;
        b.ent = self.fld(m::ENT, 24, 0)?;
        if b.dim == 0 || b.ent > 1 << 20 || b.ent as usize > *room {
            return None;
        }
        *room -= b.ent as usize;
        if ilog(b.dim) + ilog(b.ent) > 24 {
            return None;
        }
        b.len = vec![0; b.ent as usize];
        b.code = vec![0; b.ent as usize];
        b.rcode = vec![0; b.ent as usize];
        self.lengths(&mut b)?;
        bk_words(&mut b);
        bk_tree(&mut b);
        let lk = self.tfld(f::LOOK, 2, 4)?;
        b.look = lk as u8;
        if lk == 0 {
            return Some(b);
        }
        if lk != 1 {
            return None;
        }
        let w0 = self.flt(m::FEXP0, f::MINSG)?;
        f32(&mut b, w0);
        let w1 = self.flt(m::FEXP1, f::DLTSG)?;
        f32(&mut b, w1);
        let vb = self.fld(m::VBITS, 4, 0)? + 1;
        self.tfld(f::SEQ, 1, 1)?;
        b.nv = lk1(b.ent, b.dim);
        b.mult = vec![0; b.nv as usize];
        let mk = if vb > 8 || b.nv > 0x100 {
            m::MULTW
        } else {
            m::MULT
        };
        for i in 0..b.nv {
            let p = if i & 1 != 0 {
                (b.nv >> 1).wrapping_sub((i + 1) / 2)
            } else {
                (b.nv >> 1).wrapping_add(i / 2)
            };
            b.mult[i as usize] = self.fld(mk, vb, p)?;
        }
        if b.nv == 0 {
            return None;
        }
        bk_look(&mut b);
        b.slot = pool_slot(self.ctx, &b);
        let _ = j;
        Some(b)
    }
}

impl<'a, 'c> Reader<'a, 'c> {
    /// Parse the codebook list (after the `\x05vorbis` magic).
    pub(crate) fn codebooks(&mut self) -> Option<Vec<Book>> {
        let nb = self.fld(m::NBOOK, 8, 0)? + 1;
        let mut room = 1usize << 16;
        room += 16 * self.buf.len();
        let mut books = Vec::with_capacity(nb as usize);
        let mut next = 0u32;
        for j in 0..nb {
            let at = self.pos;
            let d = if self.quiet != 0 {
                0
            } else {
                self.vd_book(&mut next)
            };
            if d == 0 {
                books.push(self.book(j, &mut room)?);
            } else {
                self.set_quiet(true);
                let b = self.book(j, &mut room)?;
                self.set_quiet(false);
                if self.pos != at + dict().book_bits(d as usize - 1) as usize {
                    return None;
                }
                books.push(b);
            }
        }
        Some(books)
    }
}

/// Parse the codebook section of a raw Vorbis setup packet.
pub fn parse_codebooks(packet: &[u8]) -> Option<(Ctx, Vec<Book>, usize)> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_at(packet, 0, &mut ctx);
    if r.bget(8)? != 5 {
        return None;
    }
    for c in b"vorbis" {
        if r.bget(8)? != u32::from(*c) {
            return None;
        }
    }
    let books = r.codebooks()?;
    let pos = r.pos();
    drop(r);
    Some((ctx, books, pos))
}

/// FNV-1a hash of a book's length vector, for differential tests.
pub fn length_hash(b: &Book) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    for &l in &b.len {
        h ^= u64::from(l);
        h = h.wrapping_mul(1_099_511_628_211);
    }
    h
}
