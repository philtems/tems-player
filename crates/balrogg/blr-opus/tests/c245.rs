// SPDX-License-Identifier: GPL-3.0-only

//! Byte-level checks against C archives forced to configuration 245.

use blr_opus::opus::pack::pack;
use blr_opus::opus::unpack::unpack;

const CASES: &[(&[u8], &[u8])] = &[
    (
        include_bytes!("fixtures/celt_c245.blr"),
        include_bytes!("../../../tests/data/celt_st_128k.opus"),
    ),
    (
        include_bytes!("fixtures/hyb_c245.blr"),
        include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
    ),
    (
        include_bytes!("fixtures/silk_mono_c245.blr"),
        include_bytes!("../../../tests/data/silk_mono_16k.opus"),
    ),
];

#[test]
fn expands_c_archives() {
    for (archive, original) in CASES {
        // `opus_pack` does not fill the header CRC; supply it here.
        let mut a = archive.to_vec();
        a[18..22].copy_from_slice(&blr_core::crc32c::crc32c(0, original).to_le_bytes());
        let got = unpack(&a).expect("unpack");
        assert_eq!(&got, original);
    }
}

const C263: (&[u8], &[u8]) = (
    include_bytes!("fixtures/celt_c263.blr"),
    include_bytes!("../../../tests/data/celt_st_128k.opus"),
);

#[test]
fn config_263_flat_pvq() {
    let (archive, original) = C263;
    let mut a = archive.to_vec();
    a[18..22].copy_from_slice(&blr_core::crc32c::crc32c(0, original).to_le_bytes());
    assert_eq!(unpack(&a).expect("unpack 263"), original);

    let got = pack(original, 263).expect("pack 263");
    assert_eq!(got.len(), archive.len());
    assert_eq!(&got[..18], &archive[..18]);
    assert_eq!(&got[22..], &archive[22..]);
}

const TREE272: &[(&[u8], &[u8])] = &[
    (
        include_bytes!("fixtures/celt_c272.blr"),
        include_bytes!("../../../tests/data/celt_st_128k.opus"),
    ),
    (
        include_bytes!("fixtures/hyb_c272.blr"),
        include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
    ),
    (
        include_bytes!("fixtures/silk_mono_c272.blr"),
        include_bytes!("../../../tests/data/silk_mono_16k.opus"),
    ),
];

#[test]
fn config_272_tree_pvq() {
    for (archive, original) in TREE272 {
        let mut a = archive.to_vec();
        a[18..22].copy_from_slice(&blr_core::crc32c::crc32c(0, original).to_le_bytes());
        assert_eq!(unpack(&a).expect("unpack 272"), *original);

        let got = pack(original, 272).expect("pack 272");
        assert_eq!(got.len(), archive.len());
        assert_eq!(&got[..18], &archive[..18]);
        assert_eq!(&got[22..], &archive[22..]);
    }
}

const SIDE287: &[(&[u8], &[u8])] = &[
    (
        include_bytes!("fixtures/celt_c287.blr"),
        include_bytes!("../../../tests/data/celt_st_128k.opus"),
    ),
    (
        include_bytes!("fixtures/hyb_c287.blr"),
        include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
    ),
    (
        include_bytes!("fixtures/silk_mono_c287.blr"),
        include_bytes!("../../../tests/data/silk_mono_16k.opus"),
    ),
];

fn check_tree(config: u16, cases: &[(&[u8], &[u8])]) {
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

#[test]
fn config_287_side_tree() {
    check_tree(287, SIDE287);
}

macro_rules! tree_cases {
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
fn config_288_blend() {
    check_tree(288, tree_cases!("288"));
}

#[test]
fn config_295_side_rate() {
    check_tree(295, tree_cases!("295"));
}

#[test]
fn config_296_blend_rate() {
    check_tree(296, tree_cases!("296"));
}

#[test]
fn config_297_mix1() {
    check_tree(297, tree_cases!("297"));
}

#[test]
fn config_298_mix2() {
    check_tree(298, tree_cases!("298"));
}

#[test]
fn config_299_mix4() {
    check_tree(299, tree_cases!("299"));
}

#[test]
fn repacks_like_c() {
    for (archive, original) in CASES {
        let got = pack(original, 245).expect("pack");
        assert_eq!(got.len(), archive.len());
        // `opus_pack` leaves the header CRC at zero; everything else,
        // including the complete compressed stream, must match.
        assert_eq!(&got[..18], &archive[..18]);
        assert_eq!(&got[22..], &archive[22..]);
        assert_eq!(
            &got[18..22],
            &blr_core::crc32c::crc32c(0, original).to_le_bytes()
        );
        assert_eq!(&archive[18..22], &[0, 0, 0, 0]);
    }
}
