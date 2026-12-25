// SPDX-License-Identifier: GPL-3.0-only

//! Coefficient context model for the `z` engine (`zcoef.c`).
//!
//! The C model keeps a large pool of adaptive counters per coding class.
//! Here the pool is a plain pod structure allocated zeroed on the heap and
//! initialised lazily, exactly like `coef_model_init`/`submodel_init`.

#![allow(clippy::type_complexity)]

use std::sync::OnceLock;

use crate::z::frame::{
    granule_regions, hdr_channels, hdr_granules, hdr_mode, hdr_mode_ext, hdr_mpeg1, hdr_rate_index,
    long_band_bounds, Mp3Frame, BLOCK_SHORT, MP3_LINES, MP3_SCF_COUNT, SCF_SHORT,
};
use crate::z::huff::{pair_bits_table, pair_index};
use crate::z::mix::{
    mix_code, mix_init, mixn_code, mixn_init, tree_mix, Mix2, MixN, ZC_BIAS2, ZC_MIXN,
};
use crate::z::rc::{code_bit, code_tree_lt, counter_update, counters_init, Ctr, Rc};
use crate::z::tables::{HUFF_CANDIDATES, MP3_SHORT_ROW, MP3_SHORT_WIDTH, SFB_BOUNDS};

/// Use the scalefactor model (`MP3Z_SCF`).
pub const MP3Z_SCF: u32 = 0x8;
/// Extended models (`MP3Z_EXT`).
pub const MP3Z_EXT: u32 = 0x10;
/// Two-input mixing (`MP3Z_MIX`).
pub const MP3Z_MIX: u32 = 0x20;
/// Magnitude model (`MP3Z_MAG`).
pub const MP3Z_MAG: u32 = 0x40;
/// Sign mixing (`MP3Z_SMIX`).
pub const MP3Z_SMIX: u32 = 0x80;
/// Fast magnitude model (`MP3Z_MAGF`).
pub const MP3Z_MAGF: u32 = 0x400;
/// Four-input mixing (`MP3Z_MIX4`).
pub const MP3Z_MIX4: u32 = 0x800;
/// Slim model (`MP3Z_SLIM`).
pub const MP3Z_SLIM: u32 = 0x2000;

/// Configuration 40.
pub const MP3Z_LEVEL0: u32 = MP3Z_SCF | MP3Z_EXT | MP3Z_MAGF;
/// Configuration 41.
pub const MP3Z_LEVEL4: u32 = MP3Z_SCF | MP3Z_EXT | MP3Z_MIX | MP3Z_MAG;
/// Configuration 42.
pub const MP3Z_LEVEL5: u32 = MP3Z_LEVEL4 | MP3Z_MIX4;
/// Configuration 43.
pub const MP3Z_LEVEL6: u32 = MP3Z_LEVEL5 | MP3Z_SMIX;
/// Configuration 44.
pub const MP3Z_LEVEL7: u32 = MP3Z_MAGF | MP3Z_SLIM;

const NLINES: usize = MP3_LINES;
const BV_MAX: i32 = 288;
const MAG_MAX: i32 = 8206;
const SSE_OFFSET: i32 = 0x2000;
const SSE_INIT_COUNT: u16 = 50;
const COEF_CLASSES: usize = 8;
const NZ_CTX: usize = 13;
const NZ_NODES: usize = 800;
const NZ_TREE_ROOT: u32 = 0x400;
const ZC_LINE_OPTS: u32 = MP3Z_MIX | MP3Z_MAG | MP3Z_SMIX | MP3Z_MAGF | MP3Z_MIX4 | MP3Z_SLIM;
const WS_REGION0: i32 = 7;
const WS_REGION0_SHORT: i32 = 5;
const WS_REGION1: i32 = 22;
const MAGF_MANT: i32 = 2;

pub(crate) trait FlatCtr {
    fn flatten_mut(&mut self) -> &mut [Ctr];
}
impl FlatCtr for [Ctr] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self
    }
}
impl<const N: usize> FlatCtr for [Ctr; N] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        &mut self[..]
    }
}
impl<const N: usize> FlatCtr for [[Ctr; N]] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatCtr for [[Ctr; N]; M] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..].as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatCtr for [[[Ctr; N]; M]] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatCtr for [[[Ctr; N]; M]; K] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..].as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatCtr for [[[[Ctr; N]; M]; K]] {
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatCtr
    for [[[[Ctr; N]; M]; K]; L]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatCtr
    for [[[[[Ctr; N]; M]; K]; L]]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatCtr
    for [[[[[Ctr; N]; M]; K]; L]; P]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatCtr
    for [[[[[[Ctr; N]; M]; K]; L]; P]]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatCtr for [[[[[[Ctr; N]; M]; K]; L]; P]; Q]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatCtr for [[[[[[[Ctr; N]; M]; K]; L]; P]; Q]]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
        const R: usize,
    > FlatCtr for [[[[[[[Ctr; N]; M]; K]; L]; P]; Q]; R]
{
    fn flatten_mut(&mut self) -> &mut [Ctr] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}

pub(crate) trait FlatSse {
    fn flatten_mut(&mut self) -> &mut [SseNode];
}
impl FlatSse for [SseNode] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self
    }
}
impl<const N: usize> FlatSse for [SseNode; N] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        &mut self[..]
    }
}
impl<const N: usize> FlatSse for [[SseNode; N]] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatSse for [[SseNode; N]; M] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..].as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatSse for [[[SseNode; N]; M]] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatSse for [[[SseNode; N]; M]; K] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..].as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatSse for [[[[SseNode; N]; M]; K]] {
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatSse
    for [[[[SseNode; N]; M]; K]; L]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatSse
    for [[[[[SseNode; N]; M]; K]; L]]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatSse
    for [[[[[SseNode; N]; M]; K]; L]; P]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatSse
    for [[[[[[SseNode; N]; M]; K]; L]; P]]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatSse for [[[[[[SseNode; N]; M]; K]; L]; P]; Q]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatSse for [[[[[[[SseNode; N]; M]; K]; L]; P]; Q]]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
        const R: usize,
    > FlatSse for [[[[[[[SseNode; N]; M]; K]; L]; P]; Q]; R]
{
    fn flatten_mut(&mut self) -> &mut [SseNode] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}

pub(crate) trait FlatMix2 {
    fn flatten_mut(&mut self) -> &mut [Mix2];
}
impl FlatMix2 for [Mix2] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self
    }
}
impl<const N: usize> FlatMix2 for [Mix2; N] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        &mut self[..]
    }
}
impl<const N: usize> FlatMix2 for [[Mix2; N]] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatMix2 for [[Mix2; N]; M] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..].as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatMix2 for [[[Mix2; N]; M]] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatMix2 for [[[Mix2; N]; M]; K] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..].as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatMix2 for [[[[Mix2; N]; M]; K]] {
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatMix2
    for [[[[Mix2; N]; M]; K]; L]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatMix2
    for [[[[[Mix2; N]; M]; K]; L]]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatMix2
    for [[[[[Mix2; N]; M]; K]; L]; P]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatMix2
    for [[[[[[Mix2; N]; M]; K]; L]; P]]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatMix2 for [[[[[[Mix2; N]; M]; K]; L]; P]; Q]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatMix2 for [[[[[[[Mix2; N]; M]; K]; L]; P]; Q]]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
        const R: usize,
    > FlatMix2 for [[[[[[[Mix2; N]; M]; K]; L]; P]; Q]; R]
{
    fn flatten_mut(&mut self) -> &mut [Mix2] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}

pub(crate) trait FlatMixN {
    fn flatten_mut(&mut self) -> &mut [MixN];
}
impl FlatMixN for [MixN] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self
    }
}
impl<const N: usize> FlatMixN for [MixN; N] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        &mut self[..]
    }
}
impl<const N: usize> FlatMixN for [[MixN; N]] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatMixN for [[MixN; N]; M] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..].as_flattened_mut()
    }
}
impl<const N: usize, const M: usize> FlatMixN for [[[MixN; N]; M]] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatMixN for [[[MixN; N]; M]; K] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..].as_flattened_mut().as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize> FlatMixN for [[[[MixN; N]; M]; K]] {
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatMixN
    for [[[[MixN; N]; M]; K]; L]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize> FlatMixN
    for [[[[[MixN; N]; M]; K]; L]]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatMixN
    for [[[[[MixN; N]; M]; K]; L]; P]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<const N: usize, const M: usize, const K: usize, const L: usize, const P: usize> FlatMixN
    for [[[[[[MixN; N]; M]; K]; L]; P]]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatMixN for [[[[[[MixN; N]; M]; K]; L]; P]; Q]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
    > FlatMixN for [[[[[[[MixN; N]; M]; K]; L]; P]; Q]]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self.as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}
impl<
        const N: usize,
        const M: usize,
        const K: usize,
        const L: usize,
        const P: usize,
        const Q: usize,
        const R: usize,
    > FlatMixN for [[[[[[[MixN; N]; M]; K]; L]; P]; Q]; R]
{
    fn flatten_mut(&mut self) -> &mut [MixN] {
        self[..]
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
            .as_flattened_mut()
    }
}

macro_rules! ctrs {
    ($a:expr) => {
        $a.flatten_mut()
    };
}

macro_rules! sses {
    ($a:expr) => {
        $a.flatten_mut()
    };
}

macro_rules! mix2s {
    ($a:expr) => {
        $a.flatten_mut()
    };
}

macro_rules! mixns {
    ($a:expr) => {
        $a.flatten_mut()
    };
}

/// One secondary symbol estimation node (`sse_node` in C).
#[derive(Debug, Clone, Copy, Default)]
pub struct SseNode {
    /// Adaptation count.
    pub count: u16,
    /// Probability, offset by `0x2000`.
    pub prob: u16,
}

#[derive(Debug, Clone, Copy, Default)]
struct ZcMix4 {
    o: [[Ctr; 4]; 9],
    n: [[[Ctr; 3]; 3]; 8],
    h: [[Ctr; 3]; 8],
    m: [MixN; 5],
}

const Z_CTR: Ctr = Ctr { p: 0, n: 0 };
const Z_SSE: SseNode = SseNode { count: 0, prob: 0 };
const Z_MIX2: Mix2 = Mix2 { w: [0; 3] };
const Z_MIXN: MixN = MixN {
    w: [0; ZC_MIXN + 2],
};

struct CoefSub {
    zero_big_ctr: Box<[[[Ctr; 7]; 4]]>,
    zero_big_sse: Box<[[[SseNode; 9]; 1200]]>,
    zero_big_hist: [[[u8; 2]; 5]; 2],

    zero_c1_ctr: Box<[[Ctr; 3]]>,
    zero_c1_sse: Box<[[[SseNode; 9]; 1152]]>,
    zero_c1_hist: [[[u8; 2]; 2]; 2],

    one_ctr: Box<[Ctr]>,
    one_sse: Box<[[[SseNode; 6]; 960]]>,
    one_hist: [[u8; 3]; 2],

    sign1_ctr: Box<[Ctr]>,
    sign1_sse: Box<[[[SseNode; 7]; 96]]>,
    sign1_hist: [[u8; 2 * 2 * 2 * 2]; 2],

    two_ctr: Box<[Ctr]>,
    two_sse: Box<[[[SseNode; 6]; 588]]>,
    two_hist: [[u8; 6]; 2],

