// SPDX-License-Identifier: GPL-3.0-only

//! `.z` pack/unpack round trips and oracle-stream compatibility.

use blr_mp3::z::coef::{MP3Z_LEVEL0, MP3Z_LEVEL4, MP3Z_LEVEL5, MP3Z_LEVEL6, MP3Z_LEVEL7};
use blr_mp3::z::zcodec::{pack, unpack};
use blr_mp3::z::zreader::FrameReader;

fn count_frames(data: &[u8]) -> usize {
    let mut r = FrameReader::new(data);
    let mut n = 0;
    loop {
        let v = r.read_frame();
        if v == 1 {
            break;
        }
        if v == 0 {
            n += 1;
        }
    }
    n
}

fn round_trip(name: &str, data: &[u8]) {
    let z = pack(data, MP3Z_LEVEL5).expect("pack");
    let out = unpack(&z, MP3Z_LEVEL5).expect("unpack");
    assert_eq!(out.len(), data.len(), "{name} length");
    assert_eq!(count_frames(&out), count_frames(data), "{name} frames");
    assert_eq!(out, data, "{name} bytes");
}

#[test]
fn pack_unpack_frames() {
    round_trip(
        "lsf22_mono",
        include_bytes!("../../../tests/data/lsf22_mono.mp3"),
    );
    round_trip(
        "crc_lr48k",
        include_bytes!("../../../tests/data/crc_lr48k.mp3"),
    );
    round_trip(
        "cbr128_tags",
        include_bytes!("../../../tests/data/cbr128_tags.mp3"),
    );
}

#[test]
fn pack_unpack_single() {
    let data = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    let z = pack(data, MP3Z_LEVEL5).expect("pack");
    let out = unpack(&z, MP3Z_LEVEL5).expect("unpack");
    assert_eq!(out, data);
}

#[test]
fn pack_round_trips_all_bundled_mp3s() {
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
            "m25_8k",
            &include_bytes!("../../../tests/data/m25_8k.mp3")[..],
        ),
        (
            "nores_32k",
            &include_bytes!("../../../tests/data/nores_32k.mp3")[..],
        ),
        (
            "short_2fr_id3v1",
            &include_bytes!("../../../tests/data/short_2fr_id3v1.mp3")[..],
        ),
        (
            "short_4fr_lsf",
            &include_bytes!("../../../tests/data/short_4fr_lsf.mp3")[..],
        ),
        (
            "short_m25_ape",
            &include_bytes!("../../../tests/data/short_m25_ape.mp3")[..],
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
fn pack_matches_oracle_streams() {
    let data = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    for (name, opt, oracle) in [
        (
            "level0",
            MP3Z_LEVEL0,
            &include_bytes!("../tests/fixtures/zcodec_lsf22_level0.z")[..],
        ),
        (
            "level4",
            MP3Z_LEVEL4,
            &include_bytes!("../tests/fixtures/zcodec_lsf22_level4.z")[..],
        ),
        (
            "level5",
            MP3Z_LEVEL5,
            &include_bytes!("../tests/fixtures/zcodec_lsf22_level5.z")[..],
        ),
        (
            "level6",
            MP3Z_LEVEL6,
            &include_bytes!("../tests/fixtures/zcodec_lsf22_level6.z")[..],
        ),
        (
            "level7",
            MP3Z_LEVEL7,
            &include_bytes!("../tests/fixtures/zcodec_lsf22_level7.z")[..],
        ),
    ] {
        let z = pack(data, opt).expect("pack");
        assert_eq!(z, oracle, "{name} stream");
        let out = unpack(oracle, opt).expect("unpack");
        assert_eq!(out, data, "{name} decode");
    }
}
