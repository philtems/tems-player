// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::dict::dict;

#[test]
fn all_setup_recipes_round_trip() {
    let d = dict();
    assert_eq!(d.setups(), 659);
    for k in 0..d.setups() {
        let b = d.build(k);
        assert_eq!(b.len(), d.setup_len(k));
        assert!(d.is(k, &b), "recipe {k}");
    }
}
