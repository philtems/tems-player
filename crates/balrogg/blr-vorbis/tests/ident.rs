// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::ogg;
use blr_vorbis::setup::{encode_ident, parse_ident};

#[test]
fn parses_a_real_ident_header() {
    let data = include_bytes!("../../../tests/data/tone48k.ogg");
    let page = ogg::parse(data).expect("first Ogg page");
    let first = page.packets[0];
    let packet = &data[page.body_at..page.body_at + first];
    let info = parse_ident(packet).expect("ident");
    assert_eq!(info.channels, 1);
    assert_eq!(info.rate, 48_000);
    assert_eq!(info.bitrate_nominal, 96_000);
    assert_eq!(info.block0, 256);
    assert_eq!(info.block1, 2048);
    assert_eq!(encode_ident(info), packet);
}
