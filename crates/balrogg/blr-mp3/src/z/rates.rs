// SPDX-License-Identifier: GPL-3.0-only

//! Adaptive rate tables (`build_rates` in `src/mp3/ztab.c`).
//!
//! Each table is built once at compile time, exactly like the C initialiser.

const fn build_rates<const N: usize>(window: u32) -> [u16; N] {
    let mut t = [0u16; N];
    let decay = 0x10000 - 0x10000 / window;
    let mut div = 0u32;
    t[0] = (N as u16) - 1;
    let mut i = 1;
    while i < N {
        div = ((div * decay) >> 16) + 16;
        t[i] = (0x80000 / div) as u16;
        i += 1;
    }
    t
}

/// Rate table with window 20.
pub const RATES_W20: [u16; 100] = build_rates(20);
/// Rate table with window 28.
pub const RATES_W28: [u16; 128] = build_rates(28);
/// Rate table with window 40.
pub const RATES_W40: [u16; 200] = build_rates(40);
/// Rate table with window 45.
pub const RATES_W45: [u16; 200] = build_rates(45);
/// Rate table with window 64.
pub const RATES_W64: [u16; 300] = build_rates(64);
/// Rate table with window 100.
pub const RATES_W100: [u16; 460] = build_rates(100);
/// Rate table with window 120.
pub const RATES_W120: [u16; 600] = build_rates(120);
/// Rate table with window 150.
pub const RATES_W150: [u16; 800] = build_rates(150);
/// Rate table with window 175.
pub const RATES_W175: [u16; 950] = build_rates(175);
/// Rate table with window 200.
pub const RATES_W200: [u16; 1050] = build_rates(200);
/// Rate table with window 250.
pub const RATES_W250: [u16; 1400] = build_rates(250);
/// Rate table with window 350.
pub const RATES_W350: [u16; 2050] = build_rates(350);
/// Rate table with window 400.
pub const RATES_W400: [u16; 2400] = build_rates(400);
/// Rate table with window 512.
pub const RATES_W512: [u16; 3200] = build_rates(512);
/// Rate table with window 999.
pub const RATES_W999: [u16; 5000] = build_rates(999);

/// Look a rate table up by its C identifier.
pub fn by_name(name: &str) -> Option<&'static [u16]> {
    Some(match name {
        "rates_w20" => &RATES_W20,
        "rates_w28" => &RATES_W28,
        "rates_w40" => &RATES_W40,
        "rates_w45" => &RATES_W45,
        "rates_w64" => &RATES_W64,
        "rates_w100" => &RATES_W100,
        "rates_w120" => &RATES_W120,
        "rates_w150" => &RATES_W150,
        "rates_w175" => &RATES_W175,
        "rates_w200" => &RATES_W200,
        "rates_w250" => &RATES_W250,
        "rates_w350" => &RATES_W350,
        "rates_w400" => &RATES_W400,
        "rates_w512" => &RATES_W512,
        "rates_w999" => &RATES_W999,
        _ => return None,
    })
}
