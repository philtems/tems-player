// SPDX-License-Identifier: GPL-3.0-only

//! Byte-level checks for the `oz` configurations against C archives.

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

macro_rules! case {
    (celt, $c:literal) => {
        (
            include_bytes!(concat!("fixtures/celt_c", $c, ".blr")),
            include_bytes!("../../../tests/data/celt_st_128k.opus"),
        )
    };
    (hyb, $c:literal) => {
        (
            include_bytes!(concat!("fixtures/hyb_c", $c, ".blr")),
            include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
        )
    };
    (silk, $c:literal) => {
        (
            include_bytes!(concat!("fixtures/silk_mono_c", $c, ".blr")),
            include_bytes!("../../../tests/data/silk_mono_16k.opus"),
        )
    };
}

macro_rules! cases {
    ($c:literal; $($k:ident),+ $(,)?) => {
        &[ $(case!($k, $c)),+ ]
    };
}

#[test]
fn config_372() {
    check(372, cases!("372"; celt, silk));
}

#[test]
fn config_377() {
    check(377, cases!("377"; celt, hyb, silk));
}

#[test]
fn config_378() {
    check(378, cases!("378"; celt, silk));
}

#[test]
fn config_380_oz_tree() {
    check(380, cases!("380"; celt, hyb, silk));
}

#[test]
fn config_381_partial() {
    check(381, cases!("381"; celt, hyb, silk));
}

#[test]
fn config_383_treez() {
    check(383, cases!("383"; celt, silk));
}

#[test]
fn config_386_fztl() {
    check(386, cases!("386"; celt, hyb, silk));
}

#[test]
fn config_381_treez() {
    check(381, cases!("381"; celt, hyb, silk));
}

#[test]
fn config_382_treez() {
    check(382, cases!("382"; celt, hyb, silk));
}

#[test]
fn config_384_treez() {
    check(384, cases!("384"; celt, hyb, silk));
}

#[test]
fn config_385_treez() {
    check(385, cases!("385"; celt, hyb, silk));
}
