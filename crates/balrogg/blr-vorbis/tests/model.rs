// SPDX-License-Identifier: GPL-3.0-only

//! Differential tests for the adaptive field model against `coder/model.c`.

use blr_core::rc::{Decoder, Encoder};
use blr_vorbis::model::{Model, ModelCfg};

const CFGS: [ModelCfg; 4] = [
    ModelCfg {
        depth: 5,
        sgn: 1,
        shist: 1,
        freeze: 1,
        bank: 1,
        order: 0,
    },
    ModelCfg {
        depth: 3,
        sgn: 0,
        shist: 0,
        freeze: 1,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 2,
        sgn: 1,
        shist: 0,
        freeze: 1,
        bank: 0,
        order: 0,
    },
    ModelCfg {
        depth: 4,
        sgn: 0,
        shist: 0,
        freeze: 1,
        bank: 1,
        order: 1,
    },
];

fn values(cfg: &ModelCfg) -> Vec<u32> {
    let mut s = 0x1234_5678u32;
    let mut out = Vec::with_capacity(512);
    for i in 0..512u32 {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        out.push(if cfg.order != 0 {
            i + (s & 1)
        } else {
            s & ((1u32 << cfg.depth) - 1)
        });
    }
    out
}

#[test]
fn matches_c_model_vectors() {
    let text = include_str!("fixtures/vorbis_model_vectors.txt");
    for line in text.lines().filter(|l| l.starts_with("case ")) {
        let mut fields = line.split_whitespace();
        assert_eq!(fields.next(), Some("case"));
        let case: usize = fields.next().unwrap().parse().unwrap();
        let n: usize = fields.next().unwrap().parse().unwrap();
        let hex = fields.next().unwrap();
        let expected: Vec<u8> = (0..n)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let cfg = CFGS[case];
        let vals = values(&cfg);

        let mut model = Model::new(cfg);
        let mut enc = Encoder::new();
        for &v in &vals {
            model.encode(&mut enc, v);
        }
        let got = enc.finish();
        assert_eq!(got, expected, "case {case} encoding");

        let mut model = Model::new(cfg);
        let mut dec = Decoder::new(&expected);
        for (i, &v) in vals.iter().enumerate() {
            assert_eq!(model.decode(&mut dec), v, "case {case} value {i}");
        }
    }
}
