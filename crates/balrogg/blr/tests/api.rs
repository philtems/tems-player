// SPDX-License-Identifier: GPL-3.0-only

use blr::{Codec, Error};

#[test]
fn version_is_release() {
    assert_eq!(blr::VERSION, "2026.1.0");
}

#[test]
fn opus_roundtrip() {
    let input = include_bytes!("../../../tests/data/silk_mono_16k.opus");
    let archive = blr::pack(input, Codec::Opus).expect("pack Opus");
    let restored = blr::unpack(&archive).expect("unpack Opus");
    assert_eq!(restored, input);
}

#[test]
fn mp3_roundtrip() {
    for data in [
        &include_bytes!("../../../tests/data/lsf22_mono.mp3")[..],
        &include_bytes!("../../../tests/data/free_32k.mp3")[..],
        &include_bytes!("../../../tests/data/cbr128_tags.mp3")[..],
    ] {
        let archive = blr::pack(data, Codec::Mp3).expect("pack MP3");
        let restored = blr::unpack(&archive).expect("unpack MP3");
        assert_eq!(restored, data);
    }
}

#[test]
fn mp3_matches_oracle_archive() {
    let input = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    let oracle = include_bytes!("fixtures/mp3_lsf22_level0.blr");
    assert_eq!(blr::pack(input, Codec::Mp3).expect("pack MP3"), &oracle[..]);
    assert_eq!(
        blr::pack_mp3(input, blr::DEFAULT_MP3_OPT).expect("pack_mp3"),
        &oracle[..]
    );
    assert_eq!(blr::unpack(oracle).expect("unpack MP3"), &input[..]);
}

#[test]
fn mp3_walk_roundtrip() {
    use blr_mp3::walk::WalkEngine;
    for data in [
        &include_bytes!("../../../tests/data/lsf22_mono.mp3")[..],
        &include_bytes!("../../../tests/data/cbr128_tags.mp3")[..],
        &include_bytes!("../../../tests/data/free_32k.mp3")[..],
    ] {
        for engine in [WalkEngine::Direct, WalkEngine::Sym0, WalkEngine::Sym1] {
            let archive = blr::pack_mp3_walk(data, engine).expect("pack walker MP3");
            assert_eq!(blr::unpack(&archive).expect("unpack walker MP3"), data);
        }
    }
}

#[test]
fn mp3_walk_matches_oracle_archives() {
    use blr_mp3::walk::WalkEngine;
    let input = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    for (engine, oracle) in [
        (
            WalkEngine::Direct,
            &include_bytes!("fixtures/mp3_lsf22_direct.blr")[..],
        ),
        (
            WalkEngine::Sym0,
            &include_bytes!("fixtures/mp3_lsf22_sym0.blr")[..],
        ),
        (
            WalkEngine::Sym1,
            &include_bytes!("fixtures/mp3_lsf22_sym1.blr")[..],
        ),
    ] {
        assert_eq!(blr::pack_mp3_walk(input, engine).expect("pack"), oracle);
        assert_eq!(blr::unpack(oracle).expect("unpack"), &input[..]);
    }
}

#[test]
fn mp3_levels_match_oracle_archives() {
    let input = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    for (level, oracle) in [
        (1u8, &include_bytes!("fixtures/mp3_lsf22_sym0.blr")[..]),
        (2, &include_bytes!("fixtures/mp3_lsf22_level2.blr")[..]),
        (3, &include_bytes!("fixtures/mp3_lsf22_level3.blr")[..]),
        (4, &include_bytes!("fixtures/mp3_lsf22_level4.blr")[..]),
        (14, &include_bytes!("fixtures/mp3_lsf22_level14.blr")[..]),
        (17, &include_bytes!("fixtures/mp3_lsf22_level17.blr")[..]),
    ] {
        let archive = blr::pack_mp3_level(input, level).expect("pack level");
        assert_eq!(archive, oracle, "level {level}");
        assert_eq!(blr::unpack(oracle).expect("unpack level"), &input[..]);
    }
}

#[test]
fn mp3_store_engine_roundtrip() {
    let mut input = vec![0u8; 1024];
    let mut x = 0x1234_5678u32;
    for b in &mut input {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    let archive = blr::pack_mp3(&input, blr::DEFAULT_MP3_OPT).expect("pack_mp3");
    assert_eq!(archive[9], blr_core::mp3::ENGINE_STORE);
    assert_eq!(blr::unpack(&archive).expect("unpack stored MP3"), input);
}

#[test]
fn mp3_rejects_bad_crc() {
    let mut archive = include_bytes!("fixtures/mp3_lsf22_level0.blr").to_vec();
    archive[22] ^= 0xFF;
    assert_eq!(
        blr::unpack(&archive),
        Err(Error::Malformed("MP3 decoded CRC mismatch"))
    );
}

#[test]
fn vorbis_roundtrip() {
    for data in [
        &include_bytes!("../../../tests/data/tone48k.ogg")[..],
        &include_bytes!("../../../tests/data/short.ogg")[..],
        &include_bytes!("../../../tests/data/noise_pink.ogg")[..],
        &include_bytes!("../../../tests/data/surround51.ogg")[..],
    ] {
        let archive = blr::pack(data, Codec::Vorbis).expect("pack Vorbis");
        let restored = blr::unpack(&archive).expect("unpack Vorbis");
        assert_eq!(restored, data);
    }
}

#[test]
fn vorbis_matches_oracle_archive() {
    let input = include_bytes!("../../../tests/data/tone48k.ogg");
    let oracle = include_bytes!("../../blr-vorbis/tests/fixtures/archives/tone48k.bin");
    assert_eq!(
        blr::pack(input, Codec::Vorbis).expect("pack Vorbis"),
        &oracle[..]
    );
    assert_eq!(
        blr::pack_vorbis(input, blr::DEFAULT_VORBIS_CONFIG).expect("pack_vorbis"),
        &oracle[..]
    );
    assert_eq!(blr::unpack(oracle).expect("unpack Vorbis"), &input[..]);
}

#[test]
fn mp3_tagged_matches_oracle_archive() {
    let input = include_bytes!("../../../tests/data/cbr128_tags.mp3");
    let oracle = include_bytes!("fixtures/mp3_cbr128_tags_level0.blr");
    assert_eq!(
        blr::pack(input, Codec::Mp3).expect("pack tagged MP3"),
        &oracle[..]
    );
    assert_eq!(
        blr::pack_mp3(input, blr::DEFAULT_MP3_OPT).expect("pack_mp3 tagged"),
        &oracle[..]
    );
    assert_eq!(
        blr::pack_mp3_level(input, 8).expect("pack_mp3_level tagged"),
        &oracle[..]
    );
    assert_eq!(blr::unpack(oracle).expect("unpack tagged MP3"), &input[..]);
}
