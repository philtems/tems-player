// SPDX-License-Identifier: GPL-3.0-only

//! Vorbis configuration and reference effort tables (`src/vorbis/cfg.c`).

/// One Vorbis configuration record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Configuration id stored in the archive header.
    pub id: i16,
    /// Model tier used by `vb_level`.
    pub vidx: u8,
    /// Tuning preset, or `-1` for the default.
    pub pre: i8,
    /// ACM variant.
    pub acm: u8,
    /// Use the rule model.
    pub rule: u8,
    /// ZC option.
    pub zc: u16,
}

/// Stream classes used by the effort table.
pub const CLASSES: usize = 6;
/// Reference effort levels.
pub const LEVELS: usize = 20;

/// Configuration table.
pub const CONFIGS: [Config; 30] = [
    Config {
        id: 109,
        vidx: 1,
        pre: 1,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 110,
        vidx: 1,
        pre: 2,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 111,
        vidx: 3,
        pre: 2,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 112,
        vidx: 3,
        pre: 3,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 113,
        vidx: 3,
        pre: 4,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 126,
        vidx: 0,
        pre: 10,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 130,
        vidx: 1,
        pre: 12,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 131,
        vidx: 1,
        pre: 13,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 132,
        vidx: 3,
        pre: 13,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 133,
        vidx: 3,
        pre: 14,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 134,
        vidx: 3,
        pre: 15,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 139,
        vidx: 1,
        pre: 18,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 141,
        vidx: 3,
        pre: 19,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 142,
        vidx: 3,
        pre: 20,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 154,
        vidx: 1,
        pre: 21,
        acm: 0,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 155,
        vidx: 3,
        pre: 2,
        acm: 2,
        rule: 0,
        zc: 0,
    },
    Config {
        id: 157,
        vidx: 3,
        pre: 2,
        acm: 4,
        rule: 1,
        zc: 0,
    },
    Config {
        id: 158,
        vidx: 3,
        pre: 2,
        acm: 5,
        rule: 1,
        zc: 0,
    },
    Config {
        id: 159,
        vidx: 3,
        pre: 2,
        acm: 6,
        rule: 1,
        zc: 0,
    },
    Config {
        id: 160,
        vidx: 3,
        pre: 2,
        acm: 7,
        rule: 1,
        zc: 0,
    },
    Config {
        id: 165,
        vidx: 3,
        pre: 2,
        acm: 12,
        rule: 1,
        zc: 0,
    },
    Config {
        id: 171,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 1,
    },
    Config {
        id: 172,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 2,
    },
    Config {
        id: 173,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 10,
    },
    Config {
        id: 174,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 26,
    },
    Config {
        id: 176,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 103,
    },
    Config {
        id: 187,
        vidx: 0,
        pre: -1,
        acm: 0,
        rule: 0,
        zc: 2074,
    },
    Config {
        id: 191,
        vidx: 1,
        pre: 1,
        acm: 0,
        rule: 0,
        zc: 4487,
    },
    Config {
        id: 192,
        vidx: 1,
        pre: 2,
        acm: 0,
        rule: 0,
        zc: 4487,
    },
    Config {
        id: 0,
        vidx: 0,
        pre: 0,
        acm: 0,
        rule: 0,
        zc: 0,
    },
];

/// Look up a configuration by id.
pub fn find(id: i16) -> Option<&'static Config> {
    CONFIGS.iter().find(|c| c.id == id)
}

/// Reference effort table, one row per level (`1..=20`).
pub const EFFORT: [[i16; CLASSES]; LEVELS] = [
    [126, 126, 126, 176, 126, 176],
    [154, 154, 154, 154, 154, 154],
    [109, 191, 130, 154, 154, 154],
    [109, 192, 131, 154, 154, 154],
    [109, 192, 131, 130, 130, 131],
    [110, 112, 131, 131, 130, 139],
    [111, 112, 132, 131, 130, 139],
    [112, 112, 132, 131, 131, 139],
    [112, 112, 132, 131, 131, 132],
    [112, 112, 133, 139, 139, 132],
    [112, 141, 141, 139, 139, 132],
    [112, 141, 141, 132, 132, 133],
    [113, 134, 141, 133, 133, 133],
    [171, 172, 134, 133, 133, 141],
    [172, 173, 142, 141, 141, 142],
    [174, 174, 174, 142, 174, 174],
    [187, 187, 187, 155, 187, 187],
    [155, 155, 155, 155, 155, 187],
    [165, 165, 165, 165, 165, 187],
    [158, 160, 157, 159, 159, 157],
];

/// Map an effort level and stream class to a configuration id.
pub fn level_cfg(level: usize, class: usize) -> Option<i16> {
    if level == 0 || level > LEVELS || class >= CLASSES {
        return None;
    }
    Some(EFFORT[level - 1][class])
}
