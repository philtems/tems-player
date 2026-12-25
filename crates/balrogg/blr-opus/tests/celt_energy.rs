// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the CELT energy decoder.
//!
//! `tools/celt-energy-vectors.c` runs the real `celt_energy.c` in
//! `OREC_ANALYZE` mode and prints every model operation plus the `orec_*`
//! context. The Rust functions must emit the same ops in the same order.

use blr_opus::celt::context::CeltContext;
use blr_opus::celt::energy::{unquant_coarse_energy, unquant_energy_finalise, unquant_fine_energy};
use blr_opus::celt::CELT_MODE_48000_960_120;
use blr_opus::hooks::{Hook, Model};
use blr_opus::trace::{Op, OpKind};

const VECTORS: &str = include_str!("fixtures/celt_energy.txt");

#[derive(Debug, Clone, Copy)]
struct Expected {
    op: Op,
    band: i32,
    band1: i32,
    ch: i32,
    intra: i32,
    oftb: i32,
}

#[derive(Debug)]
struct Block {
    kind: String,
    storage: u32,
    start: i32,
    end: i32,
    intra: i32,
    c: i32,
    lm: i32,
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
        _ => panic!("bad op kind {v}"),
    }
}

fn parse() -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        if f[0] == "BEGIN" {
            let mut b = Block {
                kind: f[1].to_string(),
                storage: 0,
                start: 0,
                end: 0,
                intra: 0,
                c: 0,
                lm: 0,
                ops: Vec::new(),
            };
            for field in &f[2..] {
                let (k, v) = field.split_once('=').unwrap();
                let v: i32 = v.parse().unwrap();
                match k {
                    "storage" => b.storage = v as u32,
                    "start" => b.start = v,
                    "end" => b.end = v,
                    "intra" => b.intra = v,
                    "C" => b.c = v,
                    "LM" => b.lm = v,
                    _ => {}
                }
            }
            blocks.push(b);
        } else if f[0] == "op" {
            let mut site = 0;
            let mut kind = 0;
            let mut v = 0;
            let mut ftb = 0;
            let mut nsym = 0;
            let mut aux = 0;
            let mut band = 0;
            let mut band1 = 0;
            let mut ch = 0;
            let mut intra = 0;
            let mut oftb = 0;
            for field in &f[1..] {
                let (k, val) = field.split_once('=').unwrap();
                let val: i64 = val.parse().unwrap();
                match k {
                    "site" => site = val as i32,
                    "kind" => kind = val as i32,
                    "v" => v = val as i32,
                    "ftb" => ftb = val as u32,
                    "nsym" => nsym = val as u32,
                    "aux" => aux = val as u32,
                    "band" => band = val as i32,
                    "band1" => band1 = val as i32,
                    "ch" => ch = val as i32,
                    "intra" => intra = val as i32,
                    "oftb" => oftb = val as i32,
                    _ => {}
                }
            }
            let mut op = Op::new(kind_from(kind), site);
            op.v = v;
            op.ftb = ftb;
            op.nsym = nsym;
            op.aux = aux;
            blocks.last_mut().unwrap().ops.push(Expected {
                op,
                band,
                band1,
                ch,
                intra,
                oftb,
            });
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

fn buffer(storage: u32) -> Vec<u8> {
    (0..storage)
        .map(|i| (i.wrapping_mul(73).wrapping_add(17) & 0xFF) as u8)
        .collect()
}

#[test]
fn matches_c_energy_ops() {
    let blocks = parse();
    assert_eq!(blocks.len(), 7);
    let m = &CELT_MODE_48000_960_120;

    for (case, block) in blocks.iter().enumerate() {
        let mut h = Hook::analyze(buffer(block.storage), block.storage, Recorder::default());
        match block.kind.as_str() {
            "coarse" => unquant_coarse_energy(
                m,
                block.start,
                block.end,
                block.intra,
                &mut h,
                block.c,
                block.lm,
            ),
            "fine" => {
                let fine: Vec<i32> = if block.storage == 1 {
                    vec![8; 21]
                } else {
                    (0..21).map(|i| (i * 3) % 9).collect()
                };
                unquant_fine_energy(m, block.start, block.end, &fine, &mut h, block.c);
            }
            "final" => {
                let fine: Vec<i32> = (0..21).map(|i| (i * 5) % 10).collect();
                let prio: Vec<i32> = (0..21).map(|i| i & 1).collect();
                unquant_energy_finalise(
                    m,
                    block.start,
                    block.end,
                    &fine,
                    &prio,
                    20,
                    &mut h,
                    block.c,
                );
            }
            other => panic!("unknown block {other}"),
        }
        let rec = h.into_model();
        assert_eq!(rec.ops.len(), block.ops.len(), "case {case} op count");
        for (i, (ctx, got)) in rec.ops.iter().enumerate() {
            let want = &block.ops[i];
            assert_eq!(got.site, want.op.site, "case {case} op {i} site");
            assert_eq!(got.kind, want.op.kind, "case {case} op {i} kind");
            assert_eq!(got.v, want.op.v, "case {case} op {i} value");
            assert_eq!(got.ftb, want.op.ftb, "case {case} op {i} ftb");
            assert_eq!(got.nsym, want.op.nsym, "case {case} op {i} nsym");
            assert_eq!(got.aux, want.op.aux, "case {case} op {i} aux");
            assert_eq!(ctx.band, want.band, "case {case} op {i} band");
            assert_eq!(ctx.band1, want.band1, "case {case} op {i} band1");
            assert_eq!(ctx.ch, want.ch, "case {case} op {i} ch");
            assert_eq!(ctx.intra, want.intra, "case {case} op {i} intra");
            assert_eq!(ctx.ftb, want.oftb, "case {case} op {i} orec_ftb");
        }
    }
}