    three_ctr: Box<[Ctr]>,
    three_sse: Box<[[[SseNode; 6]; 220]]>,
    three_hist: [[u8; 5]; 2],

    sign2_ctr: Box<[Ctr]>,
    sign2_sse: Box<[[[SseNode; 8]; 320]]>,
    sign2_hist: [[u8; 2 * 2 * 2 * 2 * 2]; 2],

    zb2: Box<[[[[[[Ctr; 5]; 3]; 5]; 3]; 4]]>,
    zc2: Box<[[[[[[Ctr; 5]; 3]; 5]; 3]; 4]]>,
    on2: Box<[[[[[Ctr; 5]; 5]; 4]; 4]]>,
    tw2: Box<[[[[Ctr; 8]; 5]; 8]]>,
    th2: Box<[[[[Ctr; 8]; 5]; 8]]>,
    zbm: [Mix2; 5],
    zcm: [Mix2; 5],
    onm: [Mix2; 5],
    twm: [Mix2; 5],
    thm: [Mix2; 5],
    zb4: ZcMix4,
    zc4: ZcMix4,
    on4: ZcMix4,
    tw4: ZcMix4,
    th4: ZcMix4,

    sg2: Box<[[[[[[[Ctr; 2]; 3]; 3]; 2]; 3]; 2]]>,
    sgm: Box<[[[[Mix2; 2]; 3]; 2]]>,

    mg1: Box<[[[[Ctr; 10]; 10]; 11]]>,
    mg2: Box<[[[[[Ctr; 5]; 10]; 10]; 11]]>,
    mgm: Box<[[[Mix2; 10]; 11]]>,
    mt2: Box<[[[[Ctr; 4]; 13]; 15]]>,
    mtm: Box<[[[Mix2; 13]; 15]]>,
    mo1: Box<[[[Ctr; 11]; 11]]>,
    mgx: Box<[[[MixN; 10]; 11]]>,
    mto: Box<[[[[Ctr; 5]; 13]; 15]]>,
    mtx: Box<[[[MixN; 13]; 15]]>,
    mf1: Box<[[[[[Ctr; 10]; 10]; 10]; 11]]>,
    mfs: Box<[[[[SseNode; 6]; 10]; 11]]>,
    mt1: Box<[[[[Ctr; 4]; 13]; 15]]>,

    sl_zb: Box<[[[[[[Ctr; 2]; 3]; 4]; 4]; 8]]>,
    sl_zc: Box<[[[[[[Ctr; 4]; 3]; 2]; 2]; 3]]>,
    sl_one: Box<[[[[Ctr; 3]; 4]; 8]]>,
    sl_s1: [[Ctr; 5]; 3],
    sl_two: Box<[[[[Ctr; 2]; 8]; 8]]>,
    sl_th: Box<[[[[Ctr; 2]; 8]; 8]]>,
    sl_mag: Box<[[[[[Ctr; 2]; 10]; 10]; 11]]>,
    sl_s2: Box<[[[Ctr; 4]; 22]]>,

    prev_st: Box<[i16]>,
    prev_gr: Box<[[i32; NLINES]]>,
    avg_mag: Box<[i32]>,
    sign_hist: Box<[u32]>,
    two_last: Box<[u8]>,
    three_last: Box<[u8]>,
}

impl CoefSub {
    fn new() -> Self {
        Self {
            zero_big_ctr: vec![[[Z_CTR; 7]; 4]; NLINES / 2].into_boxed_slice(),
            zero_big_sse: vec![[[Z_SSE; 9]; 1200]; 4].into_boxed_slice(),
            zero_big_hist: [[[0; 2]; 5]; 2],
            zero_c1_ctr: vec![[Z_CTR; 3]; NLINES / 2].into_boxed_slice(),
            zero_c1_sse: vec![[[Z_SSE; 9]; 1152]; 4].into_boxed_slice(),
            zero_c1_hist: [[[0; 2]; 2]; 2],
            one_ctr: vec![Z_CTR; 318 * 4 * 3 * 2 * 2].into_boxed_slice(),
            one_sse: vec![[[Z_SSE; 6]; 960]; 4].into_boxed_slice(),
            one_hist: [[0; 3]; 2],
            sign1_ctr: vec![Z_CTR; 512 * 2 * 2 * 3].into_boxed_slice(),
            sign1_sse: vec![[[Z_SSE; 7]; 96]; 4].into_boxed_slice(),
            sign1_hist: [[0; 16]; 2],
            two_ctr: vec![Z_CTR; 1024 * 6 * 2].into_boxed_slice(),
            two_sse: vec![[[Z_SSE; 6]; 588]; 4].into_boxed_slice(),
            two_hist: [[0; 6]; 2],
            three_ctr: vec![Z_CTR; 288 * 6 * 2].into_boxed_slice(),
            three_sse: vec![[[Z_SSE; 6]; 220]; 4].into_boxed_slice(),
            three_hist: [[0; 5]; 2],
            sign2_ctr: vec![Z_CTR; 2048 * 2 * 2 * 3].into_boxed_slice(),
            sign2_sse: vec![[[Z_SSE; 8]; 320]; 4].into_boxed_slice(),
            sign2_hist: [[0; 32]; 2],
            zb2: vec![[[[[[Z_CTR; 5]; 3]; 5]; 3]; 4]; 16].into_boxed_slice(),
            zc2: vec![[[[[[Z_CTR; 5]; 3]; 5]; 3]; 4]; 16].into_boxed_slice(),
            on2: vec![[[[[Z_CTR; 5]; 5]; 4]; 4]; 16].into_boxed_slice(),
            tw2: vec![[[[Z_CTR; 8]; 5]; 8]; 8].into_boxed_slice(),
            th2: vec![[[[Z_CTR; 8]; 5]; 8]; 8].into_boxed_slice(),
            zbm: [Z_MIX2; 5],
            zcm: [Z_MIX2; 5],
            onm: [Z_MIX2; 5],
            twm: [Z_MIX2; 5],
            thm: [Z_MIX2; 5],
            zb4: ZcMix4::default(),
            zc4: ZcMix4::default(),
            on4: ZcMix4::default(),
            tw4: ZcMix4::default(),
            th4: ZcMix4::default(),
            sg2: vec![[[[[[[Z_CTR; 2]; 3]; 3]; 2]; 3]; 2]; 2].into_boxed_slice(),
            sgm: vec![[[[Z_MIX2; 2]; 3]; 2]; 2].into_boxed_slice(),
            mg1: vec![[[[Z_CTR; 10]; 10]; 11]; 2].into_boxed_slice(),
            mg2: vec![[[[[Z_CTR; 5]; 10]; 10]; 11]; 2].into_boxed_slice(),
            mgm: vec![[[Z_MIX2; 10]; 11]; 2].into_boxed_slice(),
            mt2: vec![[[[Z_CTR; 4]; 13]; 15]; 2].into_boxed_slice(),
            mtm: vec![[[Z_MIX2; 13]; 15]; 2].into_boxed_slice(),
            mo1: vec![[[Z_CTR; 11]; 11]; 2].into_boxed_slice(),
            mgx: vec![[[Z_MIXN; 10]; 11]; 2].into_boxed_slice(),
            mto: vec![[[[Z_CTR; 5]; 13]; 15]; 2].into_boxed_slice(),
            mtx: vec![[[Z_MIXN; 13]; 15]; 2].into_boxed_slice(),
            mf1: vec![[[[[Z_CTR; 10]; 10]; 10]; 11]; 2].into_boxed_slice(),
            mfs: vec![[[[Z_SSE; 6]; 10]; 11]; 2].into_boxed_slice(),
            mt1: vec![[[[Z_CTR; 4]; 13]; 15]; 2].into_boxed_slice(),
            sl_zb: vec![[[[[[Z_CTR; 2]; 3]; 4]; 4]; 8]; 8].into_boxed_slice(),
            sl_zc: vec![[[[[[Z_CTR; 4]; 3]; 2]; 2]; 3]; 4].into_boxed_slice(),
            sl_one: vec![[[[Z_CTR; 3]; 4]; 8]; NLINES / 4].into_boxed_slice(),
            sl_s1: [[Z_CTR; 5]; 3],
            sl_two: vec![[[[Z_CTR; 2]; 8]; 8]; 8].into_boxed_slice(),
            sl_th: vec![[[[Z_CTR; 2]; 8]; 8]; 8].into_boxed_slice(),
            sl_mag: vec![[[[[Z_CTR; 2]; 10]; 10]; 11]; 8].into_boxed_slice(),
            sl_s2: vec![[[Z_CTR; 4]; 22]; 3].into_boxed_slice(),
            prev_st: vec![0; NLINES].into_boxed_slice(),
            prev_gr: vec![[0; NLINES]; 3].into_boxed_slice(),
            avg_mag: vec![0; NLINES].into_boxed_slice(),
            sign_hist: vec![0; NLINES].into_boxed_slice(),
            two_last: vec![0; NLINES].into_boxed_slice(),
            three_last: vec![0; NLINES].into_boxed_slice(),
        }
    }
}

impl CoefSub {
    fn init(&mut self, opt: u32, kq: i32) {
        if opt & MP3Z_SLIM != 0 {
            counters_init(ctrs!(self.sl_zb));
            counters_init(ctrs!(self.sl_zc));
            counters_init_rows(ctrs!(self.sl_one), NLINES / 4, kq);
            counters_init(ctrs!(self.sl_s1));
            counters_init(ctrs!(self.sl_two));
            counters_init(ctrs!(self.sl_th));
            counters_init(ctrs!(self.sl_mag));
            counters_init(ctrs!(self.sl_s2));
            counters_init(ctrs!(self.mt1));
            return;
        }
        counters_init_rows(ctrs!(self.zero_big_ctr), NLINES / 2, kq);
        counters_init_rows(ctrs!(self.zero_c1_ctr), NLINES / 2, kq);
        counters_init_rows(ctrs!(self.one_ctr), 318, kq);
        counters_init(ctrs!(self.sign1_ctr));
        counters_init(ctrs!(self.two_ctr));
        counters_init(ctrs!(self.three_ctr));
        counters_init(ctrs!(self.sign2_ctr));
        if opt & MP3Z_MIX != 0 {
            counters_init(ctrs!(self.zb2));
            mix_init(mix2s!(self.zbm));
            counters_init(ctrs!(self.zc2));
            mix_init(mix2s!(self.zcm));
            counters_init(ctrs!(self.on2));
            mix_init(mix2s!(self.onm));
            counters_init(ctrs!(self.tw2));
            mix_init(mix2s!(self.twm));
            counters_init(ctrs!(self.th2));
            mix_init(mix2s!(self.thm));
        }
        if opt & MP3Z_MIX4 != 0 {
            for q in [
                &mut self.zb4,
                &mut self.zc4,
                &mut self.on4,
                &mut self.tw4,
                &mut self.th4,
            ] {
                counters_init(ctrs!(q.o));
                counters_init(ctrs!(q.n));
                counters_init(ctrs!(q.h));
                mixn_init(mixns!(q.m));
            }
        }
        if opt & MP3Z_SMIX != 0 {
            counters_init(ctrs!(self.sg2));
            mix_init(mix2s!(self.sgm));
        }
        if opt & MP3Z_MAG != 0 {
            counters_init(ctrs!(self.mg1));
            counters_init(ctrs!(self.mg2));
            mix_init(mix2s!(self.mgm));
            counters_init(ctrs!(self.mt1));
            counters_init(ctrs!(self.mt2));
            mix_init(mix2s!(self.mtm));
            counters_init(ctrs!(self.mo1));
            mixn_init(mixns!(self.mgx));
            counters_init(ctrs!(self.mto));
            mixn_init(mixns!(self.mtx));
        }
        if opt & MP3Z_MAGF != 0 {
            counters_init(ctrs!(self.mt1));
            counters_init(ctrs!(self.mf1));
            sse_init(sses!(self.mfs), 5);
        }
    }

