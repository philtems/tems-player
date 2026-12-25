// SPDX-License-Identifier: GPL-3.0-only

//! End-to-end `.blr` expansion against a C-generated archive.

use blr_opus::opus::unpack::unpack;

const ARCHIVE: &[u8] = include_bytes!("fixtures/silk_l1.blr");
const ORIGINAL: &[u8] = include_bytes!("../../../tests/data/silk_speech_12k.opus");

#[test]
fn expands_c_archive() {
    let got = unpack(ARCHIVE).expect("unpack");
    assert_eq!(got, ORIGINAL);
}

#[test]
fn repacks_c_archive() {
    let got = blr_opus::opus::pack::pack(ORIGINAL, 245).expect("pack");
    assert_eq!(got, ARCHIVE);
}
