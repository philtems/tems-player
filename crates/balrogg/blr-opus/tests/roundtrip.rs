// SPDX-License-Identifier: GPL-3.0-only

//! Self-roundtrip over the Opus test corpus with the base model config.

use blr_opus::opus::pack::pack;
use blr_opus::opus::unpack::unpack;

fn roundtrip(name: &str, data: &[u8]) {
    let blr = pack(data, 245).unwrap_or_else(|e| panic!("{name} pack: {e}"));
    let back = unpack(&blr).unwrap_or_else(|e| panic!("{name} unpack: {e}"));
    if back != data {
        let n = back.len().min(data.len());
        let at = (0..n).find(|&i| back[i] != data[i]);
        panic!(
            "{name}: len {} vs {} first diff {:?}",
            back.len(),
            data.len(),
            at
        );
    }
}

#[test]
fn celt_stereo() {
    roundtrip(
        "celt_st_128k",
        include_bytes!("../../../tests/data/celt_st_128k.opus"),
    );
}

#[test]
fn celt_stereo_60ms() {
    roundtrip(
        "celt_st_96k_60ms",
        include_bytes!("../../../tests/data/celt_st_96k_60ms.opus"),
    );
}

#[test]
fn silk_mono() {
    roundtrip(
        "silk_mono_16k",
        include_bytes!("../../../tests/data/silk_mono_16k.opus"),
    );
}

#[test]
fn hybrid_mono() {
    roundtrip(
        "hyb_mono_40k",
        include_bytes!("../../../tests/data/hyb_mono_40k.opus"),
    );
}
