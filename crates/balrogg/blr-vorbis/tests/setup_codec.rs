// SPDX-License-Identifier: GPL-3.0-only

fn check(setup: &[u8], coded: &[u8], ch: u32) {
    let got = blr_vorbis::setup_codec::encode_setup(setup, ch).expect("encode");
    assert_eq!(got, coded);
    let back = blr_vorbis::setup_codec::decode_setup(coded, setup.len(), ch).expect("decode");
    assert_eq!(back, setup);
}

#[test]
fn encodes_dictionary_setup_like_c() {
    check(
        include_bytes!("fixtures/vorbis_setup_tone48k.bin"),
        include_bytes!("fixtures/vorbis_setup_tone48k_coded.bin"),
        1,
    );
}

#[test]
fn encodes_flooralt_setup_like_c() {
    check(
        include_bytes!("fixtures/vorbis_setup_flooralt.bin"),
        include_bytes!("fixtures/vorbis_setup_flooralt_coded.bin"),
        1,
    );
}

#[test]
fn encodes_floorhi_setup_like_c() {
    check(
        include_bytes!("fixtures/vorbis_setup_floorhi.bin"),
        include_bytes!("fixtures/vorbis_setup_floorhi_coded.bin"),
        1,
    );
}

#[test]
fn encodes_stereo_setup_like_c() {
    check(
        include_bytes!("fixtures/vorbis_setup_short.bin"),
        include_bytes!("fixtures/vorbis_setup_short_coded.bin"),
        2,
    );
}

fn check_ident(packet: &[u8], coded: &[u8]) {
    let got = blr_vorbis::setup_codec::encode_ident(packet).expect("encode ident");
    assert_eq!(got, coded);
    let back = blr_vorbis::setup_codec::decode_ident(coded, packet.len()).expect("decode ident");
    assert_eq!(back, packet);
}

#[test]
fn ident_round_trips_like_c() {
    check_ident(
        include_bytes!("fixtures/vorbis_ident_tone48k.bin"),
        include_bytes!("fixtures/vorbis_ident_tone48k_coded.bin"),
    );
    check_ident(
        include_bytes!("fixtures/vorbis_ident_flooralt.bin"),
        include_bytes!("fixtures/vorbis_ident_flooralt_coded.bin"),
    );
    check_ident(
        include_bytes!("fixtures/vorbis_ident_floorhi.bin"),
        include_bytes!("fixtures/vorbis_ident_floorhi_coded.bin"),
    );
    check_ident(
        include_bytes!("fixtures/vorbis_ident_short.bin"),
        include_bytes!("fixtures/vorbis_ident_short_coded.bin"),
    );
}
