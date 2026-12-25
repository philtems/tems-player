// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::comment::{encode, parse};

#[test]
fn parses_and_reencodes_a_real_comment_header() {
    let packet = include_bytes!("fixtures/vorbis_comment_tone48k.bin");
    let c = parse(packet).expect("comment");
    assert!(!c.vendor.is_empty());
    assert_eq!(encode(&c), packet);
}
