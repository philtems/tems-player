// SPDX-License-Identifier: GPL-3.0-only

//! Static tree and fast-table setup for the MP3 walker engines (`tcode_init`).

#![allow(clippy::needless_range_loop)]

use std::sync::OnceLock;

use crate::z::hufftab::{HUFF_CODE, HUFF_LEN};
use crate::z::tables::MP3_HUFF_DIMS;

/// Number of pair Huffman trees (`MP3_NTREE`).
pub(crate) const MP3_NTREE: usize = 18;
/// Quad tree index (`QTREE`).
pub(crate) const QTREE: usize = MP3_NTREE;
/// Nodes per Huffman tree (`TNODES`).
const TNODES: usize = 512;
/// Fast-table peek depth (`TPEEK`).
pub(crate) const TPEEK: usize = 10;

/// Tables shared by the walker coders.
pub(crate) struct WalkTables {
    pub(crate) tree: [[i16; 2 * TNODES]; MP3_NTREE + 1],
    pub(crate) tree_of: [i8; 32],
    pub(crate) hcode: [[u16; 256]; MP3_NTREE],
    pub(crate) hlen: [[u8; 256]; MP3_NTREE],
    pub(crate) hxy: [[u8; 256]; MP3_NTREE],
    pub(crate) hxc: [[u8; 256]; MP3_NTREE],
    pub(crate) pkt: [[u32; 256]; 32],
    pub(crate) qkt: [[u16; 16]; 2],
    pub(crate) tfast: [[u16; 1 << TPEEK]; MP3_NTREE + 1],
    pub(crate) tfull: [[u16; 1 << TPEEK]; 32],
}

/// Map a pair-tree index to the Huffman table used by the C `mp3_pairs`
/// array. Trees 0..=16 use the same table, tree 17 uses the HC24 table.
pub(crate) fn pair_table(t: usize) -> usize {
    if t == 17 {
        24
    } else {
        t
    }
}

fn tree_add(t: &mut [i16; 2 * TNODES], nodes: &mut usize, code: u32, len: usize, sym: i32) {
    let mut cur = 0usize;
    for i in (0..len).rev() {
        let b = ((code >> i) & 1) as usize;
        let at = 2 * cur + b;
        if i == 0 {
            t[at] = -(sym as i16) - 1;
            break;
        }
        if t[at] <= 0 {
            t[at] = *nodes as i16;
            *nodes += 1;
            assert!(*nodes < TNODES, "Huffman tree too large");
        }
        cur = t[at] as usize;
    }
}

