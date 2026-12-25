// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact comparison against a vector produced by the C 1.7 range coder.
//!
//! `tools/rc-vectors.c` runs the same sequence of operations as the test
//! below through `src/coder/rc.c`; the resulting stream is committed as
//! `fixtures/rc_vectors.txt`. If the Rust port diverges by a single symbol
//! the encoded bytes (or the decoded decisions) will not match.

use blr_core::rc::{Decoder, Encoder, RC_PINIT};

const VECTORS: &str = include_str!("fixtures/rc_vectors.txt");

struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 >> 8
    }
}

fn parse_vectors() -> (Vec<u8>, bool) {
    let mut len = None;
    let mut hex = String::new();
    let mut decode_ok = None;
    for line in VECTORS.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(v) = line.strip_prefix("len=") {
            len = Some(v.parse::<usize>().unwrap());
        } else if let Some(v) = line.strip_prefix("decode_ok=") {
            decode_ok = Some(v == "1");
        } else {
            hex.push_str(line);
        }
    }
    let len = len.expect("len= line");
    assert_eq!(hex.len(), len * 2, "hex payload length");
    let bytes = (0..len)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    (bytes, decode_ok.expect("decode_ok= line"))
}

fn run_encoder() -> Vec<u8> {
    let mut lcg = Lcg(0x1234_5678);
    let mut p = [RC_PINIT; 3];
    let mut pk = [0u32; 2];
    let mut count = 0u8;
    let mut e = Encoder::new();
    for _ in 0..500 {
        let b = lcg.next() & 1 != 0;
        e.encode_bit(&mut p[0], b);
        let b = lcg.next() & 1 != 0;
        e.encode_bit(&mut p[1], b);
        let b = lcg.next() & 1 != 0;
        e.encode_bit_ad(&mut p[2], &mut count, 255, b);
        let b = lcg.next() & 1 != 0;
        e.encode_bit_packed(&mut pk[0], 255, b);
        let b = lcg.next() & 1 != 0;
        e.encode_bit_packed(&mut pk[1], 120, b);
        e.encode_bits((lcg.next() & 0xFFFF) as u64, 7);
    }
    e.finish()
}

fn run_decoder(bytes: &[u8]) {
    let mut lcg = Lcg(0x1234_5678);
    let mut p = [RC_PINIT; 3];
    let mut pk = [0u32; 2];
    let mut count = 0u8;
    let mut d = Decoder::new(bytes);
    for _ in 0..500 {
        let x = lcg.next() & 1 != 0;
        assert_eq!(d.decode_bit(&mut p[0]), x, "plain bit 0");
        let x = lcg.next() & 1 != 0;
        assert_eq!(d.decode_bit(&mut p[1]), x, "plain bit 1");
        let x = lcg.next() & 1 != 0;
        assert_eq!(d.decode_bit_ad(&mut p[2], &mut count, 255), x, "ad bit");
        let x = lcg.next() & 1 != 0;
        assert_eq!(d.decode_bit_packed(&mut pk[0], 255), x, "packed 0");
        let x = lcg.next() & 1 != 0;
        assert_eq!(d.decode_bit_packed(&mut pk[1], 120), x, "packed 1");
        let x = (lcg.next() & 0x7F) as u64;
        assert_eq!(d.decode_bits(7), x, "raw bits");
    }
    assert!(!d.spent(), "decoder read past the C stream");
}

#[test]
fn matches_c_encoder() {
    let (expected, c_decode_ok) = parse_vectors();
    assert!(c_decode_ok, "the C fixture itself did not decode");
    let got = run_encoder();
    assert_eq!(got.len(), expected.len(), "encoded length");
    assert_eq!(got, expected, "encoded bytes differ from balrogg 1.7");
}

#[test]
fn decodes_c_stream() {
    let (expected, _) = parse_vectors();
    run_decoder(&expected);
}

#[test]
fn roundtrips_own_stream() {
    let bytes = run_encoder();
    run_decoder(&bytes);
}
