// SPDX-License-Identifier: GPL-3.0-only

//! Table-level side-model differential test.

use blr_opus::model::sc::Sc;

const TABLES: &str = include_str!("fixtures/sc_tables.txt");

#[test]
fn side_tables_match_c() {
    let mut lines = TABLES.lines();
    let str_c: Vec<i16> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().unwrap())
        .collect();
    let lg_c: Vec<i16> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().unwrap())
        .collect();
    let w_c: Vec<i32> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().unwrap())
        .collect();
    let sq_c: Vec<u16> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().unwrap())
        .collect();
    let sc = Sc::new();
    let (str, lg, w, sq) = sc.debug_tables();
    assert_eq!(sq, sq_c, "squash16");
    assert_eq!(str, str_c, "sc_str");
    assert_eq!(lg, lg_c, "sc_lg");
    assert_eq!(w, w_c, "scw");
}