fn build() -> WalkTables {
    let mut t = WalkTables {
        tree: [[0; 2 * TNODES]; MP3_NTREE + 1],
        tree_of: [-1; 32],
        hcode: [[0; 256]; MP3_NTREE],
        hlen: [[0; 256]; MP3_NTREE],
        hxy: [[0; 256]; MP3_NTREE],
        hxc: [[0; 256]; MP3_NTREE],
        pkt: [[0; 256]; 32],
        qkt: [[0; 16]; 2],
        tfast: [[0; 1 << TPEEK]; MP3_NTREE + 1],
        tfull: [[0; 1 << TPEEK]; 32],
    };

    for tr in 0..MP3_NTREE {
        let tab = pair_table(tr);
        let Some(code) = HUFF_CODE[tab] else {
            continue;
        };
        let Some(len) = HUFF_LEN[tab] else {
            continue;
        };
        let dim = MP3_HUFF_DIMS[tab][0] as usize;
        for i in 0..dim * dim {
            t.hcode[tr][i] = code[i] as u16;
            t.hlen[tr][i] = len[i];
            t.hxy[tr][i] = (((i / dim) as u8) << 4) | ((i % dim) as u8);
            t.hxc[tr][i] =
                ((std::cmp::min(i / dim, 2) as u8) << 4) | std::cmp::min(i % dim, 2) as u8;
        }
    }

    t.tree_of[0..16].copy_from_slice(&[-1, 1, 2, 3, -1, 5, 6, 7, 8, 9, 10, 11, 12, 13, -1, 15]);
    for v in t.tree_of[16..24].iter_mut() {
        *v = 16;
    }
    for v in t.tree_of[24..32].iter_mut() {
        *v = 17;
    }

    for tr in 0..MP3_NTREE {
        let tab = pair_table(tr);
        let Some(code) = HUFF_CODE[tab] else {
            continue;
        };
        let Some(len) = HUFF_LEN[tab] else {
            continue;
        };
        let dim = MP3_HUFF_DIMS[tab][0] as usize;
        let mut nodes = 1usize;
        for i in 0..dim * dim {
            tree_add(
                &mut t.tree[tr],
                &mut nodes,
                code[i],
                len[i] as usize,
                (((i / dim) << 4) | (i % dim)) as i32,
            );
        }
    }
    {
        let code = HUFF_CODE[32].expect("quad code table");
        let len = HUFF_LEN[32].expect("quad length table");
        let mut nodes = 1usize;
        for i in 0..16 {
            tree_add(
                &mut t.tree[QTREE],
                &mut nodes,
                code[i],
                len[i] as usize,
                i as i32,
            );
        }
    }

    for j in 0..32 {
        let tr = t.tree_of[j];
        if tr < 0 {
            continue;
        }
        let tr = tr as usize;
        let tab = pair_table(tr);
        let dim = MP3_HUFF_DIMS[tab][0] as usize;
        // The C PKT table takes the escape width from the symbol-table id
        // (`j`), even when the Huffman code comes from tree 16/17.
        let lin = MP3_HUFF_DIMS[j][2] as u32;
        assert!(dim * dim <= 256);
        for i in 0..dim * dim {
            let x = (t.hxy[tr][i] >> 4) as u32;
            let y = (t.hxy[tr][i] & 15) as u32;
            let e = u32::from(x != 0)
                + u32::from(y != 0)
                + u32::from(lin != 0 && x == 15) * lin
                + u32::from(lin != 0 && y == 15) * lin;
            t.pkt[j][i] =
                (u32::from(t.hcode[tr][i]) << 11) | ((u32::from(t.hlen[tr][i]) + e) << 5) | e;
        }
    }

    for j in 0..2 {
        for i in 0..16 {
            t.qkt[j][i] = if j != 0 {
                (((!i as u32) & 15) << 8) as u16 | 4
            } else {
                (HUFF_CODE[32].unwrap()[i] << 8) as u16 | u16::from(HUFF_LEN[32].unwrap()[i])
            };
        }
    }

    for tr in 0..=MP3_NTREE {
        if tr < MP3_NTREE && HUFF_CODE[pair_table(tr)].is_none() {
            continue;
        }
        for i in 0..1 << TPEEK {
            let mut node = 0usize;
            let mut nx = 0i16;
            let mut d = 1usize;
            while d <= TPEEK {
                let bit = (i >> (TPEEK - d)) & 1;
                nx = t.tree[tr][2 * node + bit];
                if nx <= 0 {
                    break;
                }
                node = nx as usize;
                d += 1;
            }
            if d > TPEEK || nx == 0 {
                continue;
            }
            let sym = -nx as i32 - 1;
            t.tfast[tr][i] = ((d as u16) << 8)
                | if tr < MP3_NTREE {
                    let dim = MP3_HUFF_DIMS[pair_table(tr)][0] as i32;
                    ((sym >> 4) * dim + (sym & 15)) as u16
                } else {
                    sym as u16
                };
        }
    }

    for j in 0..32 {
        let tr = t.tree_of[j];
        if tr < 0 {
            continue;
        }
        for i in 0..1 << TPEEK {
            let e = t.tfast[tr as usize][i];
            if e != 0 {
                t.tfull[j][i] =
                    (((t.pkt[j][(e & 255) as usize] >> 5) & 63) as u16) << 8 | (e & 255);
            }
        }
    }

    t
}

/// Lazily built walker tables.
pub(crate) fn tables() -> &'static WalkTables {
    static TABLES: OnceLock<WalkTables> = OnceLock::new();
    TABLES.get_or_init(build)
}

/// Absolute value of a coefficient clipped to `i16` range.
#[inline]
pub(crate) fn abs16(v: i16) -> i32 {
    i32::from(v).abs()
}
