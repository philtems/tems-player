// SPDX-License-Identifier: GPL-3.0-only

//! Differential test for the balrogg model layer.
//!
//! `tools/model-vectors.c` drives the real model with a fixed operation list
//! and stores both the operations (`model_ops.txt`) and the resulting range
//! coder bytes (`model_bits.bin`). This test replays the operations through
//! the Rust model.

use blr_opus::celt::context::CeltContext;
use blr_opus::hooks::Model;
use blr_opus::model::frame::{OPage, OcState};
use blr_opus::model::Balrogg;
use blr_opus::trace::{Op, OpKind};

const OPS: &str = include_str!("fixtures/model_ops.txt");
const BITS: &[u8] = include_bytes!("fixtures/model_bits.bin");

fn kind_of(k: i32) -> OpKind {
    match k {
        0 => OpKind::Icdf,
        1 => OpKind::Icdf16,
        2 => OpKind::Logp,
        3 => OpKind::Bits,
        4 => OpKind::Uint,
        5 => OpKind::Laplace,
        6 => OpKind::Theta,
        _ => panic!("bad kind {k}"),
    }
}

fn stream_hash(m: &Balrogg) -> (usize, u64) {
    let got = m.stream_so_far();
    let mut h = 1469598103934665603u64;
    for &b in got {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    (got.len(), h)
}

fn check_stream(m: &mut Balrogg, lines: &[&str], i: &mut usize) {
    let mut cs = OcState::default();
    while *i < lines.len() && matches!(lines[*i].as_bytes()[0], b'G' | b'B' | b'H' | b'X') {
        let f: Vec<u64> = lines[*i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        let tag = lines[*i].as_bytes()[0];
        *i += 1;
        match tag {
            b'G' => {
                let mut p = OPage {
                    htype: f[0] as i32,
                    nsegs: f[1] as i32,
                    seqno: f[2] as u32,
                    granule: f[3],
                };
                m.page(&mut cs, &mut p);
            }
            b'B' => {
                let n = f[0] as usize;
                let mut n2 = n as i32;
                let mut b: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
                m.blob(&mut b, &mut n2);
            }
            b'X' => {
                let mut v = 3u32;
                m.count(0x2300_0000u64 << 32, &mut v);
                v = 3;
                m.count(0x2300_0000u64 << 32 | 0x100, &mut v);
                v = 0x12345678;
                m.oc_u32(&mut v);
            }
            b'H' => {
                let mut nhdr = f[0] as i32;
                let mut len = f[1] as i32;
                let mut pkt: Vec<u8> = f[2..2 + len as usize].iter().map(|&x| x as u8).collect();
                m.packet_hdr(&mut cs, &mut nhdr, &mut pkt, &mut len);
                m.packet_trailer(&mut pkt[nhdr as usize + 5..]);
            }
            _ => panic!("bad stream tag {tag}"),
        }
        let sl: Vec<&str> = lines[*i].split_whitespace().skip(1).collect();
        *i += 1;
        let want_len: usize = sl[0].parse().unwrap();
        let want_hash: u64 = sl[1].parse().unwrap();
        let (got_len, got_hash) = stream_hash(m);
        assert_eq!(got_len, want_len, "stream length tag {tag}");
        assert_eq!(got_hash, want_hash, "stream hash tag {tag}");
    }
}

#[test]
fn matches_c_model_bits() {
    let lines: Vec<&str> = OPS.lines().collect();
    let mut m = Balrogg::new(245, false, Vec::new()).expect("config 245");
    m.set_length(1 << 20);
    let mut i = 0usize;
    while i < lines.len() && lines[i].starts_with("C ") {
        let c: Vec<i64> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        i += 1;
        let ctx = CeltContext {
            band: c[0] as i32,
            band1: c[1] as i32,
            ch: c[2] as i32,
            intra: c[3] as i32,
            lm: c[4] as i32,
            b_lm: c[5] as i32,
            pvq_n: c[6] as i32,
            pvq_k: c[7] as i32,
            ftb: c[8] as i32,
            pvqoff: c[9] as i32,
            pvqrole: c[10] as i32,
            frame: c[11] as i32,
            cframe: c[12] as i32,
            spread: c[13] as i32,
            trans: c[14] as i32,
            flen: c[15] as i32,
            c: c[16] as i32,
            bstart: c[17] as i32,
            bend: c[18] as i32,
            ..Default::default()
        };
        let thst = c[19] as i32;
        m.set_context(&ctx);

        let o: Vec<i64> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        i += 1;
        let kind = kind_of(o[0] as i32);
        let mut op = Op::new(kind, o[1] as i32);
        op.v = o[2] as i32;
        op.ftb = o[3] as u32;
        op.nsym = o[4] as u32;
        op.aux = o[5] as u32;
        op.stereo = thst != 0;
        let tab = lines[i];
        i += 1;
        match kind {
            OpKind::Icdf => {
                let t: Vec<u8> = tab
                    .split_whitespace()
                    .skip(1)
                    .map(|x| x.parse().unwrap())
                    .collect();
                m.icdf_table(&mut op, &t);
            }
            OpKind::Icdf16 => {
                let t: Vec<u16> = tab
                    .split_whitespace()
                    .skip(1)
                    .map(|x| x.parse().unwrap())
                    .collect();
                m.icdf16_table(&mut op, &t);
            }
            OpKind::Logp => {
                m.logp(&mut op);
            }
            OpKind::Bits => {
                m.bits(&mut op);
            }
            OpKind::Uint => {
                m.uint(&mut op);
            }
            OpKind::Laplace => {
                m.laplace(&mut op);
            }
            OpKind::Theta => {
                m.angle(&mut op);
            }
        }
        let sl = lines[i].split_whitespace().skip(1).collect::<Vec<_>>();
        let want_len: usize = sl[0].parse().unwrap();
        let want_hash: u64 = sl[1].parse().unwrap();
        i += 1;
        let got = m.stream_so_far();
        let mut h = 1469598103934665603u64;
        for &b in got {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        assert_eq!(got.len(), want_len, "op {i} stream length");
        assert_eq!(
            h, want_hash,
            "op {i} stream hash (kind={kind:?} site={} v={} ftb={} nsym={} aux={})",
            op.site, op.v, op.ftb, op.nsym, op.aux
        );
    }
    while i < lines.len() && lines[i].starts_with("F ") {
        let f: Vec<usize> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        let n = f[0];
        let orig: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
        let mir: Vec<u8> = f[1 + n..1 + 2 * n].iter().map(|&x| x as u8).collect();
        i += 1;
        let mut buf = orig.clone();
        m.frame_patch(&mut buf, Some(&mir));
        let sl: Vec<&str> = lines[i].split_whitespace().skip(1).collect();
        let want_len: usize = sl[0].parse().unwrap();
        let want_hash: u64 = sl[1].parse().unwrap();
        i += 1;
        let got = m.stream_so_far();
        let mut h = 1469598103934665603u64;
        for &b in got {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        assert_eq!(got.len(), want_len, "frame stream length");
        assert_eq!(h, want_hash, "frame stream hash");
    }
    check_stream(&mut m, &lines, &mut i);
    while i < lines.len() && lines[i].starts_with("M ") {
        let f: Vec<usize> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        let n = f[0];
        let data: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
        i += 1;
        let _ = m.comment_packet(&data, n, 3);
        let sl: Vec<&str> = lines[i].split_whitespace().skip(1).collect();
        let want_len: usize = sl[0].parse().unwrap();
        let want_hash: u64 = sl[1].parse().unwrap();
        i += 1;
        let stream = m.stream_so_far();
        let mut h = 1469598103934665603u64;
        for &b in stream {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        assert_eq!(stream.len(), want_len, "comment stream length");
        assert_eq!(h, want_hash, "comment stream hash");
    }
    let got = m.finish_stream();
    assert_eq!(got, BITS, "model bitstream");
}

#[test]
fn decodes_c_model_bits() {
    let lines: Vec<&str> = OPS.lines().collect();
    let mut m = Balrogg::new(245, true, BITS.to_vec()).expect("config 245");
    m.set_length(1 << 20);
    let mut i = 0usize;
    while i < lines.len() && lines[i].starts_with("C ") {
        let c: Vec<i64> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        i += 1;
        let ctx = CeltContext {
            band: c[0] as i32,
            band1: c[1] as i32,
            ch: c[2] as i32,
            intra: c[3] as i32,
            lm: c[4] as i32,
            b_lm: c[5] as i32,
            pvq_n: c[6] as i32,
            pvq_k: c[7] as i32,
            ftb: c[8] as i32,
            pvqoff: c[9] as i32,
            pvqrole: c[10] as i32,
            frame: c[11] as i32,
            cframe: c[12] as i32,
            spread: c[13] as i32,
            trans: c[14] as i32,
            flen: c[15] as i32,
            c: c[16] as i32,
            bstart: c[17] as i32,
            bend: c[18] as i32,
            ..Default::default()
        };
        let thst = c[19] as i32;
        m.set_context(&ctx);

        let o: Vec<i64> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        i += 1;
        let want = o[2] as i32;
        let kind = kind_of(o[0] as i32);
        let mut op = Op::new(kind, o[1] as i32);
        op.v = want;
        op.ftb = o[3] as u32;
        op.nsym = o[4] as u32;
        op.aux = o[5] as u32;
        op.stereo = thst != 0;
        let tab = lines[i];
        i += 1;
        let got = match kind {
            OpKind::Icdf => {
                let t: Vec<u8> = tab
                    .split_whitespace()
                    .skip(1)
                    .map(|x| x.parse().unwrap())
                    .collect();
                m.icdf_table(&mut op, &t)
            }
            OpKind::Icdf16 => {
                let t: Vec<u16> = tab
                    .split_whitespace()
                    .skip(1)
                    .map(|x| x.parse().unwrap())
                    .collect();
                m.icdf16_table(&mut op, &t)
            }
            OpKind::Logp => m.logp(&mut op),
            OpKind::Bits => m.bits(&mut op),
            OpKind::Uint => m.uint(&mut op),
            OpKind::Laplace => m.laplace(&mut op),
            OpKind::Theta => m.angle(&mut op),
        };
        assert_eq!(got, want, "op {i} decoded value");
        i += 1; // S line
    }
    while i < lines.len() && lines[i].starts_with("F ") {
        let f: Vec<usize> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        let n = f[0];
        let orig: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
        let mir: Vec<u8> = f[1 + n..1 + 2 * n].iter().map(|&x| x as u8).collect();
        i += 1;
        let mut out = mir.clone();
        m.frame_patch(&mut out, None);
        assert_eq!(out, orig, "frame decode");
        i += 1; // S line
    }
    // Stream model decode.
    let mut cs = OcState::default();
    while i < lines.len() && matches!(lines[i].as_bytes()[0], b'G' | b'B' | b'H' | b'X') {
        let tag = lines[i].as_bytes()[0];
        let f: Vec<u64> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        i += 1;
        match tag {
            b'G' => {
                let mut p = OPage {
                    htype: f[0] as i32,
                    nsegs: f[1] as i32,
                    seqno: f[2] as u32,
                    granule: f[3],
                };
                m.page(&mut cs, &mut p);
                assert_eq!(p.htype, f[0] as i32);
                assert_eq!(p.nsegs, f[1] as i32);
                assert_eq!(p.seqno, f[2] as u32);
                assert_eq!(p.granule, f[3]);
            }
            b'B' => {
                let n = f[0] as usize;
                let mut n2 = n as i32;
                let mut b: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
                let want = b.clone();
                m.blob(&mut b, &mut n2);
                assert_eq!(n2 as usize, n);
                assert_eq!(b, want);
            }
            b'H' => {
                let mut nhdr = f[0] as i32;
                let mut len = f[1] as i32;
                let mut pkt: Vec<u8> = f[2..2 + len as usize].iter().map(|&x| x as u8).collect();
                let want = pkt.clone();
                m.packet_hdr(&mut cs, &mut nhdr, &mut pkt, &mut len);
                m.packet_trailer(&mut pkt[nhdr as usize + 5..]);
                assert_eq!(pkt, want);
            }
            b'X' => {
                let mut v = 0u32;
                m.count(0x2300_0000u64 << 32, &mut v);
                assert_eq!(v, 3);
                v = 0;
                m.count((0x2300_0000u64 << 32) | 0x100, &mut v);
                assert_eq!(v, 3);
                v = 0;
                m.oc_u32(&mut v);
                assert_eq!(v, 0x12345678);
            }
            _ => unreachable!(),
        }
        i += 1; // S line
    }
    while i < lines.len() && lines[i].starts_with("M ") {
        let f: Vec<usize> = lines[i]
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().unwrap())
            .collect();
        let n = f[0];
        let want: Vec<u8> = f[1..1 + n].iter().map(|&x| x as u8).collect();
        i += 1;
        let got = m.comment_packet(&[], n, 3);
        assert_eq!(got, want, "comment decode");
        i += 1; // S line
    }
}
