// SPDX-License-Identifier: GPL-3.0-only

fn check(raw: &[u8], coded: &[u8]) {
    let got = blr_vorbis::comment_codec::encode(raw).expect("encode");
    assert_eq!(got, coded, "encoded stream");
    let back = blr_vorbis::comment_codec::decode(coded, raw.len()).expect("decode");
    assert_eq!(back, raw, "decoded packet");
}

#[test]
fn matches_c_comment_codec() {
    check(
        include_bytes!("fixtures/vorbis_comment_tone48k.bin"),
        include_bytes!("fixtures/vorbis_comment_coded.bin"),
    );
}

#[test]
fn matches_c_comment_codec_with_picture() {
    check(
        include_bytes!("fixtures/vorbis_comment_picture.bin"),
        include_bytes!("fixtures/vorbis_comment_picture_coded.bin"),
    );
}

#[test]
fn matches_c_comment_codec_opaque() {
    check(
        include_bytes!("fixtures/vorbis_comment_opaque.bin"),
        include_bytes!("fixtures/vorbis_comment_opaque_coded.bin"),
    );
}
