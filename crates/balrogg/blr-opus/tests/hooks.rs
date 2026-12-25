// SPDX-License-Identifier: GPL-3.0-only

//! Synthetic round-trip for the instrumented entropy layer.
//!
//! A queue model synthesises a packet by feeding known values through the
//! hook layer; the analyzer then decodes the packet with a recording model,
//! logs every operation, replays it, and must reproduce the packet exactly.
//! This exercises the log/replay path independently of the CELT/SILK codecs.

use blr_opus::hooks::{Hook, Model};
use blr_opus::trace::{site, Op};
use std::collections::VecDeque;

const TAB8: [u8; 9] = [224, 192, 160, 128, 96, 64, 32, 0, 0];
const TAB16: [u16; 9] = [28672, 24576, 20480, 16384, 12288, 8192, 4096, 0, 0];

struct QueueModel {
    values: VecDeque<i32>,
    seen: Vec<Op>,
}

impl QueueModel {
    fn new(values: &[i32]) -> Self {
        Self {
            values: values.iter().copied().collect(),
            seen: Vec::new(),
        }
    }

    fn take(&mut self, op: &mut Op) -> i32 {
        self.seen.push(*op);
        self.values.pop_front().expect("queue underflow")
    }
}

impl Model for QueueModel {
    fn icdf(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn icdf16(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn logp(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn uint(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn bits(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn laplace(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn angle(&mut self, op: &mut Op) -> i32 {
        self.take(op)
    }
    fn frame(&mut self, _orig: &[u8], _mirror: Option<&[u8]>) {}
}

#[derive(Default)]
struct RecordModel {
    ops: Vec<Op>,
}

impl RecordModel {
    fn note(&mut self, op: &mut Op) -> i32 {
        self.ops.push(*op);
        op.v
    }
}

impl Model for RecordModel {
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

const VALUES: [i32; 10] = [1, 3, 5, 42, 54_321, 13, 2, 3, 2, 6];

fn calls<M: Model>(h: &mut Hook<M>) {
    assert!(h.dec_bit_logp(3, site::OREC_S_SILK_VAD));
    assert_eq!(h.dec_icdf(&TAB8, 8, site::OREC_S_SILK_TYPE_VAD), 3);
    assert_eq!(h.dec_icdf16(&TAB16, 15, site::OREC_S_SILK_TYPE_NOVAD), 5);
    assert_eq!(h.dec_uint(200, site::OREC_S_SILK_GAIN_MSB), 42);
    assert_eq!(h.dec_uint(100_000, site::OREC_S_SILK_GAIN_LSB), 54_321);
    assert_eq!(h.dec_bits(5, site::OREC_S_SILK_SEED), 13);
    assert_eq!(h.laplace(16, 8000), 2);
    assert_eq!(h.theta(8, true, 8, 2), 3);
    assert_eq!(h.theta(7, false, 1, 0), 2);
    assert_eq!(h.theta(9, false, 1, 2), 6);
}

#[test]
fn synth_then_analyze_roundtrip() {
    let mut synth = Hook::synthesize(vec![0; 256], 256, QueueModel::new(&VALUES));
    calls(&mut synth);
    assert!(synth.log().is_empty());
    let (packet, queue) = synth.finish_with_model();
    assert!(queue.values.is_empty(), "not all model values consumed");
    assert_eq!(queue.seen.len(), VALUES.len());

    let mut analyze = Hook::analyze(packet.clone(), 256, RecordModel::default());
    calls(&mut analyze);
    let (mirror, record) = analyze.finish_with_model();

    assert_eq!(mirror, packet, "replayed packet differs");
    let got: Vec<i32> = record.ops.iter().map(|op| op.v).collect();
    assert_eq!(got, VALUES);
    assert_eq!(record.ops.len(), VALUES.len());
    assert_eq!(record.ops[0].kind, blr_opus::trace::OpKind::Logp);
    assert_eq!(record.ops[6].kind, blr_opus::trace::OpKind::Laplace);
    assert_eq!(record.ops[7].site, site::OREC_S_CELT_THETA);
}

#[test]
fn log_records_sites_and_aux() {
    let mut synth = Hook::synthesize(vec![0; 128], 128, QueueModel::new(&VALUES));
    calls(&mut synth);
    let (packet, _) = synth.finish_with_model();

    let mut analyze = Hook::analyze(packet, 128, RecordModel::default());
    calls(&mut analyze);
    let log = analyze.log().to_vec();
    let (_, record) = analyze.finish_with_model();
    assert_eq!(log[1].op.nsym, TAB8[3] as u32);
    assert_eq!(log[1].op.aux, TAB8[2] as u32);
    assert_eq!(record.ops[3].nsym, 200);
    assert_eq!(record.ops[6].aux, 16);
    assert!(record.ops[7].stereo);
    assert!(!record.ops[8].stereo);
}
