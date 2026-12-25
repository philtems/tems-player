// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the SILK packet decoder.
//!
//! `tools/silk-vectors.c` runs the real `silk_Decode` over 20 SILK-only
//! packets from `tests/data/silk_speech_12k.opus` in `OREC_ANALYZE` mode.

use blr_opus::celt::context::CeltContext;
use blr_opus::hooks::{Hook, Model};
use blr_opus::silk::dec::decode;
use blr_opus::silk::{SilkDecControl, SilkDecoder};
use blr_opus::trace::{Op, OpKind};

const PACKETS: &[u8] = include_bytes!("fixtures/silk_packets.bin");
const VECTORS: &str = include_str!("fixtures/silk.txt");

#[derive(Debug, Clone, Copy)]
struct Expected {
    op: Op,
    band: i32,
    band1: i32,
    ch: i32,
    intra: i32,
    lm: i32,
}

#[derive(Debug)]
struct Block {
    len: u32,
    audiosize: i32,
    ms: i32,
    rate: i32,
    ch: i32,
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
                    len: 0,
                    audiosize: 0,
                    ms: 0,
                    rate: 0,
                    ch: 0,
                    result: 0,
                    ops: Vec::new(),
                };
                for field in &f[1..] {
                    let (k, v) = field.split_once('=').unwrap();
                    let v: i32 = v.parse().unwrap();
                    match k {
                        "len" => b.len = v as u32,
                        "audiosize" => b.audiosize = v,
                        "ms" => b.ms = v,
                        "rate" => b.rate = v,
                        "ch" => b.ch = v,
                        _ => {}
                    }
                }
                blocks.push(b);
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
                let mut band = 0;
                let mut band1 = 0;
                let mut ch = 0;
                let mut intra = 0;
                let mut lm = 0;
                for field in &f[1..] {
                    let (k, val) = field.split_once('=').unwrap();
                    let v: i32 = val.parse().unwrap();
                    match k {
                        "site" => site = v,
                        "kind" => kind = v,
                        "v" => opv = v,
                        "ftb" => ftb = v as u32,
                        "nsym" => nsym = v as u32,
                        "aux" => aux = v as u32,
                        "band" => band = v,
                        "band1" => band1 = v,
                        "ch" => ch = v,
                        "intra" => intra = v,
                        "lm" => lm = v,
                        _ => {}
                    }
                }
                let mut op = Op::new(kind_from(kind), site);
                op.v = opv;
                op.ftb = ftb;
                op.nsym = nsym;
                op.aux = aux;
                blocks.last_mut().unwrap().ops.push(Expected {
                    op,
                    band,
                    band1,
                    ch,
                    intra,
                    lm,
                });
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

fn spf(d: &[u8], fs: i32) -> i32 {
    let toc = d[0];
    if toc & 0x80 != 0 {
        let a = ((toc >> 3) & 3) as i32;
        (fs << a) / 400
    } else if (toc & 0x60) == 0x60 {
        if toc & 8 != 0 {
            fs / 50
        } else {
            fs / 100
        }
    } else {
        let a = ((toc >> 3) & 3) as i32;
        if a == 3 {
            fs * 60 / 1000
        } else {
            (fs << a) / 100
        }
    }
}

#[test]
fn matches_c_silk_decode() {
    let blocks = parse();
    assert_eq!(blocks.len(), 20);
    let mut packets = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= PACKETS.len() {
        let len = u32::from_be_bytes([
            PACKETS[pos],
            PACKETS[pos + 1],
            PACKETS[pos + 2],
            PACKETS[pos + 3],
        ]) as usize;
        pos += 4;
        packets.push(&PACKETS[pos..pos + len]);
        pos += len;
    }
    assert_eq!(packets.len(), 20);

    for (i, (packet, block)) in packets.iter().zip(blocks.iter()).enumerate() {
        let audiosize = spf(packet, 48000);
        assert_eq!(audiosize, block.audiosize, "packet {i} audiosize");
        assert_eq!(packet.len() as u32, block.len, "packet {i} len");
        let ch = if packet[0] & 4 != 0 { 2 } else { 1 };
        let ctrl = SilkDecControl {
            n_channels_api: ch,
            n_channels_internal: ch,
            api_sample_rate: 48000,
            internal_sample_rate: block.rate,
            payload_size_ms: block.ms,
        };
        let mut dec = SilkDecoder::default();
        let mut h = Hook::analyze(packet.to_vec(), packet.len() as u32, Recorder::default());
        let r = decode(&mut dec, &ctrl, 0, true, &mut h);
        assert_eq!(r, block.result, "packet {i} result");
        let rec = h.into_model();
        assert_eq!(rec.ops.len(), block.ops.len(), "packet {i} op count");
        for (j, (ctx, got)) in rec.ops.iter().enumerate() {
            let want = &block.ops[j];
            let tag = format!("packet {i} op {j}");
            assert_eq!(got.site, want.op.site, "{tag} site");
            assert_eq!(got.kind, want.op.kind, "{tag} kind");
            assert_eq!(got.v, want.op.v, "{tag} v");
            assert_eq!(got.ftb, want.op.ftb, "{tag} ftb");
            assert_eq!(got.nsym, want.op.nsym, "{tag} nsym");
            assert_eq!(got.aux, want.op.aux, "{tag} aux");
            assert_eq!(ctx.band, want.band, "{tag} band");
            assert_eq!(ctx.band1, want.band1, "{tag} band1");
            assert_eq!(ctx.ch, want.ch, "{tag} ch");
            assert_eq!(ctx.intra, want.intra, "{tag} intra");
            assert_eq!(ctx.lm, want.lm, "{tag} lm");
        }
    }
}
