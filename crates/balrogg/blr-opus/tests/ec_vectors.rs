// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact comparison against the libopus entropy coder used by balrogg
//! 1.7 (`src/opus/parse/entdec.c` and `entenc.c`).
//!
//! `tests/fixtures/ec_vectors.txt` is produced by `tools/ec-vectors.c`, which
//! links the real C sources. Each vector records `storage`, the front bytes
//! and the raw-bit tail; the middle is zero padding.

use blr_opus::ec::EcCtx;
use std::collections::HashMap;

const VECTORS: &str = include_str!("fixtures/ec_vectors.txt");

const TAB8: [u8; 9] = [224, 192, 160, 128, 96, 64, 32, 0, 0];
const TAB16: [u16; 9] = [28672, 24576, 20480, 16384, 12288, 8192, 4096, 0, 0];

struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 >> 8
    }
}

#[derive(Debug)]
struct Vector {
    storage: u32,
    offs: u32,
    end: u32,
    front: Vec<u8>,
    endhex: Vec<u8>,
    full: Vec<u8>,
}

fn hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "odd hex length");
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn parse_vectors() -> HashMap<String, Vector> {
    let mut out = HashMap::new();
    for line in VECTORS.lines() {
        let line = line.trim();
        if line.is_empty() || !line.contains("storage=") {
            continue;
        }
        let mut it = line.split_whitespace();
        let name = it.next().unwrap().to_string();
        let mut storage = None;
        let mut offs = None;
        let mut end = None;
        let mut front = Vec::new();
        let mut endhex = Vec::new();
        let mut full = Vec::new();
        for field in it {
            if let Some(v) = field.strip_prefix("storage=") {
                storage = Some(v.parse().unwrap());
            } else if let Some(v) = field.strip_prefix("offs=") {
                offs = Some(v.parse().unwrap());
            } else if let Some(v) = field.strip_prefix("end=") {
                end = Some(v.parse().unwrap());
            } else if let Some(v) = field.strip_prefix("front=") {
                front = hex(v);
            } else if let Some(v) = field.strip_prefix("endhex=") {
                endhex = hex(v);
            } else if let Some(v) = field.strip_prefix("full=") {
                full = hex(v);
            }
        }
        out.insert(
            name,
            Vector {
                storage: storage.unwrap(),
                offs: offs.unwrap(),
                end: end.unwrap(),
                front,
                endhex,
                full,
            },
        );
    }
    out
}

fn rebuild(v: &Vector) -> Vec<u8> {
    assert_eq!(v.full.len(), v.storage as usize, "full buffer length");
    v.full.clone()
}

fn check_encoded(v: &Vector, e: &EcCtx) {
    assert_eq!(e.storage, v.storage, "storage");
    assert_eq!(e.offs, v.offs, "front length");
    assert_eq!(e.end_offs, v.end, "raw-bit length");
    assert_eq!(&e.buf[..e.offs as usize], &v.front[..], "front bytes");
    assert_eq!(
        &e.buf[(e.storage - e.end_offs) as usize..e.storage as usize],
        &v.endhex[..],
        "raw-bit bytes"
    );
    assert_eq!(e.buf, v.full, "full buffer");
}

fn basic_encode() -> EcCtx {
    let mut e = EcCtx::new_encoder(vec![0; 4096], 4096);
    let mut lcg = Lcg(0x1234_5678);
    for _ in 0..300 {
        let logp = 1 + lcg.next() % 10;
        e.enc_bit_logp(lcg.next() & 1 != 0, logp);
        let s = (lcg.next() % 8) as i32;
        e.enc_icdf(s, &TAB8, 8);
        let s = (lcg.next() % 8) as i32;
        e.enc_icdf16(s, &TAB16, 15);
        e.enc_uint(lcg.next() % 7, 7);
        e.enc_uint(lcg.next() % 200, 200);
        let ftb = 2 + lcg.next() % 8;
        let u = lcg.next() % ((1u32 << ftb) - 1);
        e.encode(u, u + 1, 1 << ftb);
    }
    e.enc_done();
    e
}

fn basic_decode(buf: Vec<u8>) -> EcCtx {
    let mut d = EcCtx::new_decoder(buf, 4096);
    let mut lcg = Lcg(0x1234_5678);
    for i in 0..300 {
        let logp = 1 + lcg.next() % 10;
        let bit = lcg.next() & 1 != 0;
        assert_eq!(d.dec_bit_logp(logp), bit, "bit {i}");
        let s = (lcg.next() % 8) as i32;
        assert_eq!(d.dec_icdf(&TAB8, 8), s, "icdf {i}");
        let s = (lcg.next() % 8) as i32;
        assert_eq!(d.dec_icdf16(&TAB16, 15), s, "icdf16 {i}");
        let u = lcg.next() % 7;
        assert_eq!(d.dec_uint(7), u, "uint7 {i}");
        let u = lcg.next() % 200;
        assert_eq!(d.dec_uint(200), u, "uint200 {i}");
        let ftb = 2 + lcg.next() % 8;
        let u = lcg.next() % ((1u32 << ftb) - 1);
        assert_eq!(d.decode_bin(ftb), u, "bin {i}");
        d.dec_update(u, u + 1, 1 << ftb);
    }
    assert_eq!(d.error, 0, "decoder error");
    d
}

#[test]
fn basic_vector() {
    let vectors = parse_vectors();
    let v = vectors.get("basic").expect("basic vector");
    let e = basic_encode();
    check_encoded(v, &e);
    let d = basic_decode(rebuild(v));
    assert_eq!(d.error, 0);
}

#[test]
fn uint_vector() {
    let vectors = parse_vectors();
    let v = vectors.get("uint").expect("uint vector");
    let mut e = EcCtx::new_encoder(vec![0; 4096], 4096);
    let mut lcg = Lcg(0xCAFE_BABE);
    for _ in 0..200 {
        e.enc_uint(lcg.next() % 1_000_000, 1_000_000);
    }
    e.enc_done();
    check_encoded(v, &e);

    let mut d = EcCtx::new_decoder(rebuild(v), 4096);
    let mut lcg = Lcg(0xCAFE_BABE);
    for _ in 0..200 {
        assert_eq!(d.dec_uint(1_000_000), lcg.next() % 1_000_000);
    }
    assert_eq!(d.error, 0);
}

#[test]
fn bits_vector() {
    let vectors = parse_vectors();
    let v = vectors.get("bits").expect("bits vector");
    let mut e = EcCtx::new_encoder(vec![0; 4096], 4096);
    let mut lcg = Lcg(0xA5A5_A5A5);
    for _ in 0..200 {
        let bits = 1 + lcg.next() % 16;
        let value = lcg.next() & ((1u32 << bits) - 1);
        e.enc_bits(value, bits);
    }
    e.enc_done();
    check_encoded(v, &e);

    let mut d = EcCtx::new_decoder(rebuild(v), 4096);
    let mut lcg = Lcg(0xA5A5_A5A5);
    for _ in 0..200 {
        let bits = 1 + lcg.next() % 16;
        let value = lcg.next() & ((1u32 << bits) - 1);
        assert_eq!(d.dec_bits(bits), value);
    }
    assert_eq!(d.error, 0);
}

#[test]
fn tell_matches_c() {
    let vectors = parse_vectors();
    let v = vectors.get("basic").unwrap();
    let d = basic_decode(rebuild(v));
    // Values printed by tools/ec-vectors.c for the same stream.
    assert_eq!(d.tell(), 7369);
    assert_eq!(d.tell_frac(), 58950);
}