    fn init_sse(&mut self, opt: u32, want: u32) {
        if opt & MP3Z_SLIM != 0 {
            return;
        }
        for i in 0..4usize {
            if want >> i & 1 != 0 {
                sse_init(sses!(self.zero_big_sse[i]), 8);
                sse_init(sses!(self.zero_c1_sse[i]), 8);
                sse_init(sses!(self.one_sse[i]), 5);
                sse_init(sses!(self.sign1_sse[i]), 6);
                sse_init(sses!(self.two_sse[i]), 5);
                sse_init(sses!(self.three_sse[i]), 5);
                sse_init(sses!(self.sign2_sse[i]), 7);
            }
        }
    }
}

/// Per-class coefficient model shared by all frames (`coef_model` in C).
pub struct CoefModel {
    region0: [[Ctr; 16]; 2],
    region1: [[[Ctr; 8]; 2]; 16],
    table_select: [[[Ctr; 32]; 3]; 32],
    nz1_tree: Box<[[[Ctr; NZ_NODES]; NZ_CTX]]>,
    nz1_sse: Box<[[[[SseNode; 6]; 4]; NZ_NODES]]>,
    nz1_hist: [[u8; NZ_NODES]; COEF_CLASSES],
    nz_tree: Box<[[[Ctr; NZ_NODES]; NZ_CTX]]>,
    nz_sse: Box<[[[[SseNode; 6]; 4]; NZ_NODES]]>,
    nz_hist: [[u8; NZ_NODES]; COEF_CLASSES],
    bv_escape: Ctr,
    bv_tree: [Ctr; 512],
    bv_is_est: [Ctr; 2],
    prev_nz: [i32; COEF_CLASSES],
    prev_nz1: [i32; COEF_CLASSES],
    sub: Box<[CoefSub]>,
    sfb_of_line: [u8; NLINES],
}

impl Default for CoefModel {
    fn default() -> Self {
        Self::new()
    }
}

impl CoefModel {
    /// Create an initialised coefficient model.
    pub fn new() -> Self {
        let mut m = Self {
            region0: Default::default(),
            region1: Default::default(),
            table_select: Default::default(),
            nz1_tree: vec![[[Z_CTR; NZ_NODES]; NZ_CTX]; COEF_CLASSES].into_boxed_slice(),
            nz1_sse: vec![[[[Z_SSE; 6]; 4]; NZ_NODES]; COEF_CLASSES].into_boxed_slice(),
            nz1_hist: [[0; NZ_NODES]; COEF_CLASSES],
            nz_tree: vec![[[Z_CTR; NZ_NODES]; NZ_CTX]; COEF_CLASSES].into_boxed_slice(),
            nz_sse: vec![[[[Z_SSE; 6]; 4]; NZ_NODES]; COEF_CLASSES].into_boxed_slice(),
            nz_hist: [[0; NZ_NODES]; COEF_CLASSES],
            bv_escape: Z_CTR,
            bv_tree: [Z_CTR; 512],
            bv_is_est: [Z_CTR; 2],
            prev_nz: [0; COEF_CLASSES],
            prev_nz1: [0; COEF_CLASSES],
            sub: (0..COEF_CLASSES)
                .map(|_| CoefSub::new())
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            sfb_of_line: [0; NLINES],
        };
        counters_init(m.region0.flatten_mut());
        counters_init(m.region1.flatten_mut());
        counters_init(m.table_select.flatten_mut());
        counters_init(std::slice::from_mut(&mut m.bv_escape));
        counters_init(m.bv_tree.flatten_mut());
        counters_init(m.bv_is_est.flatten_mut());
        let mut line = 0usize;
        for band in 0..21usize {
            let end = if band == 20 {
                NLINES
            } else {
                SFB_BOUNDS[band + 1] as usize
            };
            while line < end {
                m.sfb_of_line[line] = band as u8;
                line += 1;
            }
        }
        m
    }

    /// Code one frame's coefficients (`coef_model_code`).
    pub fn code(&mut self, frame: &mut Mp3Frame, rc: &mut Rc<'_>, zc: &mut ZcState) {
        let header = frame.header;
        let ngr = hdr_granules(header) as usize;
        let nch = hdr_channels(header) as usize;
        let mut ls: [[LineState; 2]; 2] = Default::default();

        for i in 0..ngr {
            for j in 0..nch {
                granule_steps(frame, i, j, &mut ls[i][j].st);
                ls[i][j].cls = coef_class(header, j, frame.gr[i][j].block_type == BLOCK_SHORT);
                let cl = ls[i][j].cls as usize;
                let want: u32 = if j == 1 { 0xE } else { 0x1 };
                if !zc.sub_ready[cl] {
                    self.sub[cl].init(zc.opt, zc.kshift);
                    zc.sub_ready[cl] = true;
                }
                let missing = want & !u32::from(zc.sse_ready[cl]);
                if missing != 0 {
                    self.sub[cl].init_sse(zc.opt, missing);
                    zc.sse_ready[cl] |= want as u8;
                }
                if j == 1 && zc.dup[i] {
                    repeat_extent(self, zc, frame, &mut ls[i], i);
                } else {
                    code_extent(self, zc, frame, rc, &mut ls[i][j], i, j);
                }
            }
        }

        let full = zc.opt & (MP3Z_MIX | MP3Z_MAG) != 0;
        let opt = zc.opt & ZC_LINE_OPTS;
        for i in 0..ngr {
            for j in 0..nch {
                if j == 1 && zc.dup[i] {
                    repeat_lines(
                        &mut self.sub[ls[i][1].cls as usize],
                        &mut ls[i][1],
                        frame,
                        i,
                    );
                    continue;
                }
                let cl = ls[i][j].cls as usize;
                predict_granule(&self.sub[cl], &mut ls[i][j], full);
                let sfb = &self.sfb_of_line;
                code_lines(
                    &mut self.sub[cl],
                    sfb,
                    frame,
                    rc,
                    &mut ls[i][j],
                    i,
                    j,
                    opt,
                    zc.kshift,
                );
            }
        }

        for i in 0..ngr {
            for j in 0..nch {
                if j == 1 && zc.dup[i] {
                    let (r0, r1, tabs) = {
                        let g0 = &frame.gr[i][0];
                        (g0.region0_count, g0.region1_count, g0.table_select)
                    };
                    let g = &mut frame.gr[i][j];
                    g.region0_count = r0;
                    g.region1_count = r1;
                    g.table_select = tabs;
                } else {
                    code_regions(self, frame, rc, zc, i, j);
                }
            }
        }
    }
}

/// Per-frame coder state shared by the coefficient and side models.
pub struct ZcState {
    /// Configuration bits.
    pub opt: u32,
    sub_ready: [bool; COEF_CLASSES],
    sse_ready: [u8; COEF_CLASSES],
    nz_ready: [bool; COEF_CLASSES],
    ext_ready: [[u64; 2]; 2],
    /// Counter-row shift.
    pub kshift: i32,
    /// Extent-row shift.
    pub nzshift: i32,
    nz1_2: Box<[[[Ctr; 1024]; 37]]>,
    nz_2: Box<[[[Ctr; 1024]; 37]]>,
    nzm: [[Mix2; 10]; 2],
    nz1_prev: [i32; 2],
    nz_prev: [i32; 2],
    r0_2: [[Ctr; 16]; 23],
    r1_2: [[[Ctr; 8]; 16]; 23],
    rm: [Mix2; 2],
    pub(crate) scf2: Box<[[[[Ctr; 16]; 16]; 21]]>,
    pub(crate) scfm: [[Mix2; 21]; 2],
    pub(crate) lsf2: Box<[[[Ctr; 128]; 16]]>,
    pub(crate) lsfm: [Mix2; 40],
    pub(crate) scf_prev: [[u8; 40]; 2],
    pub(crate) scf_ready: [u32; 2],
    pub(crate) lsf_ready: u64,
    pub(crate) mode_ext: [[Ctr; 4]; 4],
    pub(crate) bitrate: [[Ctr; 16]; 16],
    pub(crate) sfc: [[[Ctr; 16]; 16]; 2],
    pub(crate) hdr_prev: u32,
    pub(crate) sfc_prev: [i32; 2],
    pub(crate) free_same: Ctr,
    pub(crate) free_last: i32,
    pub(crate) gg_tree: [[[[Ctr; 32]; 2]; 5]; 2],
    pub(crate) gg_prev: [i32; 2],
    pub(crate) gg_diff: [i32; 2],
    pub(crate) ws_prev: [i32; 2],
    pub(crate) dup_flag: [Ctr; 2],
    #[allow(dead_code)]
    pub(crate) dup_last: i32,
    pub(crate) gg_old0: i32,
    /// Channel duplication flags, one per granule.
    pub dup: [bool; 2],
}

impl ZcState {
    /// The previous frame's scalefactors, per channel.
    pub fn scf_prev(&self) -> &[[u8; 40]; 2] {
        &self.scf_prev
    }

    /// Create the coder state for a configuration.
    pub fn new(opt: u32, kshift: i32, nzshift: i32) -> Self {
        let mut z = Self {
            opt,
            sub_ready: [false; COEF_CLASSES],
            sse_ready: [0; COEF_CLASSES],
            nz_ready: [false; COEF_CLASSES],
            ext_ready: [[0; 2]; 2],
            kshift,
            nzshift,
            nz1_2: vec![[[Z_CTR; 1024]; 37]; 2].into_boxed_slice(),
            nz_2: vec![[[Z_CTR; 1024]; 37]; 2].into_boxed_slice(),
            nzm: [[Z_MIX2; 10]; 2],
            nz1_prev: [0; 2],
            nz_prev: [0; 2],
            r0_2: [[Z_CTR; 16]; 23],
            r1_2: [[[Z_CTR; 8]; 16]; 23],
            rm: [Z_MIX2; 2],
            scf2: vec![[[[Z_CTR; 16]; 16]; 21]; 2].into_boxed_slice(),
            scfm: [[Z_MIX2; 21]; 2],
            lsf2: vec![[[Z_CTR; 128]; 16]; 40].into_boxed_slice(),
            lsfm: [Z_MIX2; 40],
            scf_prev: [[0; 40]; 2],
            scf_ready: [0; 2],
            lsf_ready: 0,
            mode_ext: [[Z_CTR; 4]; 4],
            bitrate: [[Z_CTR; 16]; 16],
            sfc: [[[Z_CTR; 16]; 16]; 2],
            hdr_prev: 0,
            sfc_prev: [0; 2],
            free_same: Z_CTR,
            free_last: 0,
            gg_tree: [[[[Z_CTR; 32]; 2]; 5]; 2],
            gg_prev: [0; 2],
            gg_diff: [0; 2],
            ws_prev: [0; 2],
            dup_flag: [Z_CTR; 2],
            dup_last: 0,
            gg_old0: 0,
            dup: [false; 2],
        };
        mix_init(mix2s!(z.nzm));
        mix_init(mix2s!(z.rm));
        mix_init(mix2s!(z.scfm));
        mix_init(mix2s!(z.lsfm));
        counters_init(ctrs!(z.mode_ext));
        counters_init(ctrs!(z.bitrate));
        counters_init(ctrs!(z.sfc));
        counters_init(ctrs!(z.gg_tree));
        counters_init(ctrs!(z.dup_flag));
        counters_init(std::slice::from_mut(&mut z.free_same));
        if opt & MP3Z_EXT != 0 {
            counters_init(ctrs!(z.r0_2));
            counters_init(ctrs!(z.r1_2));
        }
        z
    }
}

