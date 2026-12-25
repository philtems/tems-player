// SPDX-License-Identifier: GPL-3.0-only

//! Whole Vorbis setup-header coding (`setup`, `vb_hdr_enc/dec`).

use blr_core::rc::{Decoder, Encoder};

use crate::codebook::{m, Book, Ctx, Reader};
use crate::floor::{floors, Floor};
use crate::mapping::{mappings, Mapping, Modes};
use crate::residue::{residues, Residue};

/// Parsed setup packet.
#[derive(Clone)]
pub struct Setup {
    /// Codebooks.
    pub books: Vec<Book>,
    /// Floors.
    pub floors: Vec<Floor>,
    /// Residues.
    pub residues: Vec<Residue>,
    /// Mappings.
    pub maps: Vec<Mapping>,
    /// Modes.
    pub modes: Modes,
}

fn ident(r: &mut Reader) -> Option<()> {
    r.cst(8, 1)?;
    for c in b"vorbis" {
        r.cst(8, u32::from(*c))?;
    }
    r.cst(32, 0)?;
    let ch = r.fld(m::CH, 8, 0)?;
    let rate = r.fld(m::RATE, 32, 0)?;
    let _ = r.fld(m::BRMAX, 32, 0)?;
    let nominal = r.fld(m::BRNOM, 32, 0)?;
    let _ = r.fld(m::BRMIN, 32, 0)?;
    let v = r.fld(m::BLK, 8, 0)?;
    let bs0 = 1u32 << (v & 15);
    let bs1 = 1u32 << (v >> 4);
    let _ = r.fld(m::FRAME, 8, 0)?;
    if ch < 1 || rate < 1 || bs0 < 64 || bs1 < bs0 || bs1 > 8192 {
        return None;
    }
    let _ = nominal;
    Some(())
}

/// Encode a raw Vorbis identification packet (`vb_hdr_enc` with `which = 0`).
pub fn encode_ident(packet: &[u8]) -> Option<Vec<u8>> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_at(packet, 0, &mut ctx);
    ident(&mut r)?;
    Some(r.finish())
}

/// Encode an identification packet into an existing coder.
pub fn encode_ident_into(packet: &[u8], ctx: &mut Ctx, e: Encoder) -> Option<Encoder> {
    let mut r = Reader::new_owned(packet, 0, ctx, e);
    ident(&mut r)?;
    r.into_encoder()
}

/// Decode an identification stream from an existing decoder.
pub fn decode_ident_into<'a>(
    len: usize,
    ctx: &mut Ctx,
    d: Decoder<'a>,
) -> Option<(Decoder<'a>, Vec<u8>)> {
    let mut r = Reader::new_dec_owned(len, ctx, d);
    ident(&mut r)?;
    r.into_decoder()
}

/// Decode a model-coded identification stream of `len` bytes.
pub fn decode_ident(data: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_dec(data, len, &mut ctx);
    ident(&mut r)?;
    Some(r.finish())
}

fn setup(r: &mut Reader, ch: u32) -> Option<Setup> {
    let whole = r.vd_pick(false);
    if whole {
        r.set_quiet(true);
    }
    r.cst(8, 5)?;
    for c in b"vorbis" {
        r.cst(8, u32::from(*c))?;
    }
    let books = r.codebooks()?;
    let rest = if whole { false } else { r.vd_pick(true) };
    if rest {
        r.set_quiet(true);
    }
    let fl = floors(r)?;
    let rs = residues(r)?;
    let (maps, modes) = mappings(r, ch)?;
    if whole || rest {
        r.set_quiet(false);
    }
    Some(Setup {
        books,
        floors: fl,
        residues: rs,
        maps,
        modes,
    })
}

/// Parse a raw setup packet, without producing a coded stream.
pub fn parse_setup(packet: &[u8], ch: u32) -> Option<Setup> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_at(packet, 0, &mut ctx);
    setup(&mut r, ch)
}

/// Decode a model-coded setup stream into a raw packet (`vb_hdr_dec`).
pub fn decode_setup(data: &[u8], len: usize, ch: u32) -> Option<Vec<u8>> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_dec(data, len, &mut ctx);
    setup(&mut r, ch)?;
    Some(r.finish())
}

/// Encode a raw setup packet into the model-coded stream (`vb_hdr_enc`).
pub fn encode_setup(packet: &[u8], ch: u32) -> Option<Vec<u8>> {
    let mut ctx = Ctx::new();
    let mut r = Reader::new_at(packet, 0, &mut ctx);
    setup(&mut r, ch)?;
    Some(r.finish())
}

/// Encode a setup packet into an existing coder and return the parsed setup.
pub fn encode_setup_into(
    packet: &[u8],
    ch: u32,
    ctx: &mut Ctx,
    e: Encoder,
) -> Option<(Encoder, Setup)> {
    let mut r = Reader::new_owned(packet, 0, ctx, e);
    let st = setup(&mut r, ch)?;
    Some((r.into_encoder()?, st))
}

/// Decode a setup stream from an existing decoder into a raw packet.
pub fn decode_setup_into<'a>(
    len: usize,
    ch: u32,
    ctx: &mut Ctx,
    d: Decoder<'a>,
) -> Option<(Decoder<'a>, Vec<u8>, Setup)> {
    let mut r = Reader::new_dec_owned(len, ctx, d);
    let st = setup(&mut r, ch)?;
    let (d, raw) = r.into_decoder()?;
    Some((d, raw, st))
}
