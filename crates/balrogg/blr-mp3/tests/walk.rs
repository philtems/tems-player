// SPDX-License-Identifier: GPL-3.0-only

//! Walker-engine round trips and oracle payloads.

use blr_mp3::walk::{pack, unpack, WalkEngine};

fn round_trip(name: &str, data: &[u8]) {
    for engine in [WalkEngine::Direct, WalkEngine::Sym0, WalkEngine::Sym1] {
        let payload = pack(data, engine).unwrap_or_else(|| panic!("{name} {engine:?} pack"));
        let out = unpack(&payload, data.len(), engine)
            .unwrap_or_else(|| panic!("{name} {engine:?} unpack"));
        assert_eq!(out, data, "{name} {engine:?} bytes");
    }
}

#[test]
fn round_trips_bundled_mp3s() {
    for (name, data) in [
        (
            "lsf22_mono",
            &include_bytes!("../../../tests/data/lsf22_mono.mp3")[..],
        ),
        (
            "crc_lr48k",
            &include_bytes!("../../../tests/data/crc_lr48k.mp3")[..],
        ),
        (
            "cbr128_tags",
            &include_bytes!("../../../tests/data/cbr128_tags.mp3")[..],
        ),
        (
            "free_32k",
            &include_bytes!("../../../tests/data/free_32k.mp3")[..],
        ),
        (
            "vbr_v4",
            &include_bytes!("../../../tests/data/vbr_v4.mp3")[..],
        ),
    ] {
        round_trip(name, data);
    }
}

#[test]
fn matches_oracle_payloads() {
    let data = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    for (engine, oracle) in [
        (
            WalkEngine::Direct,
            &include_bytes!("../tests/fixtures/walk_lsf22_direct.bin")[..],
        ),
        (
            WalkEngine::Sym0,
            &include_bytes!("../tests/fixtures/walk_lsf22_sym0.bin")[..],
        ),
        (
            WalkEngine::Sym1,
            &include_bytes!("../tests/fixtures/walk_lsf22_sym1.bin")[..],
        ),
    ] {
        let payload = pack(data, engine).expect("pack");
        assert_eq!(payload, oracle, "{engine:?} payload");
        let out = unpack(oracle, data.len(), engine).expect("unpack oracle");
        assert_eq!(out, data, "{engine:?} oracle decode");
    }
}
