// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for full Opus packet decoding.
//!
//! `tools/opus-dec-vectors.c` runs the real `opus_decode` in `OREC_ANALYZE`
//! mode over CELT-only, SILK-only and hybrid packets extracted from the test
//! corpus.

use blr_opus::celt::context::CeltContext;
use blr_opus::hooks::{Hook, Model};
use blr_opus::opus::OpusDecoder;
use blr_opus::trace::{Op, OpKind};

const CELT_PACKETS: &[u8] = include_bytes!("fixtures/celt_packets.bin");
const CELT_VECTORS: &str = include_str!("fixtures/opus_dec.txt");
const SILK_PACKETS: &[u8] = include_bytes!("fixtures/silk_packets.bin");
const SILK_VECTORS: &str = include_str!("fixtures/opus_silk.txt");
const HYB_PACKETS: &[u8] = include_bytes!("fixtures/hyb_packets.bin");
const HYB_VECTORS: &str = include_str!("fixtures/opus_hyb.txt");

#[derive(Debug, Clone, Copy)]
struct Expected {
    op: Op,
    ctx: CeltContext,
}

#[derive(Debug)]
struct Block {
    len: u32,
    result: i32,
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

fn parse(vectors: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in vectors.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        match f[0] {
            "BEGIN" => {
                let mut len = 0;
                for field in &f[1..] {
                    if let Some(v) = field.strip_prefix("len=") {
                        len = v.parse().unwrap();
                    }
                }
                blocks.push(Block {
                    len,
                    result: 0,
                    ops: Vec::new(),
                });
            }
            "RESULT" => {
                let b = blocks.last_mut().unwrap();
                for field in &f[1..] {
                    if let Some(v) = field.strip_prefix("r=") {
                        b.result = v.parse().unwrap();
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
                for field in &f[1..] {
                    let (k, val) = field.split_once('=').unwrap();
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
                blocks.last_mut().unwrap().ops.push(Expected { op, ctx });
            }
            _ => {}
        }
    }
    blocks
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
fn matches_c_packet_decode() {
    for (d, (packets_bytes, vectors, expected)) in [
        (CELT_PACKETS, CELT_VECTORS, 30usize),
        (SILK_PACKETS, SILK_VECTORS, 20),
        (HYB_PACKETS, HYB_VECTORS, 17),
    ]
    .into_iter()
    .enumerate()
    {
        let blocks = parse(vectors);
        assert_eq!(blocks.len(), expected);

        let mut packets = Vec::new();
        let mut pos = 0usize;
        while pos + 4 <= packets_bytes.len() {
            let len = u32::from_be_bytes([
                packets_bytes[pos],
                packets_bytes[pos + 1],
                packets_bytes[pos + 2],
                packets_bytes[pos + 3],
            ]) as usize;
            pos += 4;
            packets.push(&packets_bytes[pos..pos + len]);
            pos += len;
        }
        assert_eq!(packets.len(), expected);

        for (i, (packet, block)) in packets.iter().zip(blocks.iter()).enumerate() {
            assert_eq!(packet.len() as u32, block.len, "packet {i} length");
            let mut st = OpusDecoder::new(2);
            let mut h = Hook::analyze(packet.to_vec(), packet.len() as u32, Recorder::default());
            let r = st.decode(packet, &mut h);
            assert_eq!(r, block.result, "packet {i} result");
            let rec = h.into_model();
            assert_eq!(rec.ops.len(), block.ops.len(), "packet {i} op count");
            for (j, (ctx, got)) in rec.ops.iter().enumerate() {
                let want = &block.ops[j];
                let tag = format!("dataset {d} packet {i} op {j}");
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
            }
        }
    }
}