struct LineState {
    st: [i16; NLINES],
    cls: i32,
    nz: i32,
    nz1: i32,
    sum_x: u32,
    sum_p: u32,
    g1n: [i16; NLINES],
    pn: [i16; NLINES],
    ahead: [u8; NLINES],
    dq: [u8; NLINES],
    pnf: [u8; NLINES],
    prev: [i32; 3],
    up_left: i32,
    est: i32,
}

impl Default for LineState {
    fn default() -> Self {
        Self {
            st: [0; NLINES],
            cls: 0,
            nz: 0,
            nz1: 0,
            sum_x: 0,
            sum_p: 0,
            g1n: [0; NLINES],
            pn: [0; NLINES],
            ahead: [0; NLINES],
            dq: [0; NLINES],
            pnf: [0; NLINES],
            prev: [0; 3],
            up_left: 0,
            est: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct LineCtx {
    k: i32,
    ch: i32,
    c1table: i32,
    scf: i32,
    sfb: i32,
    g1: i32,
    g2: i32,
    g3: i32,
    l1: i32,
    l2: i32,
    l3: i32,
    zrun: i32,
    opt: u32,
    kq: i32,
    o: i32,
    ms: bool,
    pn: i32,
    pnq: i32,
    pnf: i32,
    ahead: i32,
    ratio: i32,
    oq: i32,
    dq: i32,
    zone: i32,
    sch: i32,
    ssch: i32,
}

fn counters_init_rows(c: &mut [Ctr], rows: usize, kq: i32) {
    let n = ((rows - 1) >> (kq as u32)) + 1;
    let len = n * (c.len() / rows);
    counters_init(&mut c[..len]);
}

fn sse_init(s: &mut [SseNode], intervals: i32) {
    let den = intervals as usize;
    for (i, node) in s.iter_mut().enumerate() {
        node.count = SSE_INIT_COUNT;
        node.prob = (SSE_OFFSET + (i % (den + 1)) as i32 * 0x8000 / intervals) as u16;
    }
}

fn ilog(v: u32) -> i32 {
    (32 - v.leading_zeros()) as i32
}

fn isqrt64(mut v: u64) -> u64 {
    let mut r = 0u64;
    let mut b = 1u64 << 62;
    while b > v {
        b >>= 2;
    }
    while b != 0 {
        let t = r.wrapping_add(b);
        let k = if v >= t { u64::MAX } else { 0 };
        v = v.wrapping_sub(t & k);
        r = (r >> 1).wrapping_add(b & k);
        b >>= 2;
    }
    r
}

struct PredTables {
    pow43: [u32; MAG_MAX as usize + 2],
    step_scale: [u32; 129],
    root43: [u16; 4096],
    qlog16: [u8; 512],
}

fn pred_tables() -> &'static PredTables {
    static T: OnceLock<PredTables> = OnceLock::new();
    T.get_or_init(|| {
        let mut pow43 = [0u32; MAG_MAX as usize + 2];
        for (x, slot) in pow43.iter_mut().enumerate() {
            let x = x as u64;
            let mut t = x * x * x * x * 512;
            let mut r = 0u64;
            for b in (0..22).rev().map(|i| i * 3) {
                r <<= 1;
                let c = 3 * r * (r + 1) + 1;
                if (t >> b) >= c {
                    t -= c << b;
                    r += 1;
                }
            }
            *slot = r as u32;
        }
        let mut step_scale = [0u32; 129];
        for (d, slot) in step_scale.iter_mut().enumerate() {
            *slot = scale16(65536, 3 * (d as i32 - 64)) as u32;
        }
        let mut root43 = [0u16; 4096];
        for (i, slot) in root43.iter_mut().enumerate() {
            let i = i as u64;
            *slot = isqrt64(isqrt64(128 * i * i * i)) as u16;
        }
        let mut qlog16 = [0u8; 512];
        const QT: [u16; 14] = [1, 2, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 256];
        let mut q = 0usize;
        for (i, slot) in qlog16.iter_mut().enumerate() {
            while q < 14 && i >= QT[q] as usize {
                q += 1;
            }
            *slot = q as u8;
        }
        PredTables {
            pow43,
            step_scale,
            root43,
            qlog16,
        }
    })
}

const POW16: [u32; 16] = [
    65536, 68438, 71468, 74632, 77936, 81386, 84990, 88752, 92682, 96785, 101070, 105545, 110218,
    115098, 120194, 125515,
];

fn scale16(x: u64, e: i32) -> u64 {
    let q = e >> 4;
    let v = x * u64::from(POW16[(e & 15) as usize]);
    if q >= 0 {
        ((v << q) + 32768) >> 16
    } else if q > -40 {
        ((v >> -q) + 32768) >> 16
    } else {
        0
    }
}

fn root43_of(m: u64) -> u32 {
    let t = pred_tables();
    if m < 4096 {
        u32::from(t.root43[m as usize])
    } else {
        ((isqrt64(m * isqrt64(m)) * 3444 + 512) >> 10) as u32
    }
}

fn scale_g1(a0: i32, d: i32) -> i32 {
    if d == 0 || a0 == 0 {
        return a0;
    }
    (((a0 as u64 * u64::from(pred_tables().step_scale[(d.clamp(-64, 64) + 64) as usize])) + 32768)
        >> 16)
        .min(MAG_MAX as u64) as i32
}

fn qlog16(v: u32) -> i32 {
    if v < 512 {
        i32::from(pred_tables().qlog16[v as usize])
    } else {
        15
    }
}

fn q8(v: i32) -> i32 {
    const T: [u8; 16] = [0, 1, 2, 3, 4, 4, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6];
    if v < 16 {
        i32::from(T[v.max(0) as usize])
    } else {
        7
    }
}

fn sgn3(v: i32) -> i32 {
    if v == 0 {
        0
    } else if v > 0 {
        1
    } else {
        2
    }
}

fn och3(c: &LineCtx) -> i32 {
    if c.ch == 1 {
        1 + c.o.abs().min(2)
    } else {
        0
    }
}

fn line_zone(k: i32) -> i32 {
    i32::from(k > 16) + i32::from(k > 60) + i32::from(k > 100) + i32::from(k > 200)
}

fn granule_steps(f: &Mp3Frame, gr: usize, ch: usize, st: &mut [i16; NLINES]) {
    const PRETAB: [u8; 22] = [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
    ];
    let g = &f.gr[gr][ch];
    let sf = &f.scalefac[gr][ch];
    let bound = long_band_bounds(f.header);
    let mpeg1 = hdr_mpeg1(f.header) != 0;
    let mult = 2 * (1 + g.scalefac_scale);
    let is = (hdr_mode_ext(f.header) & 1) != 0 && ch == 1;
    let pre = if mpeg1 {
        g.preflag != 0
    } else {
        g.scalefac_compress >= 500 && !is
    };
    let row = MP3_SHORT_ROW[hdr_rate_index(f.header) as usize] as usize;
    let width = &MP3_SHORT_WIDTH[row];
    let mut k = 0usize;
    let mut nlong = 22usize;
    if g.block_type == BLOCK_SHORT {
        nlong = if g.mixed_block != 0 {
            if mpeg1 {
                8
            } else {
                6
            }
        } else {
            0
        };
    }
    for b in 0..nlong {
        if k >= NLINES {
            break;
        }
        let v = g.global_gain
            - mult
                * ((if b < 21 { sf[b] as i32 } else { 0 })
                    + if pre { PRETAB[b] as i32 } else { 0 });
        while k < bound[b + 1] as usize && k < NLINES {
            st[k] = v as i16;
            k += 1;
        }
    }
    let first_short = if nlong != 0 { 3 } else { 0 };
    for (b, &w) in width.iter().enumerate().skip(first_short) {
        if k >= NLINES {
            break;
        }
        for i in 0..3usize {
            let e = if mpeg1 {
                SCF_SHORT + b * 3 + i
            } else if nlong != 0 {
                6 + (b - 3) * 3 + i
            } else {
                b * 3 + i
            };
            let v = g.global_gain
                - 8 * g.subblock_gain[i]
                - mult
                    * (if b < 12 && e < MP3_SCF_COUNT {
                        sf[e] as i32
                    } else {
                        0
                    });
            let w = w as usize;
            for _ in 0..w {
                if k >= NLINES {
                    break;
                }
                st[k] = v as i16;
                k += 1;
            }
        }
    }
    while k < NLINES {
        st[k] = g.global_gain as i16;
        k += 1;
    }
}

fn predict_granule(s: &CoefSub, ls: &mut LineState, full: bool) {
    let g = &s.prev_gr[0];
    let nz = ls.nz.max(0) as usize;
    if !full {
        for k in 0..nz {
            let d = s.prev_st[k] as i32 - ls.st[k] as i32;
            ls.g1n[k] = scale_g1(g[k].abs(), d) as i16;
        }
        return;
    }
    let t = pred_tables();
    for k in 0..nz {
        let d = s.prev_st[k] as i32 - ls.st[k] as i32;
        let a0 = g[k].abs();
        let am = if k > 0 { g[k - 1].abs() } else { 0 };
        let a1 = if k + 1 < NLINES { g[k + 1].abs() } else { 0 };
        let a2 = if k + 2 < NLINES { g[k + 2].abs() } else { 0 };
        let sc = u64::from(t.step_scale[(d.clamp(-64, 64) + 64) as usize]);
        let m = (u64::from(t.pow43[am as usize])
            + 2 * u64::from(t.pow43[a0 as usize])
            + u64::from(t.pow43[a1 as usize])
            + 2)
            >> 2;
        ls.g1n[k] = scale_g1(a0, d) as i16;
        let p16 = (u64::from(root43_of(m)) * sc + 32768) >> 16;
        ls.pn[k] = ((p16 + 8) >> 4).min(MAG_MAX as u64) as i16;
        ls.pnf[k] = qlog16(p16.min(65535) as u32) as u8;
        ls.ahead[k] = a1.max(a2).min(3) as u8;
        ls.dq[k] = if d == 0 {
            0
        } else if d > 0 {
            if d > 4 {
                2
            } else {
                1
            }
        } else if d < -4 {
            4
        } else {
            3
        };
    }
}

fn mix_ctx(c: &mut LineCtx, ls: &LineState, k: usize) {
    let x = ls.sum_x;
    let p = ls.sum_p;
    c.pn = i32::from(ls.pn[k]);
    c.pnq = q8(c.pn);
    c.pnf = i32::from(ls.pnf[k]);
    c.ahead = i32::from(ls.ahead[k]);
    c.dq = i32::from(ls.dq[k]);
    c.zone = line_zone(c.k);
    c.ratio = if p == 0 {
        2 + 2 * i32::from(x != 0)
    } else {
        i32::from(2 * x >= p)
            + i32::from(4 * x >= 3 * p)
            + i32::from(3 * x > 4 * p)
            + i32::from(x > 2 * p)
    };
    c.oq = if c.ch == 1 {
        1 + i32::from(c.o != 0)
    } else {
        0
    };
}

fn push_granule(s: &mut CoefSub, k: i32, x: i32) {
    let k = k as usize;
    s.prev_gr[2][k] = s.prev_gr[1][k];
    s.prev_gr[1][k] = s.prev_gr[0][k];
    s.prev_gr[0][k] = x;
}

fn record_line(s: &mut CoefSub, ls: &mut LineState, k: i32, x: i32) {
    ls.prev[2] = ls.prev[1];
    ls.prev[1] = ls.prev[0];
    ls.prev[0] = x;
    ls.up_left = s.prev_gr[0][k as usize];
    s.sign_hist[k as usize] = s.sign_hist[k as usize]
        .wrapping_mul(2)
        .wrapping_add((x as u32) >> 31);
    push_granule(s, k, x);
}

fn class_uses_scf(cls: i32) -> bool {
    cls == 0 || cls == 2 || cls == 3 || cls == 6
}

#[allow(clippy::too_many_arguments)]
fn code_line(
    s: &mut CoefSub,
    sfb_of_line: &[u8; NLINES],
    f: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    ls: &mut LineState,
    gr: usize,
    ch: usize,
    k: usize,
    opt: u32,
    kq: i32,
) {
    let sfb = sfb_of_line[k] as usize;
    let q = ls.prev;
    let g = &f.gr[gr][ch];
    let mut c = LineCtx {
        k: k as i32,
        ch: ch as i32,
        c1table: g.count1table_select,
        scf: if class_uses_scf(ls.cls) {
            i32::from(f.scalefac[gr][ch][sfb])
        } else {
            0
        },
        sfb: sfb as i32,
        g1: i32::from(ls.g1n[k]),
        g2: s.prev_gr[1][k].abs(),
        g3: s.prev_gr[2][k].abs(),
        l1: q[0].abs(),
        l2: q[1].abs(),
        l3: q[2].abs(),
        zrun: if q[0] != 0 {
            0
        } else if q[1] != 0 {
            1
        } else if q[2] != 0 {
            2
        } else {
            3
        },
        opt,
        kq,
        o: if ch == 1 {
            i32::from(f.coef[gr][0][k])
        } else {
            0
        },
        ms: hdr_mode(f.header) == 1 && (hdr_mode_ext(f.header) & 2) != 0,
        pn: 0,
        pnq: 0,
        pnf: 0,
        ahead: 0,
        ratio: 0,
        oq: 0,
        dq: 0,
        zone: 0,
        sch: 0,
        ssch: 0,
    };
    c.sch = och3(&c);
    c.ssch = if ch == 1 { 1 + sgn3(c.o) } else { 0 };
    if c.opt & MP3Z_MIX != 0 {
        mix_ctx(&mut c, ls, k);
    }
    let x = code_value(s, ls, rc, &c, i32::from(f.coef[gr][ch][k]));
    record_line(s, ls, k as i32, x);
    s.prev_st[k] = ls.st[k];
    ls.sum_x += x.unsigned_abs();
    ls.sum_p += c.pn as u32;
    f.coef[gr][ch][k] = x as i16;
}

#[allow(clippy::too_many_arguments)]
fn code_lines(
    s: &mut CoefSub,
    sfb_of_line: &[u8; NLINES],
    f: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    ls: &mut LineState,
    gr: usize,
    ch: usize,
    opt: u32,
    kq: i32,
) {
    let nz = ls.nz.max(0) as usize;
    for k in 0..nz.min(NLINES) {
        code_line(s, sfb_of_line, f, rc, ls, gr, ch, k, opt, kq);
    }
    for k in nz.min(NLINES)..NLINES {
        push_granule(s, k as i32, 0);
        s.prev_st[k] = ls.st[k];
    }
}

fn sse_get(pc: &Ctr, s: &[SseNode], intervals: i32) -> (usize, u32, u32, u32) {
    let pos = u32::from(pc.p) * intervals as u32;
    let frac = pos & 0x7fff;
    let lo = (pos >> 15) as usize;
    let p = ((u32::from(s[lo + 1].prob) * frac + (0x8000 - frac) * u32::from(s[lo].prob)) >> 15)
        as i32
        - SSE_OFFSET;
    if p <= 0 {
        (lo, frac, 1, 0)
    } else if p >= 0x8000 {
        (lo, frac, 0x7fff, 0x8000)
    } else {
        (lo, frac, p as u32, p as u32)
    }
}

fn sse_put(a: (usize, u32, u32, u32), s: &mut [SseNode], bit: bool, rates: &[u16]) {
    let (lo, frac, _, upd) = a;
    let n = u32::from(s[lo].count);
    let rate = u32::from(rates[n as usize]);
    s[lo].count = (n + 1).min(u32::from(rates[0])) as u16;
    let mut target = (upd * (0x8000 - rate)) >> 15;
    if !bit {
        target += rate;
    }
    let d = i32::from(s[lo].prob) - i32::from(s[lo + 1].prob);
    let dlo = (frac as i32 * d + 0x7fff) >> 15;
    s[lo].prob = (target as i32 + dlo + SSE_OFFSET) as u16;
    s[lo + 1].prob = (target as i32 - (d - dlo) + SSE_OFFSET) as u16;
}

#[allow(clippy::too_many_arguments)]
fn sse_code_bit(
    rc: &mut Rc<'_>,
    pc: &mut Ctr,
    s: &mut [SseNode],
    intervals: i32,
    bit: bool,
    rates: &[u16],
    bias: u32,
    sse_rates: &[u16],
) -> bool {
    let a = sse_get(pc, s, intervals);
    let bit = rc.rc_bit(a.2, bit);
    sse_put(a, s, bit, sse_rates);
    counter_update(pc, bit, rates, bias);
    bit
}

#[allow(clippy::too_many_arguments)]
fn sse_code_mix(
    rc: &mut Rc<'_>,
    pc: &mut Ctr,
    s: &mut [SseNode],
    intervals: i32,
    bit: bool,
    rates: &[u16],
    bias: u32,
    sse_rates: &[u16],
    c2: &mut Ctr,
    rates2: &[u16],
    x: &mut Mix2,
) -> bool {
    let a = sse_get(pc, s, intervals);
    let bit = mix_code(rc, a.2, c2.p, x, bit);
    sse_put(a, s, bit, sse_rates);
    counter_update(pc, bit, rates, bias);
    counter_update(c2, bit, rates2, ZC_BIAS2);
    bit
}

#[allow(clippy::too_many_arguments)]
fn sse_code_mixn(
    rc: &mut Rc<'_>,
    pc: &mut Ctr,
    s: &mut [SseNode],
    intervals: i32,
    bit: bool,
    rates: &[u16],
    bias: u32,
    sse_rates: &[u16],
    cps: &[u16; ZC_MIXN],
    cs: &mut [&mut Ctr; ZC_MIXN],
    x: &mut MixN,
) -> bool {
    let a = sse_get(pc, s, intervals);
    let bit = mixn_code(rc, a.2, cps, ZC_MIXN, x, bit);
    sse_put(a, s, bit, sse_rates);
    counter_update(pc, bit, rates, bias);
    for c in cs.iter_mut() {
        counter_update(c, bit, &crate::z::rates::RATES_W100, ZC_BIAS2);
    }
    bit
}

#[allow(clippy::too_many_arguments)]
fn sse_code_opt(
    c: &LineCtx,
    rc: &mut Rc<'_>,
    pc: &mut Ctr,
    s: &mut [SseNode],
    intervals: i32,
    bit: bool,
    rates: &[u16],
    bias: u32,
    sse_rates: &[u16],
    c2: &mut Ctr,
    q: &mut ZcMix4,
    m2: &mut [Mix2],
) -> bool {
    if c.opt & MP3Z_MIX4 != 0 {
        let oi = if c.ch == 1 { 1 + q8(c.o.abs()) } else { 0 } as usize;
        let pnf = (c.pnf >> 2) as usize;
        let mut cs: [&mut Ctr; ZC_MIXN] = [
            c2,
            &mut q.o[oi][pnf],
            &mut q.n[q8(c.l1) as usize][c.l2.min(2) as usize][c.l3.min(2) as usize],
            &mut q.h[q8(c.g2) as usize][c.g3.min(2) as usize],
        ];
        let cps = [cs[0].p, cs[1].p, cs[2].p, cs[3].p];
        sse_code_mixn(
            rc,
            pc,
            s,
            intervals,
            bit,
            rates,
            bias,
            sse_rates,
            &cps,
            &mut cs,
            &mut q.m[c.zone as usize],
        )
    } else if c.opt & MP3Z_MIX != 0 {
        sse_code_mix(
            rc,
            pc,
            s,
            intervals,
            bit,
            rates,
            bias,
            sse_rates,
            c2,
            &crate::z::rates::RATES_W100,
            &mut m2[c.zone as usize],
        )
    } else {
        sse_code_bit(rc, pc, s, intervals, bit, rates, bias, sse_rates)
    }
}

fn code_zero_big(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    zero: bool,
) -> bool {
    let g1q = c.g1.min(3) + i32::from(c.g1 > 5);
    let l1q = c.l1.min(3) + i32::from(c.l1 > 4);
    let run = i32::from(c.zrun >= 2) + i32::from(c.zrun >= 3);
    let quiet = i32::from(c.k > 0 && ls.up_left == 0 && c.g1 == 0);
    let scfq = c.scf.min(5) + i32::from(c.scf > 7);
    let hz = usize::from(c.zrun >= 2);
    let hb = s.zero_big_hist[c.ch as usize][g1q as usize][hz];
    let mut ctx = l1q;
    ctx = ctx * 5 + g1q;
    ctx = ctx * 2 + quiet;
    ctx = ctx * 3 + run;
    ctx = ctx * 8 + i32::from(hb & 7);
    let bit = if c.opt & MP3Z_SLIM != 0 {
        return code_bit(
            rc,
            &mut s.sl_zb[q8(c.g1) as usize][q8(c.l1) as usize][och3(c) as usize]
                [c.g2.min(3) as usize][run as usize][usize::from(c.l2 > 2)],
            zero,
            &crate::z::rates::RATES_W200,
            256,
        );
    } else {
        sse_code_opt(
            c,
            rc,
            &mut s.zero_big_ctr[((c.k / 2) >> c.kq) as usize][c.g2.min(3) as usize][scfq as usize],
            &mut s.zero_big_sse[c.sch as usize][ctx as usize],
            8,
            zero,
            &crate::z::rates::RATES_W100,
            0x1555,
            &crate::z::rates::RATES_W400,
            &mut s.zb2[c.pnf as usize][c.ahead as usize][c.l1.min(2) as usize][c.ratio as usize]
                [c.oq as usize][c.dq as usize],
            &mut s.zb4,
            &mut s.zbm,
        )
    };
    s.zero_big_hist[c.ch as usize][g1q as usize][hz] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    bit
}

fn code_zero_count1(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    zero: bool,
) -> bool {
    let g1q = c.g1.min(1) + i32::from(c.g1 > 5);
    let l1q = c.l1.min(2) + i32::from(c.l1 > 4);
    let quiet = i32::from(c.k > 1 && c.zrun >= 2);
    let slim_quiet = i32::from(c.k > 0 && ls.up_left == 0 && c.g1 == 0);
    let hz = usize::from(c.zrun >= 2);
    let hs = c.scf.min(1) as usize;
    let hb = u32::from(s.zero_c1_hist[c.ch as usize][hz][hs]);
    let zeros = (hb & 1)
        + u32::from((hb & 3) == 3)
        + u32::from((hb & 7) == 7)
        + u32::from((hb & 0xf) == 0xf)
        + u32::from((hb & 0x1f) == 0x1f);
    let mut ctx = l1q;
    ctx = ctx * 3 + g1q;
    ctx = ctx * 2 + i32::from(c.zrun >= 2);
    ctx = ctx * 2 + quiet;
    ctx = ctx * 6 + zeros as i32;
    ctx = ctx * 2 + c.c1table;
    let bit = if c.opt & MP3Z_SLIM != 0 {
        return code_bit(
            rc,
            &mut s.sl_zc[och3(c) as usize]
                [(i32::from(c.zrun >= 2) + i32::from(c.zrun >= 3)) as usize][slim_quiet as usize]
                [c.c1table as usize][c.scf.min(2) as usize][c.g2.min(3) as usize],
            zero,
            &crate::z::rates::RATES_W200,
            64,
        );
    } else {
        sse_code_opt(
            c,
            rc,
            &mut s.zero_c1_ctr[((c.k / 2) >> c.kq) as usize][c.scf.min(2) as usize],
            &mut s.zero_c1_sse[c.sch as usize][ctx as usize],
            8,
            zero,
            &crate::z::rates::RATES_W100,
            0xccc,
            &crate::z::rates::RATES_W200,
            &mut s.zc2[c.pnf as usize][c.ahead as usize][c.l1.min(2) as usize][c.ratio as usize]
                [c.oq as usize][c.dq as usize],
            &mut s.zc4,
            &mut s.zcm,
        )
    };
    s.zero_c1_hist[c.ch as usize][hz][hs] = (hb as u8).wrapping_mul(2).wrapping_add(bit as u8);
    bit
}

fn code_is_one(s: &mut CoefSub, c: &LineCtx, ls: &LineState, rc: &mut Rc<'_>, one: bool) -> bool {
    let up_big = i32::from(ls.up_left.abs() > 2);
    let hg = usize::from(c.g1 > 1) + usize::from(c.g1 > 2);
    let hb = s.one_hist[c.ch as usize][hg];
    let mut ctx = c.l1.min(4) + i32::from(c.l1 > 6);
    ctx = ctx * 5 + c.g1.min(4);
    ctx = ctx * 2 + up_big;
    ctx = ctx * 8 + i32::from(hb & 7);
    ctx = ctx * 2 + i32::from(c.k > 64);
    let mut ci = (if c.k > 60 { (c.k >> 1) + 30 } else { c.k }) >> c.kq;
    ci = ci * 4 + c.scf.min(3);
    ci = ci * 3 + i32::from(c.g2 > 2) + i32::from(c.g2 > 4);
    ci = ci * 2 + i32::from(c.l2 > 2);
    ci = ci * 2 + i32::from(c.l3 > 2);
    let bit = if c.opt & MP3Z_SLIM != 0 {
        code_bit(
            rc,
            &mut s.sl_one[((c.k / 4) >> c.kq) as usize][(hb & 7) as usize][och3(c) as usize]
                [(i32::from(c.g2 > 2) + i32::from(c.g2 > 4)) as usize],
            one,
            &crate::z::rates::RATES_W200,
            256,
        )
    } else {
        sse_code_opt(
            c,
            rc,
            &mut s.one_ctr[ci as usize],
            &mut s.one_sse[c.sch as usize][ctx as usize],
            5,
            one,
            &crate::z::rates::RATES_W45,
            if c.k > 60 { 0x1555 } else { 0xccc },
            &crate::z::rates::RATES_W350,
            &mut s.on2[c.pnf as usize][c.l1.min(3) as usize][c.ahead as usize][c.ratio as usize]
                [c.dq as usize],
            &mut s.on4,
            &mut s.onm,
        )
    };
    s.one_hist[c.ch as usize][hg] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    bit
}

fn code_sign_of_one(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    sign: bool,
) -> bool {
    let k = c.k;
    let q1 = ls.prev[0];
    let h = s.sign_hist[k as usize];
    let h1 = (h & 1) as i32;
    let g1z = c.g1 == 0;
    let mut around = i32::from(g1z);
    around = around * 2 + h1;
    around = around * 2 + i32::from(q1 == 0);
    around = around * 2 + i32::from(q1 < 0);
    let hb = s.sign1_hist[c.ch as usize][around as usize];
    let mut ctx = line_zone(k) + i32::from(k >= ls.nz1);
    ctx = ctx * 2 + i32::from(g1z);
    ctx = ctx * 2 + h1;
    ctx = ctx * 4 + i32::from(hb & 3);
    let mut ci = (h & 0x1ff) as i32;
    ci = ci * 2 + i32::from(k < ls.nz1);
    ci = ci * 2 + c.ch;
    ci = ci * 3 + i32::from(c.g2 > 0) + i32::from(c.g2 > 1);
    let bit = if c.opt & MP3Z_SLIM != 0 {
        return code_bit(
            rc,
            &mut s.sl_s1[if c.ch == 1 { sgn3(c.o) } else { 0 } as usize][line_zone(k) as usize],
            sign,
            &crate::z::rates::RATES_W400,
            16,
        );
    } else if c.opt & MP3Z_SMIX != 0 {
        let os = sgn3(c.o);
        sse_code_mix(
            rc,
            &mut s.sign1_ctr[ci as usize],
            &mut s.sign1_sse[c.ssch as usize][ctx as usize],
            6,
            sign,
            &crate::z::rates::RATES_W999,
            0x1c71,
            &crate::z::rates::RATES_W175,
            &mut s.sg2[c.ch as usize][c.ms as usize][os as usize][usize::from(c.o.abs() == 1)]
                [sgn3(q1) as usize][sgn3(s.prev_gr[0][k as usize]) as usize][0],
            &crate::z::rates::RATES_W250,
            &mut s.sgm[c.ch as usize][c.ms as usize][os as usize][0],
        )
    } else {
        sse_code_bit(
            rc,
            &mut s.sign1_ctr[ci as usize],
            &mut s.sign1_sse[c.ssch as usize][ctx as usize],
            6,
            sign,
            &crate::z::rates::RATES_W999,
            0x1c71,
            &crate::z::rates::RATES_W175,
        )
    };
    s.sign1_hist[c.ch as usize][around as usize] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    bit
}

fn mag_estimate(c: &LineCtx, s: &CoefSub) -> i32 {
    (c.g1 * 12 + c.g2 * 6 + s.avg_mag[c.k as usize] * 5) / 53
}

fn mag_bits(est: i32) -> i32 {
    (ilog((((est * 462) >> 8).max(2) - 1) as u32) + 1).min(9)
}

fn code_is_two(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    nbits: i32,
    two: bool,
) -> bool {
    let k = c.k;
    let l1 = c.l1;
    let hg = c.g1.min(5) as usize;
    let hb = s.two_hist[c.ch as usize][hg];
    let onset = i32::from(l1 > ((ls.est as u32 * 0x234) >> 8) as i32);
    let mut si = c.sfb;
    si = si * 4 + i32::from(hb & 3);
    si = si * 7 + c.scf.min(6);
    let mut ci = i32::from(c.g1 > 1) + i32::from(c.g1 > 2) + i32::from(c.g1 > 4);
    ci = ci * 2 + i32::from(c.g2 > 2);
    ci = ci * 2 + i32::from(c.g3 > 2);
    ci = ci * 2 + i32::from(s.two_last[k as usize]);
    ci = ci * 2 + onset;
    ci = ci * 4 + i32::from(l1 > 1) + i32::from(l1 > 2) + i32::from(l1 > 3);
    ci = ci * 2 + i32::from(c.l2 > 2);
    ci = ci * 2 + i32::from(c.l3 > 2);
    ci = ci * 6 + (nbits - 2).min(5);
    ci = ci * 2 + c.ch;
    let bit = if c.opt & MP3Z_SLIM != 0 {
        let b = code_bit(
            rc,
            &mut s.sl_two[(nbits - 2).min(7) as usize][(hb & 7) as usize][q8(l1) as usize]
                [c.ch as usize],
            two,
            &crate::z::rates::RATES_W200,
            256,
        );
        s.two_hist[c.ch as usize][hg] = hb.wrapping_mul(2).wrapping_add(b as u8);
        return b;
    } else {
        sse_code_opt(
            c,
            rc,
            &mut s.two_ctr[ci as usize],
            &mut s.two_sse[c.sch as usize][si as usize],
            5,
            two,
            if c.k > 60 {
                &crate::z::rates::RATES_W200
            } else {
                &crate::z::rates::RATES_W150
            },
            0xccc,
            &crate::z::rates::RATES_W512,
            &mut s.tw2[c.pnq as usize][q8(l1) as usize][c.ratio as usize]
                [(nbits - 2).min(7) as usize],
            &mut s.tw4,
            &mut s.twm,
        )
    };
    s.two_hist[c.ch as usize][hg] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    s.two_last[k as usize] = bit as u8;
    bit
}

fn code_is_three(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    nbits: i32,
    three: bool,
) -> bool {
    let k = c.k;
    let l1 = c.l1;
    let hg = c.g1.min(4) as usize;
    let hb = s.three_hist[c.ch as usize][hg];
    let onset = i32::from(l1 > ((ls.est as u32 * 0x29a) >> 8) as i32);
    let mut si = c.sfb / 2;
    si = si * 4 + i32::from(hb & 3);
    si = si * 5 + c.scf.min(4);
    let mut ci = i32::from(c.g1 > 2) + i32::from(c.g1 > 4);
    ci = ci * 2 + i32::from(c.g2 > 4);
    ci = ci * 2 + i32::from(s.three_last[k as usize]);
    ci = ci * 2 + onset;
    ci = ci * 3 + i32::from(l1 > 2) + i32::from(l1 > 4);
    ci = ci * 2 + i32::from(c.l2 > 2);
    ci = ci * 2 + i32::from(c.l3 > 2);
    ci = ci * 6 + (nbits - 2).min(5);
    ci = ci * 2 + c.ch;
    let bit = if c.opt & MP3Z_SLIM != 0 {
        return code_bit(
            rc,
            &mut s.sl_th[(nbits - 2).min(7) as usize][q8(l1) as usize][q8(c.g1) as usize]
                [c.ch as usize],
            three,
            &crate::z::rates::RATES_W200,
            256,
        );
    } else {
        sse_code_opt(
            c,
            rc,
            &mut s.three_ctr[ci as usize],
            &mut s.three_sse[c.sch as usize][si as usize],
            5,
            three,
            &crate::z::rates::RATES_W200,
            0x924,
            &crate::z::rates::RATES_W400,
            &mut s.th2[c.pnq as usize][q8(l1) as usize][c.ratio as usize]
                [(nbits - 2).min(7) as usize],
            &mut s.th4,
            &mut s.thm,
        )
    };
    s.three_hist[c.ch as usize][hg] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    s.three_last[k as usize] = bit as u8;
    bit
}

fn code_mix2(
    rc: &mut Rc<'_>,
    c1: &mut Ctr,
    c2: &mut Ctr,
    x: &mut Mix2,
    bit: bool,
    r1: &[u16],
    r2: &[u16],
) -> bool {
    let bit = mix_code(rc, u32::from(c1.p), c2.p, x, bit);
    counter_update(c1, bit, r1, ZC_BIAS2);
    counter_update(c2, bit, r2, ZC_BIAS2);
    bit
}

fn code_mixn(rc: &mut Rc<'_>, c1: &mut Ctr, cs: &mut [&mut Ctr], x: &mut MixN, bit: bool) -> bool {
    let mut cps = [0u16; ZC_MIXN];
    for (i, c) in cs.iter().enumerate() {
        cps[i] = c.p;
    }
    let bit = mixn_code(rc, u32::from(c1.p), &cps, cs.len(), x, bit);
    counter_update(c1, bit, &crate::z::rates::RATES_W200, ZC_BIAS2);
    for c in cs.iter_mut() {
        counter_update(c, bit, &crate::z::rates::RATES_W200, ZC_BIAS2);
    }
    bit
}

fn bl9(v: i32) -> i32 {
    ilog(v.max(0) as u32).min(9)
}

fn against(v: i32, p: i32, i: i32) -> i32 {
    let q = p >> (i + 1);
    if v < q {
        0
    } else if v > q {
        3
    } else {
        1 + ((p >> i) & 1)
    }
}

fn code_mag_zc(s: &mut CoefSub, c: &LineCtx, rc: &mut Rc<'_>, nbits: i32, ax: i32) -> i32 {
    let ch = c.ch as usize;
    let mut n = 3;
    let b1 = bl9(c.l1);
    let bp = bl9(c.pn);
    let b2 = bl9(c.l2.max(c.l3));
    let ao = if c.ch != 0 { c.o.abs() } else { c.g1 };
    let bo = 1 + bl9(if c.ch != 0 { ao } else { c.g2 });
    let want = ilog(ax as u32);
    while n < 14 {
        let st = (n - 3) as usize;
        let bit = if c.opt & MP3Z_MIX4 != 0 {
            let mut cs: [&mut Ctr; 2] = [
                &mut s.mg2[ch][st][bp as usize][b2 as usize][c.ratio as usize],
                &mut s.mo1[ch][st][bo as usize],
            ];
            code_mixn(
                rc,
                &mut s.mg1[ch][st][nbits as usize][b1 as usize],
                &mut cs,
                &mut s.mgx[ch][st][bp as usize],
                want > n,
            )
        } else {
            code_mix2(
                rc,
                &mut s.mg1[ch][st][nbits as usize][b1 as usize],
                &mut s.mg2[ch][st][bp as usize][b2 as usize][c.ratio as usize],
                &mut s.mgm[ch][st][bp as usize],
                want > n,
                &crate::z::rates::RATES_W200,
                &crate::z::rates::RATES_W200,
            )
        };
        if !bit {
            break;
        }
        n += 1;
    }
    let mut v = 1;
    for i in (0..=(n - 2)).rev() {
        let mut bit = (ax >> i) & 1 != 0;
        if c.opt & MP3Z_MIX4 != 0 {
            let mut cs: [&mut Ctr; 2] = [
                &mut s.mt2[ch][n as usize][i as usize][against(v, c.pn, i) as usize],
                &mut s.mto[ch][n as usize][i as usize][(1 + against(v, ao, i)) as usize],
            ];
            bit = code_mixn(
                rc,
                &mut s.mt1[ch][n as usize][i as usize][against(v, c.l1, i) as usize],
                &mut cs,
                &mut s.mtx[ch][n as usize][i as usize],
                bit,
            );
        } else {
            bit = code_mix2(
                rc,
                &mut s.mt1[ch][n as usize][i as usize][against(v, c.l1, i) as usize],
                &mut s.mt2[ch][n as usize][i as usize][against(v, c.pn, i) as usize],
                &mut s.mtm[ch][n as usize][i as usize],
                bit,
                &crate::z::rates::RATES_W200,
                &crate::z::rates::RATES_W200,
            );
        }
        v = v * 2 + i32::from(bit);
    }
    v.min(MAG_MAX)
}

fn code_mag_fast(s: &mut CoefSub, c: &LineCtx, rc: &mut Rc<'_>, nbits: i32, ax: i32) -> i32 {
    let ch = c.ch as usize;
    let mut n = 3;
    let b1 = bl9(c.l1);
    let bg = bl9(c.g1);
    let b2 = bl9(c.l2.max(c.l3));
    let want = ilog(ax as u32);
    while n < 14 {
        let stop = if c.opt & MP3Z_SLIM != 0 {
            !code_bit(
                rc,
                &mut s.sl_mag[(nbits - 2).min(7) as usize][(n - 3) as usize][b1 as usize]
                    [bg as usize][ch],
                want > n,
                &crate::z::rates::RATES_W400,
                256,
            )
        } else {
            !sse_code_bit(
                rc,
                &mut s.mf1[ch][(n - 3) as usize][nbits as usize][b1 as usize][bg as usize],
                &mut s.mfs[ch][(n - 3) as usize][b2 as usize],
                5,
                want > n,
                &crate::z::rates::RATES_W200,
                0x800,
                &crate::z::rates::RATES_W400,
            )
        };
        if stop {
            break;
        }
        n += 1;
    }
    let mut v = 1;
    for i in (0..=(n - 2)).rev() {
        let mut bit = (ax >> i) & 1 != 0;
        if i >= n - 1 - MAGF_MANT {
            bit = code_bit(
                rc,
                &mut s.mt1[ch][n as usize][i as usize][against(v, c.l1, i) as usize],
                bit,
                &crate::z::rates::RATES_W200,
                ZC_BIAS2,
            );
        } else {
            bit = rc.rc_bit(0x4000, bit);
        }
        v = v * 2 + i32::from(bit);
    }
    v.min(MAG_MAX)
}

fn code_magnitude(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    nbits: i32,
    ax: i32,
) -> i32 {
    if code_is_two(s, c, ls, rc, nbits, ax == 2) {
        return 2;
    }
    if code_is_three(s, c, ls, rc, nbits, ax == 3) {
        return 3;
    }
    if c.opt & MP3Z_MAG != 0 {
        code_mag_zc(s, c, rc, nbits, ax)
    } else {
        code_mag_fast(s, c, rc, nbits, ax)
    }
}

fn code_sign_of_big(
    s: &mut CoefSub,
    c: &LineCtx,
    ls: &LineState,
    rc: &mut Rc<'_>,
    mag: i32,
    sign: bool,
) -> bool {
    let k = c.k;
    let q1 = ls.prev[0];
    let q2 = ls.prev[1];
    let h = s.sign_hist[k as usize];
    let mut around = i32::from(c.g1 == 0);
    around = around * 2 + (h & 1) as i32;
    around = around * 2 + i32::from(q1 == 0);
    around = around * 2 + i32::from(q1 < 0);
    around = around * 2 + i32::from(q2 < 0);
    let hb = s.sign2_hist[c.ch as usize][around as usize];
    let mut ctx = i32::from(c.g1 > 0) + i32::from(c.g1 > 1) + i32::from(c.g1 > 4);
    ctx = ctx * 4 + (h & 3) as i32;
    ctx = ctx * 5 + line_zone(k);
    ctx = ctx * 4 + i32::from(hb & 3);
    let mut ci = (h & 0x7ff) as i32;
    ci = ci * 2 + c.ch;
    ci = ci * 2 + i32::from(mag > 16);
    ci = ci * 3 + i32::from(c.g2 > 0) + i32::from(c.g2 > 2);
    let bit = if c.opt & MP3Z_SLIM != 0 {
        return code_bit(
            rc,
            &mut s.sl_s2[if c.ch == 1 { sgn3(c.o) } else { 0 } as usize][c.sfb as usize]
                [(h & 3) as usize],
            sign,
            &crate::z::rates::RATES_W45,
            64,
        );
    } else if c.opt & MP3Z_SMIX != 0 {
        let os = sgn3(c.o);
        sse_code_mix(
            rc,
            &mut s.sign2_ctr[ci as usize],
            &mut s.sign2_sse[c.ssch as usize][ctx as usize],
            7,
            sign,
            &crate::z::rates::RATES_W120,
            0x1000,
            &crate::z::rates::RATES_W250,
            &mut s.sg2[c.ch as usize][c.ms as usize][os as usize][usize::from(c.o.abs() == mag)]
                [sgn3(q1) as usize][sgn3(s.prev_gr[0][k as usize]) as usize][1],
            &crate::z::rates::RATES_W250,
            &mut s.sgm[c.ch as usize][c.ms as usize][os as usize][1],
        )
    } else {
        sse_code_bit(
            rc,
            &mut s.sign2_ctr[ci as usize],
            &mut s.sign2_sse[c.ssch as usize][ctx as usize],
            7,
            sign,
            &crate::z::rates::RATES_W120,
            0x1000,
            &crate::z::rates::RATES_W250,
        )
    };
    s.sign2_hist[c.ch as usize][around as usize] = hb.wrapping_mul(2).wrapping_add(bit as u8);
    bit
}

fn code_value(s: &mut CoefSub, ls: &mut LineState, rc: &mut Rc<'_>, c: &LineCtx, x: i32) -> i32 {
    let k = c.k;
    let ax = x.abs();
    let mut sign = x < 0;
    let nz = ls.nz;
    let nz1 = ls.nz1;
    if k != nz - 1 && k != nz1 - 1 {
        let zero = if k < nz1 {
            code_zero_big(s, c, ls, rc, x == 0)
        } else {
            code_zero_count1(s, c, ls, rc, x == 0)
        };
        if zero {
            return 0;
        }
    }
    let mag;
    if k != nz1 - 1 && (k >= nz1 || code_is_one(s, c, ls, rc, ax == 1)) {
        mag = 1;
        sign = code_sign_of_one(s, c, ls, rc, sign);
    } else {
        let est = mag_estimate(c, s);
        mag = code_magnitude(s, c, ls, rc, mag_bits(est), ax);
        sign = code_sign_of_big(s, c, ls, rc, mag, sign);
        s.avg_mag[k as usize] = s.avg_mag[k as usize] * 6 / 7 + mag;
        ls.est = est;
    }
    if sign {
        -mag
    } else {
        mag
    }
}

#[allow(clippy::too_many_arguments)]
fn code_nz_tree(
    rc: &mut Rc<'_>,
    nodes: &mut [Ctr],
    sse: &mut [[[SseNode; 6]; 4]],
    hist: &mut [u8],
    val: i32,
    lo: i32,
    bias: u32,
    sse_rates: &[u16],
    mut t2: Option<&mut [Ctr]>,
    mx: &mut [Mix2],
) -> i32 {
    let mut v = 0u32;
    for i in (0..10).rev() {
        let mut bit = tree_forced_bit(v, i, lo, NLINES as i32 + 1);
        if bit < 0 {
            let node = ((v + NZ_TREE_ROOT) >> (i + 1)) as usize;
            let h = usize::from(hist[node] & 3);
            let bitb = if let Some(t) = t2.as_deref_mut() {
                sse_code_mix(
                    rc,
                    &mut nodes[node],
                    &mut sse[node][h],
                    5,
                    (val as u32 >> i) & 1 != 0,
                    &crate::z::rates::RATES_W20,
                    bias,
                    sse_rates,
                    &mut t[node],
                    &crate::z::rates::RATES_W40,
                    &mut mx[i as usize],
                )
            } else {
                sse_code_bit(
                    rc,
                    &mut nodes[node],
                    &mut sse[node][h],
                    5,
                    (val as u32 >> i) & 1 != 0,
                    &crate::z::rates::RATES_W20,
                    bias,
                    sse_rates,
                )
            };
            bit = i32::from(bitb);
            hist[node] = hist[node].wrapping_mul(2).wrapping_add(bitb as u8);
        }
        v |= (bit as u32) << i;
    }
    v as i32
}

fn code_big_values(cm: &mut CoefModel, rc: &mut Rc<'_>, nz1: i32, nz: i32, bv: i32) -> i32 {
    let est = (nz1 + 1) / 2;
    let lim = ((nz + 1) / 2).min(est + 2);
    if code_bit(
        rc,
        &mut cm.bv_escape,
        bv < est || bv > lim,
        &crate::z::rates::RATES_W999,
        16,
    ) {
        return code_tree_lt(
            rc,
            &mut cm.bv_tree,
            9,
            bv as u32,
            BV_MAX + 1,
            &crate::z::rates::RATES_W250,
            32,
        ) as i32;
    }
    let mut est = est;
    for c in cm.bv_is_est.iter_mut() {
        if est >= lim {
            break;
        }
        if code_bit(rc, c, bv == est, &crate::z::rates::RATES_W250, 32) {
            break;
        }
        est += 1;
    }
    est
}

fn code_extent(
    cm: &mut CoefModel,
    zc: &mut ZcState,
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    ls: &mut LineState,
    gr: usize,
    ch: usize,
) {
    let coef = &frame.coef[gr][ch];
    let mut nz = NLINES as i32;
    while nz > 0 && coef[(nz - 1) as usize] == 0 {
        nz -= 1;
    }
    let mut nz1 = nz;
    while nz1 > 0 && coef[(nz1 - 1) as usize].unsigned_abs() <= 1 {
        nz1 -= 1;
    }
    let cls = ls.cls as usize;
    let ext = zc.opt & MP3Z_EXT != 0;
    if !zc.nz_ready[cls] {
        counters_init_rows(ctrs!(cm.nz1_tree[cls]), NZ_CTX, zc.nzshift);
        counters_init_rows(ctrs!(cm.nz_tree[cls]), NZ_CTX, zc.nzshift);
        sse_init(sses!(cm.nz1_sse[cls]), 5);
        sse_init(sses!(cm.nz_sse[cls]), 5);
        zc.nz_ready[cls] = true;
    }
    if ext {
        let r1 = (zc.nz1_prev[ch] / 16) as usize;
        let r = (zc.nz_prev[ch] / 16) as usize;
        if zc.ext_ready[ch][0] >> r1 & 1 == 0 {
            counters_init(ctrs!(zc.nz1_2[ch][r1]));
            zc.ext_ready[ch][0] |= 1u64 << r1;
        }
        if zc.ext_ready[ch][1] >> r & 1 == 0 {
            counters_init(ctrs!(zc.nz_2[ch][r]));
            zc.ext_ready[ch][1] |= 1u64 << r;
        }
    }
    let row1 = ((cm.prev_nz1[cls] / 48) >> zc.nzshift) as usize;
    let row = ((cm.prev_nz[cls] / 48) >> zc.nzshift) as usize;
    let r1 = (zc.nz1_prev[ch] / 16) as usize;
    let r = (zc.nz_prev[ch] / 16) as usize;
    let nz1_new = {
        let t2 = if ext {
            Some(&mut zc.nz1_2[ch][r1][..])
        } else {
            None
        };
        code_nz_tree(
            rc,
            &mut cm.nz1_tree[cls][row1],
            &mut cm.nz1_sse[cls],
            &mut cm.nz1_hist[cls],
            nz1,
            -1,
            0x1364,
            &crate::z::rates::RATES_W120,
            t2,
            &mut zc.nzm[0],
        )
    };
    let nz_new = {
        let t2 = if ext {
            Some(&mut zc.nz_2[ch][r][..])
        } else {
            None
        };
        code_nz_tree(
            rc,
            &mut cm.nz_tree[cls][row],
            &mut cm.nz_sse[cls],
            &mut cm.nz_hist[cls],
            nz,
            nz1_new - 1,
            0x1000,
            &crate::z::rates::RATES_W150,
            t2,
            &mut zc.nzm[1],
        )
    };
    cm.prev_nz[cls] = nz_new;
    cm.prev_nz1[cls] = nz1_new;
    ls.nz = nz_new;
    ls.nz1 = nz1_new;
    zc.nz_prev[ch] = nz_new;
    zc.nz1_prev[ch] = nz1_new;
    let bv = frame.gr[gr][ch].big_values;
    frame.gr[gr][ch].big_values = code_big_values(cm, rc, nz1_new, nz_new, bv);
}

fn repeat_extent(
    cm: &mut CoefModel,
    zc: &mut ZcState,
    frame: &mut Mp3Frame,
    ls: &mut [LineState; 2],
    gr: usize,
) {
    let cls = ls[1].cls as usize;
    frame.gr[gr][1].big_values = frame.gr[gr][0].big_values;
    ls[1].nz = ls[0].nz;
    ls[1].nz1 = ls[0].nz1;
    cm.prev_nz[cls] = ls[1].nz;
    cm.prev_nz1[cls] = ls[1].nz1;
    zc.nz_prev[1] = ls[1].nz;
    zc.nz1_prev[1] = ls[1].nz1;
}

fn repeat_lines(s: &mut CoefSub, ls: &mut LineState, frame: &mut Mp3Frame, gr: usize) {
    frame.coef[gr][1] = frame.coef[gr][0];
    for k in 0..NLINES {
        let x = i32::from(frame.coef[gr][1][k]);
        if (k as i32) < ls.nz {
            if x.abs() >= 2 {
                s.avg_mag[k] = s.avg_mag[k] * 6 / 7 + x.abs();
            }
            record_line(s, ls, k as i32, x);
        } else {
            push_granule(s, k as i32, 0);
        }
        s.prev_st[k] = ls.st[k];
    }
}

fn best_table(coef: &[i16], lo: i32, hi: i32) -> i32 {
    let mut mx = 0i32;
    let mut k = lo;
    while k < hi {
        mx = mx.max(i32::from(coef[k as usize]).abs());
        k += 1;
    }
    if mx >= 16 {
        mx = ilog((mx - 15) as u32) + 15;
    }
    let c = &HUFF_CANDIDATES[mx as usize];
    let b0 = pair_bits_table(c[0] as usize);
    let b1 = pair_bits_table(c[1] as usize);
    let b2 = pair_bits_table(c[2] as usize);
    let mut sum = [0i32; 3];
    let mut k = lo;
    while k < hi {
        let q = pair_index(coef[k as usize], coef[k as usize + 1]);
        sum[0] += i32::from(b0[q]);
        sum[1] += i32::from(b1[q]);
        sum[2] += i32::from(b2[q]);
        k += 2;
    }
    let mut best = 99999;
    let mut sel = 0;
    for i in 0..3 {
        let tab = i32::from(c[i]);
        if tab == 0 {
            break;
        }
        if tab == 4 || tab == 14 {
            sum[i] = 0;
        }
        if sum[i] < best {
            best = sum[i];
            sel = tab;
        }
    }
    sel
}

fn code_region_counts(
    cm: &mut CoefModel,
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    gr: usize,
    ch: usize,
) {
    let g = &mut frame.gr[gr][ch];
    if g.window_switching != 0 {
        let lsf_short = hdr_mpeg1(frame.header) == 0 && g.block_type == BLOCK_SHORT;
        g.region0_count = if lsf_short {
            WS_REGION0_SHORT
        } else {
            WS_REGION0
        };
        g.region1_count = WS_REGION1;
    } else if zc.opt & MP3Z_EXT != 0 {
        let bound = long_band_bounds(frame.header);
        let mut b = 0usize;
        while b < 22 && i32::from(bound[b + 1]) <= g.big_values * 2 {
            b += 1;
        }
        g.region0_count = tree_mix(
            rc,
            &mut cm.region0[ch],
            &mut zc.r0_2[b],
            &mut zc.rm[0],
            4,
            g.region0_count as u32,
            16,
            &crate::z::rates::RATES_W20,
            16,
            &crate::z::rates::RATES_W20,
        ) as i32;
        g.region1_count = tree_mix(
            rc,
            &mut cm.region1[g.region0_count as usize][ch],
            &mut zc.r1_2[b][g.region0_count as usize],
            &mut zc.rm[1],
            3,
            g.region1_count as u32,
            8,
            &crate::z::rates::RATES_W28,
            16,
            &crate::z::rates::RATES_W20,
        ) as i32;
    } else {
        g.region0_count = code_tree_lt(
            rc,
            &mut cm.region0[ch],
            4,
            g.region0_count as u32,
            16,
            &crate::z::rates::RATES_W20,
            16,
        ) as i32;
        g.region1_count = code_tree_lt(
            rc,
            &mut cm.region1[g.region0_count as usize][ch],
            3,
            g.region1_count as u32,
            8,
            &crate::z::rates::RATES_W28,
            16,
        ) as i32;
    }
}

fn code_regions(
    cm: &mut CoefModel,
    frame: &mut Mp3Frame,
    rc: &mut Rc<'_>,
    zc: &mut ZcState,
    gr: usize,
    ch: usize,
) {
    code_region_counts(cm, frame, rc, zc, gr, ch);
    let r = granule_regions(frame.header, &frame.gr[gr][ch]);
    let start = [0, r.end0, r.end1, r.big_end];
    let nreg = 3 - frame.gr[gr][ch].window_switching;
    for j in 0..nreg as usize {
        let sel = best_table(&frame.coef[gr][ch], start[j], start[j + 1]);
        let v = frame.gr[gr][ch].table_select[j];
        let got = code_tree_lt(
            rc,
            &mut cm.table_select[sel as usize][j],
            5,
            v as u32,
            32,
            &crate::z::rates::RATES_W20,
            2,
        );
        frame.gr[gr][ch].table_select[j] = got as i32;
    }
}

fn coef_class(header: u32, ch: usize, short_blocks: bool) -> i32 {
    let short = i32::from(short_blocks);
    if hdr_mode(header) == 1 {
        let ext = hdr_mode_ext(header);
        if ext == 2 {
            return short + if ch == 1 { 6 } else { 0 };
        }
        if ext != 0 {
            return short * 2 + ch as i32 + 2;
        }
    }
    short
}

fn tree_forced_bit(prefix: u32, i: i32, lo: i32, hi: i32) -> i32 {
    let half = 1u32 << i;
    if (prefix as i32 + half as i32 - 1) <= lo {
        1
    } else if (prefix as i32 + half as i32) >= hi {
        0
    } else {
        -1
    }
}
