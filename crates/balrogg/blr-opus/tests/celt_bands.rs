// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the CELT band/PVQ decoder.
//!
//! `tools/celt-bands-vectors.c` runs the real `celt_bands.c` in
//! `OREC_ANALYZE` mode over 48 parameter combinations and prints every model
//! operation with its `orec_*` context.

use blr_opus::celt::bands::quant_all_bands;
use blr_opus::celt::context::CeltContext;
use blr_opus::celt::CELT_MODE_48000_960_120;
use blr_opus::hooks::{Hook, Model};
use blr_opus::trace::{Op, OpKind};

const VECTORS: &str = include_str!("fixtures/celt_bands.txt");

#[derive(Debug, Clone, Copy)]
struct Expected {
    op: Op,
    band: i32,
    band1: i32,
    ch: i32,
    lm: i32,
    spread: i32,
    trans: i32,
    c: i32,
    pvq_n: i32,
    pvq_k: i32,
    pvqoff: i32,
    pvqrole: i32,
    pdep: i32,
    p_b: i32,
    pb: i32,
    tfc: i32,
    frame: i32,
}

#[derive(Debug)]
struct Block {
    c: i32,
    lm: i32,
    short: bool,
    dual: i32,
    intensity: i32,
    ch: i32,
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
        if f[0] == "BEGIN" {
            let mut b = Block {
                c: 0,
                lm: 0,
                short: false,
                dual: 0,
                intensity: 0,
                ch: 0,
                ops: Vec::new(),
            };
            for field in &f[1..] {
                let (k, v) = field.split_once('=').unwrap();
                let v: i32 = v.parse().unwrap();
                match k {
                    "C" => b.c = v,
                    "LM" => b.lm = v,
                    "short" => b.short = v != 0,
                    "dual" => b.dual = v,
                    "intensity" => b.intensity = v,
                    "ch" => b.ch = v,
                    _ => {}
                }
            }
            blocks.push(b);
        } else if f[0] == "op" {
            let mut site = 0;
            let mut kind = 0;
            let mut opv = 0;
            let mut ftb = 0;
            let mut nsym = 0;
            let mut aux = 0;
            let mut band = 0;
            let mut band1 = 0;
            let mut ch = 0;
            let mut lm = 0;
            let mut spread = 0;
            let mut trans = 0;
            let mut c = 0;
            let mut pvq_n = 0;
            let mut pvq_k = 0;
            let mut pvqoff = 0;
            let mut pvqrole = 0;
            let mut pdep = 0;
            let mut p_b = 0;
            let mut pb = 0;
            let mut tfc = 0;
            let mut frame = 0;
            for field in &f[1..] {
                let (k, val) = field.split_once('=').unwrap();
                let val: i64 = val.parse().unwrap();
                match k {
                    "site" => site = val as i32,
                    "kind" => kind = val as i32,
                    "v" => opv = val as i32,
                    "ftb" => ftb = val as u32,
                    "nsym" => nsym = val as u32,
                    "aux" => aux = val as u32,
                    "band" => band = val as i32,
                    "band1" => band1 = val as i32,
                    "ch" => ch = val as i32,
                    "lm" => lm = val as i32,
                    "spread" => spread = val as i32,
                    "trans" => trans = val as i32,
                    "C" => c = val as i32,
                    "pvqN" => pvq_n = val as i32,
                    "pvqK" => pvq_k = val as i32,
                    "pvqoff" => pvqoff = val as i32,
                    "pvqrole" => pvqrole = val as i32,
                    "pdep" => pdep = val as i32,
                    "pB" => p_b = val as i32,
                    "pb" => pb = val as i32,
                    "tfc" => tfc = val as i32,
                    "frame" => frame = val as i32,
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
                lm,
                spread,
                trans,
                c,
                pvq_n,
                pvq_k,
                pvqoff,
                pvqrole,
                pdep,
                p_b,
                pb,
                tfc,
                frame,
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

#[test]
fn matches_c_band_ops() {
    let blocks = parse();
    assert_eq!(blocks.len(), 48);
    let m = &CELT_MODE_48000_960_120;
    let buf: Vec<u8> = (0..256u32)
        .map(|i| (i.wrapping_mul(73).wrapping_add(17) & 0xFF) as u8)
        .collect();

    for (case, block) in blocks.iter().enumerate() {
        let pulses: Vec<i32> = (0..21)
            .map(|i| (i * 7 + block.c * 3 + block.lm) % 60)
            .collect();
        let tf_res: Vec<i32> = (0..21).map(|i| (i % 3) - 1).collect();
        let mut h = Hook::analyze(buf.clone(), 256, Recorder::default());
        quant_all_bands(
            m,
            0,
            21,
            block.c,
            &pulses,
            block.short,
            2,
            block.dual,
            block.intensity,
            &tf_res,
            800,
            0,
            &mut h,
            block.lm,
            21,
            block.ch,
        );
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
            assert_eq!(ctx.band, want.band, "{tag} band");
            assert_eq!(ctx.band1, want.band1, "{tag} band1");
            assert_eq!(ctx.ch, want.ch, "{tag} ch");
            assert_eq!(ctx.lm, want.lm, "{tag} lm");
            assert_eq!(ctx.spread, want.spread, "{tag} spread");
            assert_eq!(ctx.trans, want.trans, "{tag} trans");
            assert_eq!(ctx.c, want.c, "{tag} C");
            assert_eq!(ctx.pvq_n, want.pvq_n, "{tag} pvqN");
            assert_eq!(ctx.pvq_k, want.pvq_k, "{tag} pvqK");
            assert_eq!(ctx.pvqoff, want.pvqoff, "{tag} pvqoff");
            assert_eq!(ctx.pvqrole, want.pvqrole, "{tag} pvqrole");
            assert_eq!(ctx.pdep, want.pdep, "{tag} pdep");
            assert_eq!(ctx.p_b, want.p_b, "{tag} pB");
            assert_eq!(ctx.pb, want.pb, "{tag} pb");
            assert_eq!(ctx.tfc, want.tfc, "{tag} tfc");
            assert_eq!(ctx.frame, want.frame, "{tag} frame");
        }
    }
}
