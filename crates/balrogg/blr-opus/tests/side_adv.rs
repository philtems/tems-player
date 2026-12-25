// SPDX-License-Identifier: GPL-3.0-only

//! Byte-level checks for the advanced side-context configurations.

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

macro_rules! cases {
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
fn config_307() {
    check(307, cases!("307"));
}
#[test]
fn config_315() {
    check(315, cases!("315"));
}
#[test]
fn config_328() {
    check(328, cases!("328"));
}
#[test]
fn config_330() {
    check(330, cases!("330"));
}
#[test]
fn config_332() {
    check(332, cases!("332"));
}
#[test]
fn config_333() {
    check(333, cases!("333"));
}

#[test]
fn config_312() {
    check(312, cases!("312"));
}
#[test]
fn config_313() {
    check(313, cases!("313"));
}
#[test]
fn config_314() {
    check(314, cases!("314"));
}
#[test]
fn config_336() {
    check(336, cases!("336"));
}
#[test]
fn config_339() {
    check(339, cases!("339"));
}

#[test]
fn config_322() {
    check(322, cases!("322"));
}

#[test]
fn config_335() {
    check(335, cases!("335"));
}
