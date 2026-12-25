// SPDX-License-Identifier: GPL-3.0-only

//! Byte-level checks for the flat ACM configurations against C archives.

use blr_opus::opus::pack::pack;
use blr_opus::opus::unpack::unpack;

fn check(config: u16, cases: &[(&[u8], &[u8])]) {
    for (archive, original) in cases {
        let mut a = archive.to_vec();
        a[18..22].copy_from_slice(&blr_core::crc32c::crc32c(0, original).to_le_bytes());
        assert_eq!(unpack(&a).expect("unpack"), *original);
        let got = pack(original, config).expect("pack");
        assert_eq!(got.len(), archive.len());
        assert_eq!(&got[..18], &archive[..18]);
        assert_eq!(&got[22..], &archive[22..]);
    }
}

macro_rules! acm_cases {
    ($c:literal) => {
        &[
            (
                include_bytes!(concat!("fixtures/celt_c", $c, ".blr")),
                include_bytes!("../../../tests/data/celt_st_128k.opus"),
            ),
            (
                include_bytes!(concat!("fixtures/hyb_c", $c, ".blr")),
                include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
            ),
            (
                include_bytes!(concat!("fixtures/silk_mono_c", $c, ".blr")),
                include_bytes!("../../../tests/data/silk_mono_16k.opus"),
            ),
        ]
    };
}

#[test]
fn config_342_acm() {
    check(342, acm_cases!("342"));
}

#[test]
fn config_364_acm() {
    check(364, acm_cases!("364"));
}

#[test]
fn config_344_acmt() {
    check(344, acm_cases!("344"));
}

#[test]
fn config_357_acmt() {
    check(357, acm_cases!("357"));
}

#[test]
fn config_358_acmt() {
    check(358, acm_cases!("358"));
}

#[test]
fn config_361_acmt() {
    check(361, acm_cases!("361"));
}

#[test]
fn config_362_acmt() {
    check(362, acm_cases!("362"));
}

#[test]
fn config_348_acmt() {
    check(348, acm_cases!("348"));
}
