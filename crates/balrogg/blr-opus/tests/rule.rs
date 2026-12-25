// SPDX-License-Identifier: GPL-3.0-only

//! Byte-level checks for the RULE/tuning configuration against C archives.

use blr_opus::opus::pack::pack;
use blr_opus::opus::unpack::unpack;

const CASES: &[(&[u8], &[u8])] = &[
    (
        include_bytes!("fixtures/celt_c301.blr"),
        include_bytes!("../../../tests/data/celt_st_128k.opus"),
    ),
    (
        include_bytes!("fixtures/hyb_c301.blr"),
        include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
    ),
    (
        include_bytes!("fixtures/silk_mono_c301.blr"),
        include_bytes!("../../../tests/data/silk_mono_16k.opus"),
    ),
];

#[test]
fn config_301_rule() {
    for (archive, original) in CASES {
        let mut a = archive.to_vec();
        a[18..22].copy_from_slice(&blr_core::crc32c::crc32c(0, original).to_le_bytes());
        assert_eq!(unpack(&a).expect("unpack"), *original);
        let got = pack(original, 301).expect("pack");
        assert_eq!(got.len(), archive.len());
        assert_eq!(&got[..18], &archive[..18]);
        assert_eq!(&got[22..], &archive[22..]);
    }
}
