// SPDX-License-Identifier: GPL-3.0-only

use blr_mp3::Header;

#[test]
fn mpeg1_layer3_128k_stereo() {
    let h = Header::parse(0xFFFB_9064, 0).unwrap();
    assert!(!h.lsf);
    assert!(!h.m25);
    assert!(!h.crc);
    assert_eq!(h.nch, 2);
    assert_eq!(h.fbytes, 417);
    assert_eq!(h.sbytes, 32);
    assert_eq!(h.hbytes, 36);
    assert_eq!(h.rate_class(), 0);
}

#[test]
fn mpeg2_layer3() {
    let h = Header::parse(0xFFF3_9064, 0).unwrap();
    assert!(h.lsf);
    assert!(!h.m25);
    assert_eq!(h.fbytes, 261);
    assert_eq!(h.sbytes, 17);
}

#[test]
fn rejects_reserved_and_invalid_headers() {
    assert!(Header::parse(0, 0).is_none());
    assert!(Header::parse(0xFFFB_9064 & !0x0002_0000, 0).is_none()); // version 1
    assert!(Header::parse(0xFFFB_F064, 0).is_none()); // bitrate 15
}

#[test]
fn sniffs_mp3_fixtures() {
    let cases: &[(&str, &[u8])] = &[
        (
            "cbr128_tags",
            include_bytes!("../../../tests/data/cbr128_tags.mp3"),
        ),
        (
            "crc_lr48k",
            include_bytes!("../../../tests/data/crc_lr48k.mp3"),
        ),
        (
            "free_32k",
            include_bytes!("../../../tests/data/free_32k.mp3"),
        ),
        (
            "lsf22_mono",
            include_bytes!("../../../tests/data/lsf22_mono.mp3"),
        ),
        ("m25_8k", include_bytes!("../../../tests/data/m25_8k.mp3")),
        (
            "nores_32k",
            include_bytes!("../../../tests/data/nores_32k.mp3"),
        ),
        (
            "short_2fr_id3v1",
            include_bytes!("../../../tests/data/short_2fr_id3v1.mp3"),
        ),
        (
            "short_4fr_lsf",
            include_bytes!("../../../tests/data/short_4fr_lsf.mp3"),
        ),
        (
            "short_m25_ape",
            include_bytes!("../../../tests/data/short_m25_ape.mp3"),
        ),
        ("vbr_v4", include_bytes!("../../../tests/data/vbr_v4.mp3")),
    ];
    for &(name, bytes) in cases {
        assert!(blr_mp3::sniff(bytes, true), "{name}");
    }
    assert!(!blr_mp3::sniff(&[], true));
    assert!(!blr_mp3::sniff(&[0u8; 256], true));
}
