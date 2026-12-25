// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the top-level CELT frame decode.
//!
//! `tools/celt-dec-vectors.c` runs the real `celt_dec.c` in `OREC_ANALYZE`
//! mode over channels/frame sizes/lengths and prints every model operation
//! with the complete `orec_*` context, including an FNV hash of `fq`/`fpri`.

use blr_opus::celt::context::CeltContext;
use blr_opus::celt::dec::{celt_decode_with_ec, CeltDecoder};
use blr_opus::hooks::{Hook, Model};
use blr_opus::trace::{Op, OpKind};

const VECTORS: &str = include_str!("fixtures/celt_dec.txt");

#[derive(Debug, Clone, Copy)]
struct Expected {
    op: Op,
    ctx: CeltContext,
    fqhash: u64,
}

#[derive(Debug)]
struct Block {
    channels: i32,
    frame_size: i32,
    len: i32,
    result: i32,
    rng: u32,
    ops: Vec<Expected>,
}

fn kind_from(v: i32) -> OpKind {
    match v {
        0 => OpKind::Icdf,
        1 => OpKind::Icdf16,
        2 => OpKind::Logp,
        3 => OpKind::Bits,
        4 => OpKind::Uint,
        5 => OpKind::Laplace,
        6 => OpKind::Theta,
        _ => panic!("bad kind {v}"),
    }
}

fn parse() -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        match f[0] {
            "BEGIN" => {
                let mut b = Block {
                    channels: 0,
                    frame_size: 0,
                    len: 0,
                    result: 0,
                    rng: 0,
                    ops: Vec::new(),
                };
                for field in &f[1..] {
                    let (k, v) = field.split_once('=').unwrap();
                    let v: i32 = v.parse().unwrap();
                    match k {
                        "channels" => b.channels = v,
                        "frame_size" => b.frame_size = v,
                        "len" => b.len = v,
                        _ => {}
                    }
                }
                blocks.push(b);
            }
            "RESULT" => {
                let b = blocks.last_mut().unwrap();
                for field in &f[1..] {
                    let (k, v) = field.split_once('=').unwrap();
                    match k {
                        "r" => b.result = v.parse().unwrap(),
                        "rng" => b.rng = v.parse().unwrap(),
                        _ => {}
                    }
                }
            }
            "op" => {
                let mut site = 0;
                let mut kind = 0;
                let mut opv = 0;
                let mut ftb = 0;
                let mut nsym = 0;
                let mut aux = 0;
                let mut ctx = CeltContext::default();
                let mut fqhash = 0u64;
                for field in &f[1..] {
                    let (k, val) = field.split_once('=').unwrap();
                    if k == "fqhash" {
                        fqhash = val.parse().unwrap();
                        continue;
                    }
                    let v64: i64 = val.parse().unwrap();
                    let v = v64 as i32;
                    match k {
                        "site" => site = v,
                        "kind" => kind = v,
                        "v" => opv = v,
                        "ftb" => ftb = v as u32,
                        "nsym" => nsym = v as u32,
                        "aux" => aux = v as u32,
                        "band" => ctx.band = v,
                        "band1" => ctx.band1 = v,
                        "ch" => ctx.ch = v,
                        "intra" => ctx.intra = v,
                        "lm" => ctx.lm = v,
                        "ftb2" => ctx.ftb = v,
                        "spread" => ctx.spread = v,
                        "trans" => ctx.trans = v,
                        "C" => ctx.c = v,
                        "fstart" => ctx.fstart = v,
                        "flen" => ctx.flen = v,
                        "trim" => ctx.trim = v,
                        "bstart" => ctx.bstart = v,
                        "bend" => ctx.bend = v,
                        "pvqN" => ctx.pvq_n = v,
                        "pvqK" => ctx.pvq_k = v,
                        "pvqoff" => ctx.pvqoff = v,
                        "pvqrole" => ctx.pvqrole = v,
                        "pdep" => ctx.pdep = v,
                        "pB" => ctx.p_b = v,
                        "pb" => ctx.pb = v,
                        "tfc" => ctx.tfc = v,
                        "frame" => ctx.frame = v,
                        "cframe" => ctx.cframe = v,
                        _ => {}
                    }
                }
                let mut op = Op::new(kind_from(kind), site);
                op.v = opv;
                op.ftb = ftb;
                op.nsym = nsym;
                op.aux = aux;
                blocks
                    .last_mut()
                    .unwrap()
                    .ops
                    .push(Expected { op, ctx, fqhash });
            }
            _ => {}
        }
    }
    blocks
}

fn hash_ctx(ctx: &CeltContext) -> u64 {
    let mut h = 1469598103934665603u64;
    for i in 0..21 {
        h ^= ctx.fq[i] as u32 as u64;
        h = h.wrapping_mul(1099511628211);
        h ^= ctx.fpri[i] as u32 as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

#[derive(Default)]
struct Recorder {
    ctx: CeltContext,
    ops: Vec<(CeltContext, Op)>,
}

impl Recorder {
    fn note(&mut self, op: &mut Op) -> i32 {
        self.ops.push((self.ctx, *op));
        op.v
    }
}

impl Model for Recorder {
    fn set_context(&mut self, ctx: &CeltContext) {
        self.ctx = *ctx;
    }
    fn icdf(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn icdf16(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn logp(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn uint(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn bits(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn laplace(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn angle(&mut self, op: &mut Op) -> i32 {
        self.note(op)
    }
    fn frame(&mut self, _orig: &[u8], _mirror: Option<&[u8]>) {}
}

#[test]
fn matches_c_frame_decode() {
    let blocks = parse();
    assert_eq!(blocks.len(), 32);
    let buf: Vec<u8> = (0..1275u32)
        .map(|i| (i.wrapping_mul(73).wrapping_add(17) & 0xFF) as u8)
        .collect();

    for (case, block) in blocks.iter().enumerate() {
        let mut st = CeltDecoder::new(block.channels);
        st.stream_channels = block.channels;
        let mut h = Hook::analyze(
            buf[..block.len as usize].to_vec(),
            block.len as u32,
            Recorder::default(),
        );
        let r = celt_decode_with_ec(&mut st, block.len, block.frame_size, &mut h);
        assert_eq!(r, block.result, "case {case} result");
        assert_eq!(st.rng, block.rng, "case {case} rng");
        let rec = h.into_model();
        assert_eq!(rec.ops.len(), block.ops.len(), "case {case} op count");
        for (i, (ctx, got)) in rec.ops.iter().enumerate() {
            let want = &block.ops[i];
            let tag = format!("case {case} op {i}");
            assert_eq!(got.site, want.op.site, "{tag} site");
            assert_eq!(got.kind, want.op.kind, "{tag} kind");
            assert_eq!(got.v, want.op.v, "{tag} v");
            assert_eq!(got.ftb, want.op.ftb, "{tag} ftb");
            assert_eq!(got.nsym, want.op.nsym, "{tag} nsym");
            assert_eq!(got.aux, want.op.aux, "{tag} aux");
            let mut got_ctx = *ctx;
            got_ctx.fq = [0; 32];
            got_ctx.fpri = [0; 32];
            assert_eq!(got_ctx, want.ctx, "{tag} context");
            assert_eq!(hash_ctx(ctx), want.fqhash, "{tag} fq hash");
        }
    }
}
