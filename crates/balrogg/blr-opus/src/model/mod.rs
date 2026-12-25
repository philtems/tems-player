#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::if_same_then_else,
    clippy::identity_op,
    clippy::needless_late_init,
    clippy::unnecessary_cast,
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::manual_memcpy
)]
#![allow(missing_docs)]
// SPDX-License-Identifier: GPL-3.0-only

//! balrogg's Opus model layer (`src/opus/op.c`, `ctx.c`, `energy.c`,
//! `site.c`, `pvq.c`).
//!
//! The model consumes the operation stream produced by the instrumented
//! libopus decoder and produces (or consumes) the matching archive bits.
//! This implementation currently covers the configurations without the
//! side/ACM/`oz` enhancements: the base adaptive context model, the energy
//! predictors and the flat PVQ tree.

pub mod acm;
pub mod comment;
pub mod core;
pub mod cwrs;
pub mod frame;
mod opa;
mod oz;
pub mod rc;
pub mod sc;

use crate::celt::context::CeltContext;
use crate::hooks::Model;
use crate::trace::{Op, OpKind};
use core::Core;
use cwrs::Cw;

// ---------------------------------------------------------------- configs

/// First configuration id (`OM_CFG0`).
pub const OM_CFG0: u16 = 200;
/// Number of stream classes (`OC_N`).
pub const OC_N: usize = 7;

const OF_THPRI: u32 = 0x0000_0002;
const OF_THCTX: u32 = 0x0000_0004;
const OF_TH1: u32 = 0x0000_0008;
const OF_COARSE: u32 = 0x0000_0010;
const OF_FINE: u32 = 0x0000_0020;
const OF_SIDE: u32 = 0x0000_0040;
const OF_HEAD: u32 = 0x0000_0080;
const OF_COUNT: u32 = 0x0000_0100;
const OF_TAGS: u32 = 0x0000_0200;
const OF_SPRI: u32 = 0x0000_0400;
const OF_RATE: u32 = 0x0000_0800;
const OF_FTRANS: u32 = 0x0000_1000;
const OF_MIXR: u32 = 0x0000_2000;
const OF_LM0: u32 = 0x0000_4000;
const OF_SCOARSE: u32 = 0x0000_8000;
const OF_SLOGP: u32 = 0x0001_0000;
const OF_THKP1: u32 = 0x0002_0000;
const OF_ACMX: u32 = 0x0008_0000;
const OF_ACMQ: u32 = 0x0010_0000;
const OF_ACML: u32 = 0x0020_0000;
const OF_ACMN: u32 = 0x0080_0000;
const OF_ACMW: u32 = 0x0200_0000;
const OF_ACMF: u32 = 0x0400_0000;
const OF_ACMG: u32 = 0x0004_0000;
const OF_ACMP: u32 = 0xF800_0000;
const OF_ACMP1: u32 = 0x0800_0000;

/// One codec configuration (`ocfg`).
#[derive(Debug, Clone, Copy)]
pub struct Cfg {
    /// Feature flags.
    pub feat: u32,
    /// Model level.
    pub lev: u8,
    /// PVQ mix split.
    pub mix: u8,
    /// PVQ blend toggle.
    pub blend: u8,
    /// Side-context toggle.
    pub side: u8,
    /// PVQ search maximum.
    pub smax: u8,
    /// PVQ extended mode.
    pub ext: u8,
    /// PVQ lambda.
    pub lam: u8,
    /// PVQ high threshold.
    pub hi: u8,
    /// Rate action.
    pub act: u8,
    /// ACM toggle.
    pub acm: u8,
    /// Disable dynamic estimation.
    pub nodyn: u8,
    /// `oz` mode.
    pub oz: u8,
}

const fn c(
    feat: u32,
    lev: u8,
    mix: u8,
    blend: u8,
    side: u8,
    smax: u8,
    ext: u8,
    lam: u8,
    hi: u8,
    act: u8,
    acm: u8,
    nodyn: u8,
    oz: u8,
) -> Cfg {
    Cfg {
        feat,
        lev,
        mix,
        blend,
        side,
        smax,
        ext,
        lam,
        hi,
        act,
        acm,
        nodyn,
        oz,
    }
}

const F1: u32 = 0;
const FA: u32 = 0x03FF;
const FB: u32 = FA & !OF_TH1;
const FR: u32 = FB | OF_RATE | OF_LM0;
const FS: u32 = FR | OF_SPRI;
const FN: u32 = FS | OF_FTRANS;
const FAS: u32 = FA | OF_RATE | OF_SPRI | OF_LM0;
const FASM: u32 = FAS | OF_MIXR;
const FASC: u32 = FASM | OF_SCOARSE;
const FNC: u32 = FN | OF_TH1 | OF_MIXR | OF_SCOARSE;
const FASL: u32 = FASC | OF_SLOGP;
const FNL: u32 = FNC | OF_SLOGP;
const FASK: u32 = FASL | OF_THKP1;
const FNK: u32 = FNL | OF_THKP1;

const fn flat(f: u32, d: u8) -> Cfg {
    c(f, d, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
}
const fn tree(f: u32, m: u8, bl: u8, sd: u8) -> Cfg {
    c(f, 7, m, bl, sd, 0, 0, 0, 0, 0, 0, 0, 0)
}
const fn sidec(f: u32, d: u8) -> Cfg {
    c(f, d, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0)
}
const fn fz(d: u8) -> Cfg {
    c(
        OF_HEAD | OF_COUNT | OF_TAGS,
        d,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
    )
}
const fn fzt(f: u32, m: u8, bl: u8) -> Cfg {
    c(f, 7, m, bl, 0, 0, 0, 0, 0, 0, 0, 0, 1)
}
const fn treez(f: u32, m: u8, bl: u8) -> Cfg {
    c(f, 7, m, bl, 1, 0, 0, 0, 0, 0, 0, 0, 2)
}
const fn flatn(f: u32) -> Cfg {
    c(f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0)
}
const fn fztl(f: u32) -> Cfg {
    c(f, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3)
}
const fn rule(f: u32, m: u8, sd: u8, smax: u8, ext: u8, lam: u8, hi: u8, act: u8) -> Cfg {
    c(f, 7, m, 1, sd, smax, ext, lam, hi, act, 0, 0, 0)
}
const fn acmc(f: u32) -> Cfg {
    c(FA | f, 6, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0)
}
const fn acmtc(f: u32) -> Cfg {
    c(
        FA | OF_ACMG | OF_RATE | OF_SPRI | OF_MIXR | f,
        7,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
    )
}

const OCFGS: &[(u16, Cfg)] = &[
    (200, flat(F1, 0)),
    (245, flat(FR, 0)),
    (248, flat(FR, 3)),
    (255, flat(FS, 4)),
    (257, flat(FS, 6)),
    (258, flat(FN, 1)),
    (260, flat(FN, 3)),
    (263, flat(FN, 6)),
    (272, tree(FS, 0, 0, 0)),
    (287, tree(FAS, 0, 0, 1)),
    (288, tree(FAS, 0, 1, 1)),
    (295, tree(FASM, 0, 0, 1)),
    (296, tree(FASM, 0, 1, 1)),
    (297, tree(FASM, 1, 1, 1)),
    (298, tree(FASM, 2, 1, 1)),
    (299, tree(FASM, 4, 1, 1)),
    (301, rule(FASM, 2, 1, 4, 0, 1, 4, 20)),
    (322, rule(FASL, 4, 1, 4, 1, 0, 4, 26)),
    (307, tree(FASC, 4, 1, 1)),
    (333, rule(FASK, 1, 1, 0, 0, 0, 2, 20)),
    (335, rule(FASK, 4, 1, 4, 1, 0, 4, 26)),
    (312, sidec(FNC, 2)),
    (313, sidec(FNC, 4)),
    (314, sidec(FNC, 6)),
    (315, tree(FASL, 0, 0, 1)),
    (328, tree(FASK, 0, 0, 1)),
    (330, tree(FASK, 1, 1, 1)),
    (332, tree(FASK, 4, 1, 1)),
    (336, sidec(FNK, 0)),
    (339, sidec(FNK, 6)),
    (342, acmc(OF_ACML | OF_ACMN)),
    (344, acmtc(OF_ACML | OF_ACMN | OF_ACMQ)),
    (348, acmtc(OF_ACML | OF_ACMQ)),
    (357, acmtc(OF_ACMX | OF_ACMW)),
    (358, acmtc(OF_ACMX | OF_ACMW | OF_ACMF)),
    (361, acmtc(OF_ACMX | OF_ACMW | (3 * OF_ACMP1))),
    (362, acmtc(OF_ACMX | OF_ACMW | (4 * OF_ACMP1))),
    (364, acmc(OF_ACMG | OF_ACMW | (3 * OF_ACMP1))),
    (365, flatn(F1)),
    (372, fz(0)),
    (373, fz(1)),
    (374, fz(2)),
    (375, fz(3)),
    (377, fz(5)),
    (378, fz(6)),
    (380, fzt(FASM, 4, 1)),
    (381, treez(FASM, 0, 0)),
    (382, treez(FAS, 0, 1)),
    (383, treez(FASM, 1, 1)),
    (384, treez(FASM, 2, 1)),
    (385, treez(FASM, 4, 1)),
    (386, fztl(FS)),
];

const OLEV: [[u16; OC_N]; 20] = [
    [245, 372, 365, 372, 372, 372, 372],
    [245, 372, 200, 372, 372, 372, 372],
    [258, 372, 200, 373, 372, 372, 372],
    [248, 372, 200, 374, 372, 372, 372],
    [255, 372, 200, 263, 373, 373, 372],
    [257, 372, 258, 272, 374, 374, 295],
    [263, 372, 260, 312, 378, 375, 288],
    [287, 380, 263, 295, 377, 378, 380],
    [295, 380, 336, 315, 386, 378, 330],
    [296, 380, 312, 315, 381, 313, 330],
    [299, 380, 314, 315, 382, 295, 330],
    [307, 380, 339, 297, 383, 328, 330],
    [307, 380, 333, 301, 384, 296, 330],
    [307, 332, 332, 332, 385, 297, 330],
    [307, 332, 335, 332, 332, 298, 332],
    [307, 335, 335, 322, 335, 333, 335],
    [342, 342, 344, 342, 342, 332, 342],
    [342, 348, 344, 344, 342, 335, 348],
    [362, 362, 344, 364, 364, 364, 362],
    [358, 358, 361, 358, 358, 357, 358],
];

/// Look up a configuration id.
pub fn config(id: u16) -> Option<Cfg> {
    OCFGS.iter().find(|(i, _)| *i == id).map(|(_, c)| *c)
}

/// `opus_level_cfg`.
pub fn level_cfg(level: usize, class: usize) -> u16 {
    OLEV[(level - 1).min(19)][class.min(OC_N - 1)] - OM_CFG0
}

/// Whether this implementation can model the configuration.
pub fn supported(id: u16) -> bool {
    match config(id) {
        Some(cfg) => {
            (cfg.acm == 0 || cfg.acm == 1)
                && cfg.oz <= 3
                && (cfg.side == 0 || (cfg.side == 1 && (cfg.ext == 0 || id == 322 || id == 335)))
                && (cfg.lev < 7 || (cfg.lev == 7 && (cfg.ext == 0 || id == 322 || id == 335)))
        }
        None => false,
    }
}

// ---------------------------------------------------------------- model

const NB: usize = 21;
const PM_NI: usize = 8;
const PM_SETS: usize = 4 * 4 * 9 * 4;
const PM_CX: usize = NB * 4 * 4 * 10 * 10 * 4;
const PM_CP: usize = PM_CX + 4 * 4 * 11 * 9 * 2;
const PM_NC: usize = PM_CP + 4 * 4 * 11 * 9 * 2;
const PX_NC: usize = 4 * 4 * 16 * 11 * 2;
const LAPW: i32 = 24;
const LAPN: i32 = 50;

#[derive(Clone, Copy, Default)]
struct TNode {
    tag: u16,
    v: i16,
    qn: u16,
    frame: i32,
}

/// State for one `pvq_blend` call (`blx` in `src/opus/pvq.c`).
struct Blx {
    o: [usize; 3],
    r: [u32; 3],
    nt: usize,
    ix: [usize; 3],
    row: usize,
    ws: i32,
    f: [Vec<u32>; 3],
    cum: [u32; cwrs::CW_N + 3],
}

/// The balrogg Opus model.
pub struct Balrogg {
    cfg: Cfg,
    core: Core,
    decode: bool,
    ctx: CeltContext,

    kp: [(i32, i32, i32); 7],
    th_sc: i32,
    th_inc: i32,

    site_hist: [u8; 73],

    // energy
    en_e: [[i32; NB]; 2],
    en_p: [[i32; NB]; 2],
    en_acc: [i32; 2],
    en_frame: i32,
    dn_est: [u8; NB],
    dn_frame: i32,
    dn_band: i32,
    dn_k: i32,
    dn_short: bool,

    fr_qi: [[i32; 2]; NB],
    fr_fv: [[i32; 2]; NB],
    fr_fn: [[i32; 2]; NB],
    fr_frame: i32,
    fr_tf: [u8; NB],
    fr_dyn: [u8; NB],
    pf_tf: [u8; NB],
    pf_dyn: [u8; NB],

    prev_qi: [[i32; 2]; NB],
    band_qi: [i32; 2],
    prev_fine: [[i32; 2]; NB],
    prev_theta: [i32; NB],
    c0_qi: i32,
    c0_qib: i32,
    c0_fine: i32,
    c0_fineb: i32,
    c0_finen: i32,

    // theta tree nodes
    tn: Vec<TNode>,
    th_cur: [i32; NB],
    th_curq: [i32; NB],
    th_band: i32,
    th_k: i32,
    th_frame: i32,

    // pvq
    cw: Cw,
    pvq_b: i32,
    pvq_off: i32,
    pvq_cum: [i32; cwrs::CW_N + 2],
    pvq_x2: [u32; 256],
    pvq_lgt: [u16; 257],
    pvq_lgt_ready: bool,
    cm_ready: bool,
    cm_squash16: Vec<u16>,
    cm_str16: Vec<i16>,
    sg_w: [[i16; 8]; 44],
    sn_p: Vec<u16>,
    sn_n: Vec<u8>,
    pvq_r: i32,
    pvq_ls: i32,
    pvq_la: i32,
    pvq_dens: i32,
    pvq_opt: [u8; 4],
    pvq_dflt: [u8; 4],
    pvq_ext: bool,
    ps_cur: Vec<i16>,
    ps_prev: Vec<i16>,
    ps_prev2: Vec<i16>,
    ps_cf: [[i32; 4]; NB],
    ps_pf: [[i32; 4]; NB],
    ps_pf2: [[i32; 4]; NB],
    ps_ag: [[i32; 4]; NB],
    ps_dg: [[i32; 4]; NB],
    ps_rate: [[u16; 4]; NB],
    pvq_pp: [u32; 257],
    pvq_px: [u32; 257],
    pvq_hp: bool,
    pvq_hx: bool,
    bl_w: [[i32; 3]; 288],
    bl_lr: i32,
    oz: oz::Oz,
    opa: Option<Box<opa::Opa>>,
    acm_opno: u64,
    pm_w: [[i16; PM_NI]; PM_SETS],
    pm_p: Vec<u16>,
    pm_n: Vec<u8>,
    px_w: [[i16; 16]; PM_SETS],
    px_p: Vec<u16>,
    px_n: Vec<u8>,
    px_e: Vec<u16>,
    px_en: Vec<u8>,
    pvq_hp2: bool,
    pvq_pp2: [u32; 257],
    pvq_sh: [i32; 10],
    pvq_right: bool,
    pvq_cc: i32,
    pvq_nc: i32,
    pvq_xok: bool,
    om_stat: bool,
    pvq_smax: i32,
    st_cost: [[u64; 3]; 4],
    st_n: [u32; 4],
    st_acc: u64,
    st_virt: bool,
    st_lgt: Vec<u16>,
    st_lgt_ready: bool,
    last_pvq: [[[u32; 8]; 8]; NB],
    last_pvq_v: [[[u32; 8]; 8]; NB],
    have_pvq: [[[bool; 8]; 8]; NB],
    tier: i32,
    sc: sc::Sc,
    pvq_killed: bool,

    // frame/stream model (frame.c)
    fh: [[u8; 1276]; 4],
    fh_n: [u32; 4],
    fh_at: usize,
    fh_lo: u32,
    fh_span: u32,
    oh_prev: [u8; 64],
    oh_n: i32,
    gap_cls: i32,
}

impl Balrogg {
    /// Create a model for `cfg` (a configuration id, not an index).
    pub fn new(cfg_id: u16, decode: bool, input: Vec<u8>) -> Option<Self> {
        let cfg = config(cfg_id)?;
        if !supported(cfg_id) {
            return None;
        }
        let core = Core::new(decode, input);
        let mut m = Self {
            cfg,
            core,
            decode,
            ctx: CeltContext::default(),
            kp: core::KP1,
            th_sc: 192,
            th_inc: 32,
            site_hist: [0; 73],
            en_e: [[0; NB]; 2],
            en_p: [[0; NB]; 2],
            en_acc: [0; 2],
            en_frame: -1,
            dn_est: [0; NB],
            dn_frame: -1,
            dn_band: -1,
            dn_k: 0,
            dn_short: false,
            fr_qi: [[0; 2]; NB],
            fr_fv: [[0; 2]; NB],
            fr_fn: [[0; 2]; NB],
            fr_frame: -1,
            fr_tf: [0; NB],
            fr_dyn: [0; NB],
            pf_tf: [0; NB],
            pf_dyn: [0; NB],
            prev_qi: [[0; 2]; NB],
            band_qi: [0; 2],
            prev_fine: [[0; 2]; NB],
            prev_theta: [0; NB],
            c0_qi: 0,
            c0_qib: -1,
            c0_fine: 0,
            c0_fineb: -1,
            c0_finen: -1,
            tn: vec![TNode::default(); NB * 8 * 16],
            th_cur: [-1; NB],
            th_curq: [0; NB],
            th_band: -1,
            th_k: 0,
            th_frame: -1,
            cw: Cw::new(),
            pvq_b: 0,
            pvq_off: 0,
            pvq_cum: [0; cwrs::CW_N + 2],
            pvq_x2: [0; 256],
            pvq_lgt: [0; 257],
            pvq_lgt_ready: false,
            cm_ready: false,
            cm_squash16: vec![0; 4096],
            cm_str16: vec![2047; 65536],
            sg_w: [[0; 8]; 44],
            sn_p: vec![0x8000; 1728],
            sn_n: vec![0; 1728],
            pvq_r: 0,
            pvq_ls: 0,
            pvq_la: 0,
            pvq_dens: 0,
            pvq_opt: [0; 4],
            pvq_dflt: [0; 4],
            pvq_ext: false,
            ps_cur: vec![0; NB * 4 * 256],
            ps_prev: vec![0; NB * 4 * 256],
            ps_prev2: vec![0; NB * 4 * 256],
            ps_cf: [[-1; 4]; NB],
            ps_pf: [[-1; 4]; NB],
            ps_pf2: [[-1; 4]; NB],
            ps_ag: [[0; 4]; NB],
            ps_dg: [[0; 4]; NB],
            ps_rate: [[0; 4]; NB],
            pvq_pp: [0; 257],
            pvq_px: [0; 257],
            pvq_hp: false,
            pvq_hx: false,
            bl_w: [[0; 3]; 288],
            bl_lr: 6,
            oz: oz::Oz::default(),
            opa: None,
            acm_opno: 0,
            pm_w: [[2731, 2731, 2731, 0, 0, 0, 0, 0]; PM_SETS],
            pm_p: vec![0x8000; PM_NC],
            pm_n: vec![0; PM_NC],
            px_w: [[0; 16]; PM_SETS],
            px_p: vec![0x8000; PM_NC],
            px_n: vec![0; PM_NC],
            px_e: vec![0x8000; 4 * PX_NC],
            px_en: vec![0; 4 * PX_NC],
            pvq_hp2: false,
            pvq_pp2: [0; 257],
            pvq_sh: [0; 10],
            pvq_right: false,
            pvq_cc: 0,
            pvq_nc: 0,
            pvq_xok: false,
            om_stat: false,
            pvq_smax: 0,
            st_cost: [[0; 3]; 4],
            st_n: [0; 4],
            st_acc: 0,
            st_virt: false,
            st_lgt: vec![0; 32769],
            st_lgt_ready: false,
            last_pvq: [[[0; 8]; 8]; NB],
            last_pvq_v: [[[0; 8]; 8]; NB],
            have_pvq: [[[false; 8]; 8]; NB],
            tier: 0,
            sc: sc::Sc::new(),
            pvq_killed: false,
            fh: [[0; 1276]; 4],
            fh_n: [0; 4],
            fh_at: 0,
            fh_lo: 0,
            fh_span: 0,
            oh_prev: [0; 64],
            oh_n: 0,
            gap_cls: 0,
        };
        m.set_level();
        m.core.clear();
        m.oh_reset();
        m.reset();
        Some(m)
    }

    /// Current CELT context (persists across packets).
    pub fn context(&self) -> CeltContext {
        self.ctx
    }

    /// Encoder state for diagnostics.
    pub fn enc_state(&self) -> (u32, u32, u32, usize) {
        self.core.enc_state()
    }

    /// Decoder input position.
    pub fn dec_pos(&self) -> usize {
        self.core.dec_pos()
    }

    /// Bytes emitted so far (encoder mode).
    pub fn stream_so_far(&self) -> &[u8] {
        self.core.stream_bytes()
    }

    /// Set the gap class (`gap_cls`) before encoding frames.
    pub fn set_gap_cls(&mut self, g: i32) {
        self.gap_cls = g;
    }

    /// Whether theta mode 1 is coded with the uniform coder (`orec_th1`).
    pub fn th1(&self) -> bool {
        self.cfg.feat & OF_TH1 != 0
    }

    /// Comment packet model flags (`CMT_OPUS`, optionally `CMT_ODICT`).
    pub fn comment_flags(&self) -> i32 {
        if self.cfg.feat & OF_TAGS != 0 {
            3
        } else {
            1
        }
    }

    /// Whether the configuration uses the `oz` side stream.
    pub fn uses_oz(&self) -> bool {
        self.cfg.oz != 0
    }

    /// Encode or decode one comment packet.
    pub fn comment_packet(&mut self, data: &[u8], n: usize, flags: i32) -> Vec<u8> {
        comment::comment_packet(&mut self.core, data, n, flags)
    }

    /// Finish and return the model bitstream (encoder mode).
    pub fn finish_stream(&mut self) -> Vec<u8> {
        self.core.finish()
    }

    /// Select the per-depth PVQ operators for a `RULE` configuration.
    pub fn prepare_pvq_choice(&mut self, rate: usize) {
        if self.cfg.act == 0 || rate > 2 {
            return;
        }
        if (self.cfg.act >> (2 * rate)) & 3 == 1 {
            for i in 0..4 {
                self.pvq_opt[i] = if i >= self.cfg.hi as usize {
                    0
                } else if self.cfg.ext != 0 {
                    2
                } else {
                    1
                };
            }
        }
    }

    /// Set the per-depth PVQ operators.
    pub fn set_pvq_opts(&mut self, opts: [u8; 4]) {
        self.pvq_opt = opts;
    }

    /// Enable or disable the cost-gathering pass.
    pub fn set_om_stat(&mut self, stat: bool) {
        self.om_stat = stat;
    }

    /// Current per-depth PVQ operators.
    pub fn pvq_opts(&self) -> [u8; 4] {
        self.pvq_opt
    }

    /// Select the operators from the accumulated cost pass.
    pub fn tune_pvq(&mut self, lam: i32) -> [u8; 4] {
        self.pvq_pick(lam);
        self.pvq_opt
    }

    /// Read or write the per-depth PVQ choice (`pvq_choice`).
    pub fn pvq_choice(&mut self) {
        if self.cfg.act == 0 {
            return;
        }
        let mut own = if self.decode {
            1
        } else {
            i32::from(self.pvq_opt == self.pvq_dflt)
        };
        self.core.om_bit(frame::K_CHOICE, 0x2000, &mut own);
        if own == 0 {
            for i in 0..4 {
                let mut v = self.pvq_opt[i] as i32;
                self.core
                    .om_int(frame::K_CHOICE | ((i + 1) as u64), 3, 256, 24, 8192, &mut v);
                self.pvq_opt[i] = v as u8;
            }
        }
        self.pvq_ext = self.pvq_opt.contains(&2);
        if self.om_stat {
            self.pvq_ext = self.pvq_xok;
        }
        if self.pvq_ext {
            self.px_reset();
        }
    }

    /// `om_length`.
    pub fn set_length(&mut self, n: u64) {
        self.tier = if n == 0 || n >= 256 * 1024 {
            0
        } else if n >= 64 * 1024 {
            1
        } else if n >= 16 * 1024 {
            2
        } else {
            3
        };
        self.sc
            .set_bits(18 - 2 * self.tier as u32, self.cfg.feat & OF_MIXR != 0);
    }

    fn set_level(&mut self) {
        let c = self.cfg;
        self.core.rate = c.feat & OF_RATE != 0;
        self.kp = if c.feat & OF_RATE != 0 {
            KP2
        } else {
            core::KP1
        };
        self.th_sc = if c.feat & OF_THPRI != 0 {
            if c.feat & OF_THKP1 != 0 {
                core::KP1[OpKind::Theta as usize].0
            } else {
                self.kp[OpKind::Theta as usize].0
            }
        } else {
            192
        };
        self.th_inc = if c.feat & OF_THPRI != 0 {
            self.kp[OpKind::Theta as usize].1
        } else {
            32
        };
        for i in 0..4 {
            self.pvq_opt[i] = u8::from(i < self.cfg.mix as usize);
        }
        self.pvq_dflt = self.pvq_opt;
        self.pvq_ext = false;
        self.pvq_xok = self.cfg.ext != 0;
        self.pvq_smax = self.cfg.smax as i32;
    }

    fn reset(&mut self) {
        self.prev_qi = [[0; 2]; NB];
        self.band_qi = [0; 2];
        self.prev_fine = [[0; 2]; NB];
        self.prev_theta = [0; NB];
        self.c0_qi = 0;
        self.c0_qib = -1;
        self.c0_fine = 0;
        self.c0_fineb = -1;
        self.c0_finen = -1;
        self.have_pvq = [[[false; 8]; 8]; NB];
        self.last_pvq_v = [[[0; 8]; 8]; NB];
        self.site_hist = [0; 73];
        self.fr_reset();
        self.th_reset();
        self.en_reset();
        self.fh_reset();
        self.ps_reset();
        for w in self.bl_w.iter_mut() {
            *w = [16384, 8192, 8192];
        }
        for w in self.pm_w.iter_mut() {
            *w = [2731, 2731, 2731, 0, 0, 0, 0, 0];
        }
        self.pm_p.fill(0x8000);
        self.pm_n.fill(0);
        self.px_reset();
        self.sg_w = [[0; PM_NI]; 44];
        self.sn_p.fill(0x8000);
        self.sn_n.fill(0);
        self.bl_lr = if self.cfg.feat & OF_MIXR != 0 { 4 } else { 6 };
        if self.cfg.oz != 0 {
            self.oz.reset();
        }
        self.opa = None;
        if self.cfg.acm != 0 {
            let mut x2 = [0u32; 256];
            x2[0] = 1 << 30;
            for j in 1..256 {
                x2[j] = ((x2[j - 1] as u64 * 1_070_838_486u64 + (1 << 29)) >> 30) as u32;
            }
            self.pvq_x2 = x2;
            let flags = om_opaf(self.cfg.feat);
            self.opa = Some(Box::new(opa::Opa::new(flags, x2)));
        }
        self.ctx.frame = 0;
    }

    fn fr_reset(&mut self) {
        self.fr_frame = -1;
        self.fr_qi = [[0; 2]; NB];
        self.fr_fv = [[0; 2]; NB];
        self.fr_fn = [[0; 2]; NB];
        self.fr_tf = [0; NB];
        self.fr_dyn = [0; NB];
        self.pf_tf = [0; NB];
        self.pf_dyn = [0; NB];
    }

    fn fr_sync(&mut self) {
        if self.ctx.cframe != self.fr_frame {
            self.fr_frame = self.ctx.cframe;
            self.fr_qi = [[0; 2]; NB];
            self.fr_fn = [[0; 2]; NB];
            self.band_qi = [0; 2];
            self.pf_tf = self.fr_tf;
            self.pf_dyn = self.fr_dyn;
            self.fr_tf = [0; NB];
            self.fr_dyn = [0; NB];
        }
    }

    fn th_reset(&mut self) {
        self.th_cur = [-1; NB];
        self.th_curq = [0; NB];
        self.th_band = -1;
        self.th_k = 0;
        self.th_frame = -1;
        if self.cfg.feat & OF_THCTX != 0 {
            self.tn.fill(TNode::default());
        }
    }

    fn en_reset(&mut self) {
        self.en_e = [[0; NB]; 2];
        self.en_p = [[0; NB]; 2];
        self.en_acc = [0; 2];
        self.en_frame = -1;
        self.dn_frame = -1;
    }

    fn b(&self) -> i32 {
        let b = if self.cfg.feat & OF_SIDE != 0 {
            self.ctx.band
        } else {
            self.ctx.band1
        };
        b.clamp(0, NB as i32 - 1)
    }

    fn enter(&mut self) {
        if self.cfg.acm != 0 {
            return;
        }
        if self.cfg.feat & (OF_COARSE | OF_FINE | OF_SIDE) != 0 {
            self.fr_sync();
        }
    }

    fn lm0(&self) -> bool {
        self.cfg.feat & OF_LM0 != 0 && self.ctx.lm & 3 == 0
    }

    fn track(&self) -> bool {
        self.cfg.feat & (OF_COARSE | OF_FINE) != 0 || self.cfg.nodyn == 0
    }

    fn kp_inc(&self, kind: OpKind) -> i32 {
        self.kp[kind as usize].1
    }
    fn kp_cap(&self, kind: OpKind) -> i32 {
        self.kp[kind as usize].2
    }
    fn kp_scale(&self, kind: OpKind) -> i32 {
        self.kp[kind as usize].0
    }

    // ------------------------------------------------------------- energy

    fn en_pred(&mut self, b: i32, c: usize) -> i32 {
        static PC: [i32; 4] = [29440, 26112, 21248, 16384];
        let old = self.en_e[c][b as usize].max(-9 * 256);
        if self.ctx.cframe != self.en_frame {
            self.en_frame = self.ctx.cframe;
            self.en_acc = [0; 2];
        }
        let p = if self.ctx.intra & 1 != 0 {
            0
        } else {
            (PC[self.ctx.lm as usize & 3] as i64 * old as i64 / 32768) as i32
        };
        p + self.en_acc[c]
    }

    fn en_coarse(&mut self, b: i32, c: usize, qi: i32) {
        static BC: [i32; 4] = [30147, 22282, 12124, 6554];
        let q = qi * 256;
        let beta = if self.ctx.intra & 1 != 0 {
            4915
        } else {
            BC[self.ctx.lm as usize & 3]
        };
        let p = self.en_pred(b, c);
        self.en_p[c][b as usize] = self.en_e[c][b as usize];
        let e = p + q;
        self.en_e[c][b as usize] = e.clamp(-(1 << 22), 1 << 22);
        self.en_acc[c] += q - (beta as i64 * q as i64 / 32768) as i32;
    }

    fn fine_xf(&self, b: i32, c: usize, nb: i32, m: i32) -> i32 {
        if c != 0 && self.fr_fn[b as usize][0] == nb {
            1 + ((self.fr_fv[b as usize][0] * m) >> nb)
        } else {
            0
        }
    }

    fn fine_fh(&self, b: i32, c: usize, nb: i32) -> i32 {
        let d = self.en_p[c][b as usize] - self.en_e[c][b as usize] + 128;
        if (0..256).contains(&d) {
            (d << nb) >> 8
        } else {
            -1
        }
    }

    fn fine_fq(&self, b: i32, c: usize, nb: i32) -> i32 {
        let fh = self.fine_fh(b, c, nb);
        if fh < 0 {
            0
        } else {
            1 + ((fh * 4) >> nb)
        }
    }

    fn fine_upd(&mut self, b: i32, c: usize, nb: i32, v: i32) {
        self.en_e[c][b as usize] += ((2 * v + 1) << 7 >> nb) - 128;
        self.fr_fv[b as usize][c] = v;
        self.fr_fn[b as usize][c] = nb;
    }

    fn en_bits(&mut self, site: i32, b: i32, c: usize, nb: i32, v: i32) {
        if site == crate::trace::site::OREC_S_CELT_FINE {
            self.fine_upd(b, c, nb, v);
        } else if site == crate::trace::site::OREC_S_CELT_FINALISE {
            self.final_note(b, c, v);
        }
    }

    fn final_note(&mut self, b: i32, c: usize, v: i32) {
        let nb = self.fr_fn[b as usize][c];
        self.en_e[c][b as usize] += (2 * v - 1) * 64 / (1 << nb);
    }

    fn icdf_note(&mut self, site: i32, b: i32, c: usize, v: i32) {
        if site == crate::trace::site::OREC_S_CELT_COARSE_SMALL && self.track() {
            self.en_coarse(b, c, unzig(v));
        }
        self.site_hist[site as usize] = v.clamp(0, 7) as u8;
    }

    fn logp_note(&mut self, site: i32, b: i32, c: usize, v: i32) {
        if site == crate::trace::site::OREC_S_CELT_COARSE_BIT && self.track() {
            self.en_coarse(b, c, -v);
        }
        if self.cfg.feat & OF_SIDE != 0 {
            if site == crate::trace::site::OREC_S_CELT_TF {
                self.fr_tf[b as usize] = v as u8;
            } else if site == crate::trace::site::OREC_S_CELT_DYNALLOC && v != 0 {
                let s = &mut self.fr_dyn[b as usize];
                if *s < 3 {
                    *s += 1;
                }
            }
        }
        if self.cfg.nodyn == 0 && site == crate::trace::site::OREC_S_CELT_DYNALLOC {
            self.dn_k += v;
        }
        let s = &mut self.site_hist[site as usize];
        *s = ((*s << 1) | v as u8) & 3;
    }

    fn lap_note(&mut self, b: i32, c: usize, v: i32) {
        self.prev_qi[b as usize][c] = v;
        self.band_qi[c] = v;
        self.fr_qi[b as usize][c] = v;
        if self.track() {
            self.en_coarse(b, c, v);
        }
        if c == 0 {
            self.c0_qi = v;
            self.c0_qib = b;
        }
    }

    fn lap_dq(&mut self, b: i32, c: usize) -> i32 {
        let d = self.en_e[c][b as usize].max(-9 * 256) - self.en_pred(b, c);
        if d < -384 {
            0
        } else if d >= 384 {
            4
        } else {
            (d + 640) / 256
        }
    }

    fn lap_key(&mut self, b: i32, c: usize, lm0: bool, q5: &mut i32) -> u64 {
        let q5of = |x: i32| {
            if x < -1 {
                0
            } else if x == -1 {
                1
            } else if x == 0 {
                2
            } else if x == 1 {
                3
            } else {
                4
            }
        };
        let n5 = q5of(self.band_qi[c]);
        let x5 = if c != 0 && self.c0_qib == b {
            1 + q5of(self.c0_qi)
        } else {
            0
        };
        *q5 = if self.cfg.feat & OF_COARSE != 0 && !lm0 {
            self.lap_dq(b, c)
        } else {
            q5of(self.prev_qi[b as usize][c])
        };
        let lm = if self.cfg.feat & OF_COARSE != 0 {
            self.ctx.lm
        } else {
            self.ctx.b_lm
        } & 3;
        ((b as u64) << 16)
            | ((c as u64) << 15)
            | (((self.ctx.intra & 1) as u64) << 14)
            | ((lm as u64) << 12)
            | ((*q5 as u64) << 9)
            | ((n5 as u64) << 6)
            | (x5 as u64)
    }

    fn dn_ctx(&mut self) -> i32 {
        let b = self.ctx.band.clamp(0, NB as i32 - 1);
        if self.ctx.cframe != self.dn_frame {
            self.dn_frame = self.ctx.cframe;
            self.dn_band = -1;
            self.dn_short = self.ctx.flen < 25 + 5 * (self.ctx.lm & 3);
            if !self.dn_short {
                opa_dynest(
                    &self.en_e[0],
                    &self.en_e[1],
                    if self.ctx.c == 2 { 2 } else { 1 },
                    self.ctx.bstart,
                    self.ctx.bend,
                    self.ctx.lm & 3,
                    &mut self.dn_est,
                );
            }
        }
        if b != self.dn_band {
            self.dn_band = b;
            self.dn_k = 0;
        }
        if self.dn_short {
            return 0;
        }
        let e = self.dn_est[b as usize] as i32 - 2 * self.dn_k;
        3 + e.clamp(-2, 6) + 9 * (self.ctx.trans & 1)
    }

    fn logp_key(&mut self, op: &Op, b: i32) -> u64 {
        let mut key = ((op.site as u64) << 20)
            ^ ((op.ftb as u64) << 4)
            ^ (self.site_hist[op.site as usize] as u64);
        if self.cfg.feat & OF_SIDE != 0 {
            if op.site == crate::trace::site::OREC_S_CELT_TF {
                key ^= (0x7101u64 << 32)
                    ^ ((b as u64) << 48)
                    ^ ((self.pf_tf[b as usize] as u64) << 56);
            } else if op.site == crate::trace::site::OREC_S_CELT_DYNALLOC {
                key ^= (0x7102u64 << 32)
                    ^ ((self.pf_dyn[b as usize] as u64) << 56)
                    ^ ((self.fr_dyn[b as usize] as u64) << 60);
            }
        }
        if self.cfg.nodyn == 0 && op.site == crate::trace::site::OREC_S_CELT_DYNALLOC {
            key ^= (self.dn_ctx() as u64) << 8;
        }
        key
    }

    fn om_laplace(&mut self, op: &mut Op) -> i32 {
        self.enter();
        let b = self.b();
        let c = (self.ctx.ch & 1) as usize;
        let lm0 = self.lm0();
        let mut q5 = 0;
        let pr = self
            .core
            .prior_laplace(op.aux, op.ftb as i32, self.kp_scale(OpKind::Laplace));
        let key = self.lap_key(b, c, lm0, &mut q5);
        let ctx = self.core.ctx_find(key, pr);
        let mut sym = op.v + LAPW;
        if sym < 0 || sym >= LAPN - 1 {
            sym = LAPN - 1;
        }
        if self.cfg.side != 0 && self.cfg.feat & OF_SCOARSE != 0 {
            let lm = self.ctx.lm & 3;
            let it = self.ctx.intra & 1;
            let pp = (self.prev_qi[b as usize][c] + LAPW).clamp(0, LAPN - 2);
            let pb = (self.band_qi[c] + LAPW).clamp(0, LAPN - 2);
            let px = if c != 0 && self.c0_qib == b {
                (self.c0_qi + LAPW).clamp(0, LAPN - 2)
            } else {
                -1
            };
            let g = (0x73u64 << 56) ^ ((it as u64) << 48) ^ ((lm as u64) << 44);
            let mut x = sc::Scx {
                key: [0; 8],
                pred: [-1; 8],
                n: 5,
                seed: 1,
                deep: 2,
            };
            x.key[0] = key ^ (0x74u64 << 56);
            x.key[1] = g ^ (2u64 << 52) ^ ((q5 as u64) << 40) ^ ((b as u64) << 32);
            x.key[2] = g ^ (3u64 << 52) ^ ((q5 as u64) << 40);
            x.key[3] = g ^ (4u64 << 52);
            x.key[4] = g ^ (5u64 << 52) ^ u64::from(px < 0);
            x.pred[2] = pp;
            x.pred[3] = pb;
            x.pred[4] = px;
            let inc = self.kp_inc(OpKind::Laplace);
            let cap = self.kp_cap(OpKind::Laplace);
            self.sc.sym(
                &mut self.core,
                ctx,
                inc,
                cap,
                pr,
                &mut sym,
                &x,
                (24 + lm + 4 * it) as usize,
            );
        } else {
            self.core.ctx_code(
                ctx,
                self.kp_inc(OpKind::Laplace),
                self.kp_cap(OpKind::Laplace),
                &mut sym,
            );
        }
        let v;
        if sym == LAPN - 1 {
            let mut mag = if self.decode {
                0u32
            } else {
                op.v.unsigned_abs()
            };
            let mut sg = if self.decode { 0 } else { i32::from(op.v < 0) };
            self.core.om_bit(0xFEED_0001, 0x8000, &mut sg);
            self.core.p_uniform(&mut mag, 1 << 16);
            v = if sg != 0 { -(mag as i32) } else { mag as i32 };
        } else {
            v = sym - LAPW;
        }
        op.v = v;
        self.lap_note(b, c, v);
        v
    }

    fn bits_ctx(&mut self, b: i32, c: usize, nb: i32, g1: bool) -> usize {
        let pr = self
            .core
            .prior_uniform(1usize << nb, self.kp_scale(OpKind::Bits));
        let mut key = (0x7000_0000u64 << 32)
            | ((b as u64) << 16)
            | ((c as u64) << 15)
            | ((nb as u64) << 11)
            | ((self.prev_fine[b as usize][c] as u64) & 0x7FF);
        if g1 && c != 0 && self.c0_fineb == b && self.c0_finen == nb {
            key |= ((1 + (((self.c0_fine as u32).wrapping_mul(5)) >> nb)) as u64) << 24;
        }
        self.core.ctx_find(key, pr)
    }

    fn bits_note(&mut self, op: &Op, b: i32, c: usize, nb: i32, g1: bool, v: i32) {
        if !g1 {
            return;
        }
        self.prev_fine[b as usize][c] = v;
        if c == 0 {
            self.c0_fine = v;
            self.c0_fineb = b;
            self.c0_finen = nb;
        }
        if self.track() {
            self.en_bits(op.site, b, c, nb, v);
        }
    }

    fn fine_ctx(&mut self, b: i32, c: usize, nb: i32) -> usize {
        let xf = self.fine_xf(b, c, nb, 5);
        let fq = self.fine_fq(b, c, nb);
        let pr = self
            .core
            .prior_uniform(1usize << nb, self.kp_scale(OpKind::Bits));
        let key = (0x7000_0000u64 << 32)
            | ((b as u64) << 16)
            | ((c as u64) << 15)
            | ((nb as u64) << 11)
            | (fq as u64)
            | ((xf as u64) << 24);
        self.core.ctx_find(key, pr)
    }

    fn om_fine(&mut self, op: &mut Op, b: i32, c: usize) {
        let nb = op.ftb as i32;
        let mut v = op.v;
        if self.cfg.side != 0 {
            let q = self.fr_qi[b as usize][c].clamp(-3, 3) + 3;
            let xf = self.fine_xf(b, c, nb, 5);
            let fh = self.fine_fh(b, c, nb);
            let d = self.en_p[c][b as usize] - self.en_e[c][b as usize] + 128;
            let pr = self
                .core
                .prior_uniform(1usize << nb, self.kp_scale(OpKind::Bits));
            let xq = if c != 0 {
                self.fr_qi[b as usize][0].clamp(-3, 3) + 4
            } else {
                0
            };
            let db = if d < -128 {
                0
            } else if d >= 384 {
                9
            } else {
                1 + ((d + 128) >> 6)
            };
            let g = ((nb as u64) << 60) | ((q as u64) << 56);
            let mut x = sc::Scx {
                key: [0; 8],
                pred: [-1; 8],
                n: 5,
                seed: 1,
                deep: 2,
            };
            x.key[0] = (0x71u64 << 56)
                ^ ((b as u64) << 16 | (c as u64) << 15 | (nb as u64) << 11 | ((q as u64) << 8));
            x.key[1] = g ^ (2u64 << 52) ^ ((xq as u64) << 40) ^ ((xf as u64) << 32);
            x.key[2] = g
                ^ (3u64 << 52)
                ^ (((self.prev_fine[b as usize][c] & 0xFF) as u64) << 40)
                ^ ((b as u64) << 32);
            x.key[3] = g ^ (4u64 << 52) ^ u64::from(fh < 0);
            x.key[4] = g ^ (5u64 << 52) ^ ((db as u64) << 40);
            x.pred[3] = fh;
            let ctx = self.core.ctx_find(x.key[0], pr);
            let inc = self.kp_inc(OpKind::Bits);
            let cap = self.kp_cap(OpKind::Bits);
            self.sc.sym(
                &mut self.core,
                ctx,
                inc,
                cap,
                pr,
                &mut v,
                &x,
                12 + nb as usize,
            );
        } else {
            let ctx = self.fine_ctx(b, c, nb);
            self.core.ctx_code(
                ctx,
                self.kp_inc(OpKind::Bits),
                self.kp_cap(OpKind::Bits),
                &mut v,
            );
        }
        op.v = v;
        self.fine_upd(b, c, nb, v);
        self.prev_fine[b as usize][c] = v;
    }

    fn final_ctx(&mut self, b: i32, c: usize) -> usize {
        let nb = self.fr_fn[b as usize][c];
        let fv = if nb != 0 {
            self.fr_fv[b as usize][c] & 7
        } else {
            0
        };
        let pr = self.core.prior_uniform(2, self.kp_scale(OpKind::Bits));
        let key = ((0x72u64 << 56) | ((nb as u64) << 8) | (fv as u64)) ^ ((b as u64) << 16);
        self.core.ctx_find(key, pr)
    }

    fn om_final(&mut self, op: &mut Op, b: i32, c: usize) {
        let mut v = op.v;
        if self.cfg.side != 0 {
            let nb = self.fr_fn[b as usize][c];
            let fv = if nb != 0 {
                self.fr_fv[b as usize][c] & 7
            } else {
                0
            };
            let pr = self.core.prior_uniform(2, self.kp_scale(OpKind::Bits));
            let g = (0x72u64 << 56) | ((nb as u64) << 48) | ((fv as u64) << 40);
            let mut x = sc::Scx {
                key: [0; 8],
                pred: [-1; 8],
                n: 2,
                seed: 1,
                deep: 1,
            };
            x.key[0] = (0x72u64 << 56) | ((nb as u64) << 8) | (fv as u64);
            x.key[1] = g ^ ((b as u64) << 8) ^ ((c as u64) << 16);
            let ctx = self.core.ctx_find(x.key[0], pr);
            let inc = self.kp_inc(OpKind::Bits);
            let cap = self.kp_cap(OpKind::Bits);
            self.sc
                .sym(&mut self.core, ctx, inc, cap, pr, &mut v, &x, 21);
        } else {
            let ctx = self.final_ctx(b, c);
            self.core.ctx_code(
                ctx,
                self.kp_inc(OpKind::Bits),
                self.kp_cap(OpKind::Bits),
                &mut v,
            );
        }
        op.v = v;
        self.final_note(b, c, v);
    }

    // -------------------------------------------------------------- theta

    fn th_at(&mut self, b: i32, r: i32, st: i32, off: i32, n: i32) -> usize {
        let tag = (((off & 255) << 8) | (n & 255)) as u16 + 1;
        let h = ((off.wrapping_mul(37) + n.wrapping_mul(11)) as u32 as usize) & 15;
        let base = b as usize * 8 * 16 + (r as usize * 2 + st as usize) * 16;
        for j in 0..16 {
            let idx = base + ((h + j) & 15);
            let e = &mut self.tn[idx];
            if e.tag == 0 {
                e.tag = tag;
                e.frame = -10;
            }
            if e.tag == tag {
                return idx;
            }
        }
        base + h
    }

    fn th_scale(v: i32, pq: i32, qn: i32) -> i32 {
        if v < 0 || pq <= 0 {
            -1
        } else {
            (v * qn + pq / 2) / pq
        }
    }

    fn th_q(px: i32, np: i32, n: i32) -> i32 {
        if px >= 0 {
            5 + px * 4 / n
        } else if np >= 0 {
            1 + np * 4 / n
        } else {
            0
        }
    }

    fn om_theta(&mut self, op: &mut Op, b: i32, stereo: bool) -> i32 {
        let qn = (op.nsym as i32 - 1).max(1);
        let mode = op.ftb as i32;
        let n = op.aux as i32;
        if self.ctx.cframe != self.th_frame {
            self.th_frame = self.ctx.cframe;
            self.th_band = -1;
            self.th_cur = [-1; NB];
        }
        if b != self.th_band {
            self.th_band = b;
            self.th_k = 0;
        } else {
            self.th_k += 1;
        }
        let k = self.th_k.min(3);
        let pr = self.core.prior_theta(mode, qn, self.th_sc);
        let pb = if b > 0 {
            Self::th_scale(
                self.th_cur[b as usize - 1],
                self.th_curq[b as usize - 1],
                qn,
            )
        } else {
            -1
        };
        let mut px = -1;
        let mut np = -1;
        let r = (self.ctx.pvqrole & 3) as i32;
        let st = i32::from(stereo);
        let me = self.th_at(b, r, st, self.ctx.pvqoff, n);
        let mut pt = None;
        if st == 0 && (r == 1 || r == 3) {
            pt = Some(self.th_at(b, r - 1, 0, self.ctx.pvqoff, n));
        }
        if let Some(p) = pt {
            if self.tn[p].frame == self.ctx.frame {
                px = Self::th_scale(self.tn[p].v as i32, self.tn[p].qn as i32, qn);
            }
        }
        let f = self.tn[me].frame;
        if f >= self.ctx.frame - 2 && f < self.ctx.frame {
            np = Self::th_scale(self.tn[me].v as i32, self.tn[me].qn as i32, qn);
        }
        let q = Self::th_q(px, np, qn + 1);
        let key = ((b as u64) << 24)
            | ((mode as u64) << 22)
            | ((bkt_n(n) as u64) << 19)
            | (((qn & 255) as u64) << 11)
            | (q as u64);
        let ctx = self.core.ctx_find(key, pr);
        let mut v = op.v;
        if self.cfg.side != 0 {
            let g = ((mode as u64) << 60) | ((bkt_n(n) as u64) << 56) | ((k as u64) << 54);
            let mut x = sc::Scx {
                key: [0; 8],
                pred: [-1; 8],
                n: 5,
                seed: 1,
                deep: 1,
            };
            x.key[0] = (0xC1u64 << 56)
                ^ ((b as u64) << 24
                    | (mode as u64) << 22
                    | (bkt_n(n) as u64) << 19
                    | ((qn as u64) << 8));
            x.key[1] = g ^ (2u64 << 50);
            x.key[2] = g ^ (5u64 << 50) ^ u64::from(pb < 0);
            x.key[3] = g ^ (6u64 << 50) ^ u64::from(px < 0);
            x.key[4] = g ^ (7u64 << 50) ^ u64::from(np < 0);
            x.pred[2] = pb;
            x.pred[3] = px;
            x.pred[4] = np;
            let c = self.core.ctx_find(x.key[0], pr);
            let qb = if qn < 16 {
                0
            } else if qn < 64 {
                1
            } else if qn < 200 {
                2
            } else {
                3
            };
            let inc = self.th_inc;
            let cap = self.kp_cap(OpKind::Theta);
            self.sc.sym(
                &mut self.core,
                c,
                inc,
                cap,
                pr,
                &mut v,
                &x,
                (mode * 4 + qb) as usize,
            );
        } else {
            self.core
                .ctx_code(ctx, self.th_inc, self.kp_cap(OpKind::Theta), &mut v);
        }
        op.v = v;
        self.tn[me].v = v as i16;
        self.tn[me].qn = qn as u16;
        self.tn[me].frame = self.ctx.frame;
        if self.th_k == 0 {
            self.th_cur[b as usize] = v;
            self.th_curq[b as usize] = qn;
        }
        let _ = k;
        v
    }

    // -------------------------------------------------------------- PVQ

    fn pvq_fits(&self, n: i32, k: i32, v: u32) -> bool {
        n >= 1 && n <= cwrs::CW_N as i32 && k >= 1 && k <= cwrs::CW_N as i32 && v == self.cw.v(n, k)
    }

    fn pvq_vin(&self, n: i32, k: i32) -> u32 {
        self.cw
            .u(n as usize, k as usize)
            .wrapping_add(self.cw.u(n as usize, (k + 1) as usize))
    }

    fn pvq_widen(&mut self, raw: &mut [u32], n: usize) -> i32 {
        let w = if self.cfg.lev >= 7 { 384 } else { 64 };
        let mut lm = 0;
        for v in raw.iter_mut().take(n) {
            if *v == 0 {
                *v = 1;
            }
            lm = lm.max(self.pm_lg(*v));
        }
        let mut s = 0u32;
        for v in raw.iter_mut().take(n) {
            let e = ((lm - self.pm_lg(*v)) as u32 * 205) >> 8;
            let q = if e >> 8 >= 16 {
                1
            } else {
                (((65536u64 >> (e >> 8)) * self.pvq_x2[(e & 255) as usize] as u64) >> 30) as u32
            };
            *v = q.max(1);
            s += *v;
        }
        let t = (s as u64 * w as u64) >> 16;
        (t as i32).clamp(1024, 32768)
    }

    fn pm_lg(&mut self, x: u32) -> i32 {
        self.pvq_lginit();
        let e = 31 - x.leading_zeros() as i32;
        let m = if e >= 8 { x >> (e - 8) } else { x << (8 - e) };
        e * 256 + self.pvq_lgt[(m - 256) as usize] as i32
    }

    fn pvq_lginit(&mut self) {
        if self.pvq_lgt_ready {
            return;
        }
        self.pvq_lgt_ready = true;
        for i in 0..257usize {
            let mut x = 256 + i as u32;
            let mut r = 0u32;
            for _ in 0..8 {
                x = x * x;
                r <<= 1;
                if x >= 1 << 17 {
                    x >>= 9;
                    r |= 1;
                } else {
                    x >>= 8;
                }
            }
            self.pvq_lgt[i] = r as u16;
        }
        self.pvq_x2[0] = 1 << 30;
        for j in 1..256 {
            self.pvq_x2[j] =
                ((self.pvq_x2[j - 1] as u64 * 1_070_838_486u64 + (1 << 29)) >> 30) as u32;
        }
    }

    fn prior_split(&mut self, n1: i32, n2: i32, k: i32) -> usize {
        let key = (0xA000_0000u64 << 32) | ((n1 as u64) << 18) | ((n2 as u64) << 9) | (k as u64);
        if let Some(i) = self.core.prior_ix_get(key) {
            return i;
        }
        let mut raw = [0u32; cwrs::CW_N + 2];
        for j in 0..=k as usize {
            let t = self.cw.v(n1, j as i32) as u64 * self.cw.v(n2, k - j as i32) as u64;
            raw[j] = if t >= cwrs::CW_BAD as u64 {
                cwrs::CW_BAD - 1
            } else {
                t as u32
            };
        }
        let (ft, sc) = if self.cfg.feat & OF_SPRI != 0 {
            let sc = self.pvq_widen(&mut raw[..=k as usize], k as usize + 1);
            let mut s = 0u32;
            for &r in &raw[..=k as usize] {
                s += r;
            }
            (s, sc)
        } else {
            (self.cw.v(n1 + n2, k), 1024)
        };
        self.core.prior_build(key, &raw[..=k as usize], ft, sc)
    }

    fn pctx_flat(&mut self, band: i32, dep: i32, n: i32, k: i32) -> usize {
        let v = if self.cfg.feat & OF_FTRANS != 0 {
            self.ctx.trans & 1
        } else {
            0
        };
        let key = ((v as u64) << 24)
            | ((band as u64) << 19)
            | ((dep as u64) << 16)
            | ((n as u64) << 8)
            | (k as u64);
        let pr = self.prior_split(n / 2, n - n / 2, k);
        self.core.ctx_find(key, pr)
    }

    fn flat_dec(&mut self, band: i32, mut n: i32, mut k: i32, mut dep: i32, y: &mut [i32]) {
        let mut at = 0usize;
        loop {
            if k == 0 {
                for s in y[at..at + n as usize].iter_mut() {
                    *s = 0;
                }
                return;
            }
            if n == 1 {
                let neg = self.core.p_sign(false);
                y[at] = if neg { -k } else { k };
                return;
            }
            if dep >= self.cfg.lev as i32 {
                let vv = self.pvq_vin(n, k);
                let v = core::uni_dec(self.core.dec_mut(), vv);
                self.cw.dec(n, k, v, &mut y[at..]);
                return;
            }
            let n1 = n / 2;
            let ctx = self.pctx_flat(band, dep, n, k);
            let mut kk = 0;
            self.core.ctx_code(ctx, 32, 65536, &mut kk);
            self.flat_dec(band, n1, kk, dep + 1, &mut y[at..at + n1 as usize]);
            at += n1 as usize;
            n -= n1;
            k -= kk;
            dep += 1;
        }
    }

    fn flat_enc(
        &mut self,
        band: i32,
        mut n: i32,
        mut k: i32,
        mut dep: i32,
        y: &[i32],
        mut at: usize,
    ) {
        loop {
            if k == 0 {
                return;
            }
            if n == 1 {
                self.core.p_sign(y[at] < 0);
                return;
            }
            if dep >= self.cfg.lev as i32 {
                let idx = self.cw.enc(n, k, &y[at..at + n as usize]);
                let v = self.pvq_vin(n, k);
                core::uni_enc(self.core.enc_mut(), idx, v);
                return;
            }
            let n1 = n / 2;
            let kk = self.pvq_cum[at + n1 as usize] - self.pvq_cum[at];
            let ctx = self.pctx_flat(band, dep, n, k);
            let mut kk2 = kk;
            self.core.ctx_code(ctx, 32, 65536, &mut kk2);
            self.flat_enc(band, n1, kk, dep + 1, y, at);
            at += n1 as usize;
            n -= n1;
            k -= kk;
            dep += 1;
        }
    }

    fn cm_squash(&self, d: i32) -> i32 {
        const SQT: [i32; 33] = [
            1, 2, 3, 6, 10, 16, 27, 45, 73, 120, 194, 310, 488, 747, 1101, 1546, 2047, 2549, 2994,
            3348, 3607, 3785, 3901, 3975, 4022, 4050, 4068, 4079, 4085, 4089, 4092, 4093, 4094,
        ];
        if d > 2047 {
            4095
        } else if d < -2047 {
            1
        } else {
            let u = (d + 2048) as u32;
            let i = (u >> 7) as usize;
            let w = u & 127;
            ((SQT[i] * 2048 + 64) + (SQT[i + 1] - SQT[i]) * 16 * w as i32) >> 7
        }
    }

    fn cm_init(&mut self) {
        if self.cm_ready {
            return;
        }
        self.cm_ready = true;
        for x in -2048..=2047 {
            self.cm_squash16[(x + 2048) as usize] = self.cm_squash(x) as u16;
        }
        let mut pi = 0usize;
        for x in -2047..=2047 {
            let i = self.cm_squash(x) as usize;
            for j in pi..=i.min(65535) {
                self.cm_str16[j] = x as i16;
            }
            pi = i + 1;
        }
        for j in pi.min(65536)..65536 {
            self.cm_str16[j] = 2047;
        }
    }

    fn pm_stc(&mut self, p0: u16) -> i16 {
        self.cm_init();
        self.cm_str16[(65536usize - p0 as usize).min(65535)]
    }

    fn pm_mix(&mut self, w: &mut [i16], st: &[i16], bit: bool, n: usize) -> bool {
        self.cm_init();
        let mut dot = 0i32;
        for i in 0..n {
            dot += w[i] as i32 * st[i] as i32;
        }
        let d = (dot >> 13).clamp(-2047, 2047);
        let p1 = self.cm_squash16[(d + 2048) as usize] as u32;
        let p0 = 65536 - p1;
        let bit = if self.st_virt {
            let c = self.st_lg(if bit { p1 } else { p0 });
            self.st_acc += 16 * 65536 - c;
            bit
        } else {
            self.core.bit_raw(p0, bit)
        };
        let e = (((bit as i32) << 12) - (p1 as i32 >> 4)) * 2;
        for i in 0..n {
            let v = w[i] as i32 + ((((st[i] as i32 * 2 * e) >> 16) + 1) >> 1);
            w[i] = v.clamp(-32768, 32767) as i16;
        }
        bit
    }

    fn pm_bit_w(&mut self, idx: usize, st: &[i16], bit: bool, n: usize) -> bool {
        let mut w = self.sg_w[idx];
        let bit = self.pm_mix(&mut w, st, bit, n);
        self.sg_w[idx] = w;
        bit
    }

    fn pvq_sign(&mut self, a: i32, mag: i32, neg: bool) -> bool {
        let b = self.pvq_b as usize;
        let ls = self.pvq_ls;
        let db = bkt9(a - self.pvq_la).min(5);
        let mb = bkt9(mag).min(5);
        if self.pvq_dens < 4 {
            return self.core.p_sign(neg);
        }
        let ci0 = ((ls * 4 + db.min(3)) * 6 + mb) * 6 + self.pvq_dens.min(5);
        let ci1 = 432 + ((b as i32 * 3 + ls) * 3 + db.min(2)) * 6 + self.pvq_dens.min(5);
        let ci2 = 1566 + ((ls * 3 + db.min(2)) * 9 + bkt9(mag)) * 2 + (self.pvq_r & 1);
        let mut st = [0i16; 8];
        st[0] = self.pm_stc(self.sn_p[ci0 as usize]);
        st[1] = self.pm_stc(self.sn_p[ci1 as usize]);
        st[2] = self.pm_stc(self.sn_p[ci2 as usize]);
        st[3] = 256;
        let w = 32 + ls * 4 + db.min(3);
        let bit = self.pm_bit_w(w as usize, &st, neg, 8);
        for ci in [ci0, ci1, ci2] {
            let p = &mut self.sn_p[ci as usize];
            let n = &mut self.sn_n[ci as usize];
            *p = core::rc_adapt(*p, n, 255, bit);
        }
        bit
    }

    fn pctx_tree(&mut self, band: i32, dep: i32, n: i32, k: i32) -> usize {
        let v = (self.ctx.spread & 3) | ((self.ctx.trans & 1) << 2);
        let key = ((v as u64) << 24)
            | ((band as u64) << 19)
            | (((dep.min(7)) as u64) << 16)
            | ((n as u64) << 8)
            | (k as u64);
        let pr = self.prior_split(n / 2, n - n / 2, k);
        self.core.ctx_find(key, pr)
    }

    fn pvq_node(
        &mut self,
        b: i32,
        mut a: i32,
        mut n: i32,
        mut k: i32,
        mut dep: i32,
        mut par: i32,
        y: &mut [i32],
    ) {
        let off = self.pvq_off;
        loop {
            if k == 0 {
                return;
            }
            if n == 1 {
                let at = (a - off) as usize;
                let neg = if self.decode { false } else { y[at] < 0 };
                let neg = self.pvq_sign(a, k, neg);
                y[at] = if neg { -k } else { k };
                self.pvq_ls = 1 + i32::from(neg);
                self.pvq_la = a;
                return;
            }
            let n1 = n / 2;
            let mut kk = if self.decode {
                0
            } else {
                self.pvq_cum[(a - off) as usize + n1 as usize] - self.pvq_cum[(a - off) as usize]
            };
            let opt = if dep < 4 {
                self.pvq_opt[dep as usize]
            } else {
                0
            };
            if self.om_stat && dep < self.pvq_smax {
                self.pvq_cost(dep, n, k, a, n1, par, kk);
            } else if opt == 2 {
                kk = self.pvq_splitx(dep, n, k, a, n1, par, kk);
            } else if opt == 1 {
                kk = self.pvq_split(dep, n, k, a, n1, par, kk);
            } else if opt == 0 && self.cfg.blend != 0 && self.cfg.lev >= 7 {
                kk = self.pvq_blend(dep, n, k, a, n1, par, kk);
            } else {
                let ctx = self.pctx_tree(b, dep, n, k);
                self.core.ctx_code(ctx, 128, 65536, &mut kk);
            }
            let pr = if kk * 4 * n > k * n1 * 5 {
                2
            } else if kk * 5 * n < k * n1 * 4 {
                0
            } else {
                1
            };
            if self.pvq_ext {
                if k >= 2 {
                    let dv = kk * 256 / k - n1 * 256 / n;
                    self.pvq_cc += dv.abs();
                    self.pvq_nc += 1;
                }
                if dep < 9 {
                    self.pvq_sh[dep as usize] = 1 + pr;
                    self.pvq_sh[dep as usize + 1] = 0;
                }
                self.pvq_right = false;
            }
            self.pvq_node(b, a, n1, kk, dep + 1, 1 + pr, y);
            if self.pvq_ext {
                self.pvq_right = true;
            }
            par = 3 - pr;
            a += n1;
            n -= n1;
            k -= kk;
            dep += 1;
        }
    }

    fn px_reset(&mut self) {
        for w in self.px_w.iter_mut() {
            *w = [2731, 2731, 2731, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        }
        self.px_p.fill(0x8000);
        self.px_n.fill(0);
        self.px_e.fill(0x8000);
        self.px_en.fill(0);
    }

    fn ps_idx(b: usize, r: usize, i: usize) -> usize {
        (b * 4 + r) * 256 + i
    }

    fn ps_reset(&mut self) {
        for b in 0..NB {
            for r in 0..4 {
                self.ps_cf[b][r] = -1;
                self.ps_pf[b][r] = -1;
                self.ps_pf2[b][r] = -1;
                self.ps_ag[b][r] = 0;
                self.ps_dg[b][r] = 0;
                self.ps_rate[b][r] = 0;
            }
        }
        if self.cfg.lev >= 7 {
            self.ps_cur.fill(0);
            self.ps_prev.fill(0);
            self.ps_prev2.fill(0);
        }
    }

    fn ps_open(&mut self, b: usize, r: usize) {
        if self.ps_cf[b][r] == self.ctx.frame {
            return;
        }
        for i in 0..256 {
            self.ps_prev2[Self::ps_idx(b, r, i)] = self.ps_prev[Self::ps_idx(b, r, i)];
        }
        self.ps_pf2[b][r] = self.ps_pf[b][r];
        for i in 0..256 {
            self.ps_prev[Self::ps_idx(b, r, i)] = self.ps_cur[Self::ps_idx(b, r, i)];
        }
        self.ps_pf[b][r] = self.ps_cf[b][r];
        for i in 0..256 {
            self.ps_cur[Self::ps_idx(b, r, i)] = 0;
        }
        self.ps_cf[b][r] = self.ctx.frame;
        self.ps_ag[b][r] = 0;
        self.ps_dg[b][r] = 0;
    }

    fn ps_store(&mut self, b: usize, r: usize, off: i32, n: i32, y: &[i32]) {
        for j in 0..n as usize {
            if off as usize + j < 256 {
                self.ps_cur[Self::ps_idx(b, r, off as usize + j)] = y[j] as i16;
            }
        }
        if self.ps_ag[b][r] + self.ps_dg[b][r] != 0 {
            let q = self.ps_ag[b][r] * 65535 / (self.ps_ag[b][r] + self.ps_dg[b][r]);
            let old = self.ps_rate[b][r] as i32;
            self.ps_rate[b][r] = (old + ((q - old) >> 3)) as u16;
        }
    }

    fn pvq_pre(pre: &mut [u32; 257], src: &[i16], b: usize, r: usize, off: i32, n: i32) {
        pre[off as usize] = 0;
        for j in off as usize..(off + n) as usize {
            pre[j + 1] = pre[j] + (src[Self::ps_idx(b, r, j)] as i32).unsigned_abs();
        }
    }

    fn st_lginit(&mut self) {
        if self.st_lgt_ready {
            return;
        }
        self.st_lgt_ready = true;
        for i in 0..=32768usize {
            self.st_lgt[i] = sc::lg_frac(32768 + i as u32, 15, 16) as u16;
        }
    }

    fn st_lg(&mut self, x: u32) -> u64 {
        if x == 0 {
            return 0;
        }
        self.st_lginit();
        let e = 31 - x.leading_zeros() as i32;
        let (m, e) = if e <= 15 {
            (x << (15 - e), e)
        } else {
            let mut m = ((x as u64 + (1u64 << (e - 16))) >> (e - 15)) as u32;
            let mut e = e;
            if m == 65536 {
                m = 32768;
                e += 1;
            }
            (m, e)
        };
        e as u64 * 65536 + self.st_lgt[(m - 32768) as usize] as u64
    }

    fn pvq_share(pre: &[u32; 257], a: i32, n1: i32, n: i32) -> i32 {
        let l = pre[(a + n1) as usize] - pre[a as usize];
        let r = pre[(a + n) as usize] - pre[(a + n1) as usize];
        if l + r == 0 {
            return 1;
        }
        2 + ((l * 7 / (l + r)) as i32).min(6)
    }

    fn ps_cls(&self) -> i32 {
        (self.ctx.spread & 3) | ((self.ctx.trans & 1) << 2)
    }

    fn prior_feat(&mut self, n: i32, k: i32) -> usize {
        let key = (0xA200_0000u64 << 32) | ((n as u64) << 9) | k as u64;
        if let Some(i) = self.core.prior_ix_get(key) {
            return i;
        }
        let p0 = self.prior_split(n / 2, n - n / 2, k);
        let f = self.core.prior_freq(p0).to_vec();
        let ft: u32 = f.iter().map(|&x| x as u32).sum();
        self.core.prior_build(
            key,
            &f.iter().map(|&x| x as u32).collect::<Vec<_>>(),
            ft,
            2048,
        )
    }

    fn pctx_off(&mut self, band: i32, dep: i32, n: i32, k: i32, aux: i32, v: i32) -> usize {
        let pr = if aux != 0 {
            self.prior_feat(n, k)
        } else {
            self.prior_split(n / 2, n - n / 2, k)
        };
        let key = ((aux as u64) << 30)
            | ((v as u64) << 24)
            | ((band as u64) << 19)
            | (((dep.min(7)) as u64) << 16)
            | ((n as u64) << 8)
            | k as u64;
        self.core.ctx_find(key, pr)
    }

    fn pvq_tabs(&mut self, dep: i32, n: i32, k: i32, sp: i32, sx: i32, par: i32) -> [usize; 3] {
        let v = self.ps_cls();
        let b = self.pvq_b;
        let o0 = self.pctx_off(b, dep, n, k, 0, v);
        let o1 = if sx != 0 {
            self.pctx_off(b, dep, n, k, 2, sx)
        } else if sp != 0 {
            self.pctx_off(b, dep, n, k, 1, sp)
        } else {
            usize::MAX
        };
        let o2 = if par != 0 {
            self.pctx_off(b, dep, n, k, 3, par)
        } else {
            usize::MAX
        };
        [o0, o1, o2]
    }

    fn pvq_count(&mut self, o: &[usize; 3], k: i32) {
        if self.st_virt {
            return;
        }
        for &c in o {
            if c != usize::MAX {
                self.core.ctx_update_pub(c, k as usize, 128, 65536);
            }
        }
    }

    fn pm_st2(&mut self, l: u32, r: u32) -> i16 {
        let d = ((self.pm_lg(r) - self.pm_lg(l)) * 177) >> 8;
        d.clamp(-2047, 2047) as i16
    }

    fn pm_bit_p(&mut self, idx: usize, st: &[i16], bit: bool) -> bool {
        let mut w = self.pm_w[idx];
        let bit = self.pm_mix(&mut w, st, bit, PM_NI);
        self.pm_w[idx] = w;
        bit
    }

    fn pm_learn_p(&mut self, ci: usize, bit: bool) {
        let p = self.pm_p[ci];
        let mut n = self.pm_n[ci];
        self.pm_p[ci] = core::rc_adapt(p, &mut n, 255, bit);
        self.pm_n[ci] = n;
    }

    fn pvq_khat(k: i32, l: u32, t: u32) -> i32 {
        if t == 0 {
            -1
        } else {
            ((((k as u64) * l as u64) << 8) / t as u64) as i32
        }
    }

    fn pvq_rel(mid: i32, kq: i32) -> i32 {
        if kq < 0 {
            0
        } else {
            let d = mid * 256 - kq;
            let m = d.abs();
            let b = if m <= 128 {
                0
            } else if m <= 384 {
                1
            } else if m <= 768 {
                2
            } else if m <= 1536 {
                3
            } else {
                4
            };
            1 + b + i32::from(d > 0) * 5
        }
    }

    fn pvq_split(&mut self, dep: i32, n: i32, k: i32, a: i32, n1: i32, par: i32, kk: i32) -> i32 {
        let mut sp = 0;
        let mut sx = 0;
        let mut kx = -1;
        let mut kp = -1;
        if self.pvq_hp {
            sp = Self::pvq_share(&self.pvq_pp, a, n1, n);
            kp = Self::pvq_khat(
                k,
                self.pvq_pp[(a + n1) as usize] - self.pvq_pp[a as usize],
                self.pvq_pp[(a + n) as usize] - self.pvq_pp[a as usize],
            );
        }
        if self.pvq_hx {
            sx = Self::pvq_share(&self.pvq_px, a, n1, n);
            kx = Self::pvq_khat(
                k,
                self.pvq_px[(a + n1) as usize] - self.pvq_px[a as usize],
                self.pvq_px[(a + n) as usize] - self.pvq_px[a as usize],
            );
        }
        let o = self.pvq_tabs(dep, n, k, sp, sx, par);
        let nk = (k + 1) as usize;
        let mut cum = [vec![0u32; nk + 1], vec![0u32; nk + 1], vec![0u32; nk + 1]];
        let t1 = o[1] != usize::MAX;
        let t2 = o[2] != usize::MAX;
        for (ci, &oc) in o.iter().enumerate() {
            if oc == usize::MAX {
                continue;
            }
            let f = self.core.ctx_freq(oc).to_vec();
            for j in 0..nk {
                cum[ci][j + 1] = cum[ci][j] + f[j];
            }
        }
        let b = self.pvq_b;
        let cb = ((((b * 4 + dep) * 40 + sp) * 10 + sx) * 4 + par) as usize;
        let bk = bkt9(k);
        let mut lo = 0i32;
        let mut hi = k + 1;
        let mut step = 0i32;
        while hi - lo > 1 {
            let sb = step.min(3);
            let half = (cum[0][hi as usize] - cum[0][lo as usize]) / 2;
            let mut ma = (lo + 1) as u32;
            let mut mb = (hi - 1) as u32;
            while ma < mb {
                let m = (ma + mb) / 2;
                if cum[0][(m + 1) as usize] - cum[0][lo as usize] > half {
                    mb = m;
                } else {
                    ma = m + 1;
                }
            }
            let mid = ma as i32;
            let mut st = [0i16; PM_NI];
            st[0] = self.pm_st2(
                cum[0][mid as usize] - cum[0][lo as usize],
                cum[0][hi as usize] - cum[0][mid as usize],
            );
            if t1 {
                st[1] = self.pm_st2(
                    cum[1][mid as usize] - cum[1][lo as usize],
                    cum[1][hi as usize] - cum[1][mid as usize],
                );
            }
            if t2 {
                st[2] = self.pm_st2(
                    cum[2][mid as usize] - cum[2][lo as usize],
                    cum[2][hi as usize] - cum[2][mid as usize],
                );
            }
            let up = i32::from(mid * 2 > k);
            let ci0 = cb + (sb * 400) as usize;
            let ci1 = (PM_CX as i32
                + (((dep * 4 + sb) * 11 + Self::pvq_rel(mid, kx)) * 9 + bk) * 2
                + up) as usize;
            let ci2 = (PM_CP as i32
                + (((dep * 4 + sb) * 11 + Self::pvq_rel(mid, kp)) * 9 + bk) * 2
                + up) as usize;
            let p0 = [self.pm_p[ci0], self.pm_p[ci1], self.pm_p[ci2]];
            for i in 0..3 {
                st[3 + i] = self.pm_stc(p0[i]);
            }
            st[6] = 256;
            st[7] = 0;
            let row = ((((dep * 4 + sb) * 9 + bk) * 4) + i32::from(sx > 0) * 2 + i32::from(sp > 0))
                as usize;
            let bit = self.pm_bit_p(row, &st, kk >= mid);
            self.pm_learn_p(ci0, bit);
            self.pm_learn_p(ci1, bit);
            self.pm_learn_p(ci2, bit);
            if bit {
                lo = mid;
            } else {
                hi = mid;
            }
            step += 1;
        }
        self.pvq_count(&o, lo);
        lo
    }

    fn pm_bit_px(&mut self, idx: usize, st: &[i16], bit: bool, n: usize) -> bool {
        let mut w = self.px_w[idx];
        let bit = self.pm_mix(&mut w, st, bit, n);
        self.px_w[idx] = w;
        bit
    }

    fn pm_learn_px_p(&mut self, ci: usize, bit: bool) {
        let p = self.px_p[ci];
        let mut n = self.px_n[ci];
        self.px_p[ci] = core::rc_adapt(p, &mut n, 255, bit);
        self.px_n[ci] = n;
    }

    fn pm_learn_px_e(&mut self, i: usize, ci: usize, bit: bool) {
        let at = i * PX_NC + ci;
        let p = self.px_e[at];
        let mut n = self.px_en[at];
        self.px_e[at] = core::rc_adapt(p, &mut n, 255, bit);
        self.px_en[at] = n;
    }

    fn pvq_cost(&mut self, dep: i32, n: i32, k: i32, a: i32, n1: i32, par: i32, kk: i32) {
        let mut sp = 0;
        let mut sx = 0;
        if self.pvq_hp {
            sp = Self::pvq_share(&self.pvq_pp, a, n1, n);
        }
        if self.pvq_hx {
            sx = Self::pvq_share(&self.pvq_px, a, n1, n);
        }
        self.st_virt = true;
        self.st_acc = 0;
        self.pvq_blend(dep, n, k, a, n1, par, kk);
        self.st_cost[dep as usize][0] += self.st_acc;
        self.st_acc = 0;
        self.pvq_split(dep, n, k, a, n1, par, kk);
        self.st_cost[dep as usize][1] += self.st_acc;
        if self.pvq_ext {
            self.st_acc = 0;
            self.pvq_splitx(dep, n, k, a, n1, par, kk);
            self.st_cost[dep as usize][2] += self.st_acc;
        }
        self.st_virt = false;
        self.st_n[dep as usize] += 1;
        let o = self.pvq_tabs(dep, n, k, sp, sx, par);
        self.pvq_count(&o, k);
    }

    fn pvq_pick(&mut self, lam: i32) {
        const PO_T: [u64; 3] = [0, 2, 3];
        let no = if self.pvq_xok { 3usize } else { 2usize };
        let smax = self.pvq_smax as usize;
        let mut base = 0u64;
        let mut n = 1u64;
        for i in 0..smax {
            base += self.st_cost[i][self.pvq_dflt[i] as usize];
            n *= no as u64;
        }
        let mut best = 0u64;
        let mut have = false;
        for j in 0..n {
            let mut tot = 0u64;
            let mut v = 0u64;
            let mut r = j;
            for i in 0..smax {
                let o = (r % no as u64) as usize;
                r /= no as u64;
                tot += self.st_cost[i][o];
                v += self.st_cost[i][o] + ((lam as u64 * PO_T[o] * self.st_n[i] as u64) << 8);
            }
            if tot > base || (have && v >= best) {
                continue;
            }
            best = v;
            have = true;
            let mut r = j;
            for i in 0..smax {
                self.pvq_opt[i] = (r % no as u64) as u8;
                r /= no as u64;
            }
        }
    }

    fn pvq_splitx(
        &mut self,
        dep: i32,
        n: i32,
        k: i32,
        a: i32,
        n1: i32,
        par: i32,
        mut kk: i32,
    ) -> i32 {
        let mut sp = 0;
        let mut sx = 0;
        let mut kx = -1;
        let mut kp = -1;
        let mut k2 = -1;
        if self.pvq_hp {
            sp = Self::pvq_share(&self.pvq_pp, a, n1, n);
            kp = Self::pvq_khat(
                k,
                self.pvq_pp[(a + n1) as usize] - self.pvq_pp[a as usize],
                self.pvq_pp[(a + n) as usize] - self.pvq_pp[a as usize],
            );
        }
        if self.pvq_hx {
            sx = Self::pvq_share(&self.pvq_px, a, n1, n);
            kx = Self::pvq_khat(
                k,
                self.pvq_px[(a + n1) as usize] - self.pvq_px[a as usize],
                self.pvq_px[(a + n) as usize] - self.pvq_px[a as usize],
            );
        }
        if self.pvq_hp2 {
            k2 = Self::pvq_khat(
                k,
                self.pvq_pp2[(a + n1) as usize] - self.pvq_pp2[a as usize],
                self.pvq_pp2[(a + n) as usize] - self.pvq_pp2[a as usize],
            );
        }
        let d = if self.pvq_hp {
            k - (self.pvq_pp[(a + n) as usize] - self.pvq_pp[a as usize]) as i32
        } else {
            0
        };
        let f0 = if !self.pvq_hp {
            0
        } else if d < -4 {
            1
        } else if d < -1 {
            2
        } else if d == -1 {
            3
        } else if d == 0 {
            4
        } else if d == 1 {
            5
        } else if d <= 4 {
            6
        } else {
            7
        };
        let f1 = if self.pvq_hp2 {
            Self::pvq_share(&self.pvq_pp2, a, n1, n)
        } else {
            0
        };
        let f2 = (if dep >= 2 {
            self.pvq_sh[(dep - 2) as usize]
        } else {
            0
        }) * 4
            + if self.pvq_right {
                self.pvq_sh[dep as usize]
            } else {
                0
            };
        let f3 = if self.pvq_nc != 0 {
            1 + (self.pvq_cc / (self.pvq_nc * 16)).min(7)
        } else {
            0
        };
        let o = self.pvq_tabs(dep, n, k, sp, sx, par);
        let nk = (k + 1) as usize;
        let mut cum = [vec![0u32; nk + 1], vec![0u32; nk + 1], vec![0u32; nk + 1]];
        let t1 = o[1] != usize::MAX;
        let t2 = o[2] != usize::MAX;
        for (ci, &oc) in o.iter().enumerate() {
            if oc == usize::MAX {
                continue;
            }
            let f = self.core.ctx_freq(oc).to_vec();
            for j in 0..nk {
                cum[ci][j + 1] = cum[ci][j] + f[j];
            }
        }
        let b = self.pvq_b;
        let cb = ((((b * 4 + dep) * 40 + sp) * 10 + sx) * 4 + par) as usize;
        let bk = bkt9(k);
        let ku = ((k as i64 * n1 as i64) << 8) as i32 / n;
        let mut lo = 0i32;
        let mut hi = k + 1;
        let mut step = 0i32;
        while hi - lo > 1 {
            let sb = step.min(3);
            let half = (cum[0][hi as usize] - cum[0][lo as usize]) / 2;
            let mut ma = (lo + 1) as u32;
            let mut mb = (hi - 1) as u32;
            while ma < mb {
                let m = (ma + mb) / 2;
                if cum[0][(m + 1) as usize] - cum[0][lo as usize] > half {
                    mb = m;
                } else {
                    ma = m + 1;
                }
            }
            let mid = ma as i32;
            let up = i32::from(mid * 2 > k);
            let mut st = [0i16; 16];
            st[0] = self.pm_st2(
                cum[0][mid as usize] - cum[0][lo as usize],
                cum[0][hi as usize] - cum[0][mid as usize],
            );
            if t1 {
                st[1] = self.pm_st2(
                    cum[1][mid as usize] - cum[1][lo as usize],
                    cum[1][hi as usize] - cum[1][mid as usize],
                );
            }
            if t2 {
                st[2] = self.pm_st2(
                    cum[2][mid as usize] - cum[2][lo as usize],
                    cum[2][hi as usize] - cum[2][mid as usize],
                );
            }
            let ci0 = cb + (sb * 400) as usize;
            let ci1 = (PM_CX as i32
                + (((dep * 4 + sb) * 11 + Self::pvq_rel(mid, kx)) * 9 + bk) * 2
                + up) as usize;
            let ci2 = (PM_CP as i32
                + (((dep * 4 + sb) * 11 + Self::pvq_rel(mid, kp)) * 9 + bk) * 2
                + up) as usize;
            let p0 = [self.px_p[ci0], self.px_p[ci1], self.px_p[ci2]];
            for i in 0..3 {
                st[3 + i] = self.pm_stc(p0[i]);
            }
            st[6] = 256;
            let ce0 = (((dep * 4 + sb) * 16 + f0) * 11 + Self::pvq_rel(mid, kp)) * 2 + up;
            let ce1 = (((dep * 4 + sb) * 16 + f1) * 11 + Self::pvq_rel(mid, k2)) * 2 + up;
            let ce2 = (((dep * 4 + sb) * 16 + f2) * 11 + Self::pvq_rel(mid, ku)) * 2 + up;
            let ce3 = (((dep * 4 + sb) * 16 + f3) * 11 + Self::pvq_rel(mid, ku)) * 2 + up;
            let ce = [ce0 as usize, ce1 as usize, ce2 as usize, ce3 as usize];
            let e0 = [
                self.px_e[ce[0]],
                self.px_e[PX_NC + ce[1]],
                self.px_e[2 * PX_NC + ce[2]],
                self.px_e[3 * PX_NC + ce[3]],
            ];
            for i in 0..4 {
                st[7 + i] = self.pm_stc(e0[i]);
            }
            for i in 11..16 {
                st[i] = 0;
            }
            let row = ((((dep * 4 + sb) * 9 + bk) * 4) + i32::from(sx > 0) * 2 + i32::from(sp > 0))
                as usize;
            let bit = self.pm_bit_px(row, &st, kk >= mid, 16);
            self.pm_learn_px_p(ci0, bit);
            self.pm_learn_px_p(ci1, bit);
            self.pm_learn_px_p(ci2, bit);
            for i in 0..4 {
                self.pm_learn_px_e(i, ce[i], bit);
            }
            if bit {
                lo = mid;
            } else {
                hi = mid;
            }
            step += 1;
        }
        self.pvq_count(&o, lo);
        kk = lo;
        kk
    }

    fn bl_cum(&mut self, dep: i32, n: i32, k: i32, a: i32, n1: i32, par: i32, x: &mut Blx) -> u32 {
        let mut sp = 0;
        let mut sx = 0;
        if self.pvq_hp {
            sp = Self::pvq_share(&self.pvq_pp, a, n1, n);
        }
        if self.pvq_hx {
            sx = Self::pvq_share(&self.pvq_px, a, n1, n);
        }
        x.o = self.pvq_tabs(dep, n, k, sp, sx, par);
        x.row = ((dep.min(7) * 9 + bkt9(k)) * 4) as usize
            + usize::from(x.o[1] != usize::MAX) * 2
            + usize::from(x.o[2] != usize::MAX);
        x.nt = 0;
        x.ws = 0;
        for j in 0..3 {
            if x.o[j] != usize::MAX {
                x.ix[x.nt] = j;
                x.ws += self.bl_w[x.row][j];
                x.nt += 1;
            }
        }
        for i in 0..x.nt {
            let j = x.ix[i];
            let f = self.core.ctx_freq(x.o[j]).to_vec();
            let (pt, tt) = self.core.ctx_totals(x.o[j]);
            let wv = (self.bl_w[x.row][j] as u64 * 32768 / x.ws.max(1) as u64) as u32;
            x.r[i] = (wv << 16) / (pt + tt).max(1);
            x.f[i] = f;
        }
        let nk = (k + 1) as usize;
        x.cum[0] = 0;
        for j in 0..nk {
            let mut t = 0u32;
            for i in 0..x.nt {
                // C multiplies and accumulates in 32-bit unsigned arithmetic.
                t = t.wrapping_add(x.f[i][j].wrapping_mul(x.r[i]));
            }
            x.cum[j + 1] = x.cum[j] + 1 + (t >> 16);
        }
        x.cum[nk]
    }

    fn bl_learn(&mut self, x: &Blx, k: i32) {
        if x.nt > 1 {
            let mut c = [0u32; 3];
            let mut tot = 0u32;
            for i in 0..x.nt {
                c[i] = self.core.ctx_freq(x.o[x.ix[i]])[k as usize].wrapping_mul(x.r[i]) >> 16;
                tot += c[i];
            }
            if tot != 0 {
                for i in 0..x.nt {
                    let tgt = (c[i] as u64 * x.ws as u64 / tot as u64) as i32;
                    let j = x.ix[i];
                    let v = self.bl_w[x.row][j] + ((tgt - self.bl_w[x.row][j]) >> self.bl_lr);
                    self.bl_w[x.row][j] = v.max(512);
                }
            }
        }
        let o = x.o;
        self.pvq_count(&o, k);
    }

    fn pvq_blend(
        &mut self,
        dep: i32,
        n: i32,
        k: i32,
        a: i32,
        n1: i32,
        par: i32,
        mut kk: i32,
    ) -> i32 {
        let mut x = Blx {
            o: [usize::MAX; 3],
            r: [0; 3],
            nt: 0,
            ix: [0; 3],
            row: 0,
            ws: 0,
            f: [Vec::new(), Vec::new(), Vec::new()],
            cum: [0; cwrs::CW_N + 3],
        };
        let ft = self.bl_cum(dep, n, k, a, n1, par, &mut x);
        let nk = (k + 1) as usize;
        if self.st_virt {
            self.st_acc += self.st_lg(ft) - self.st_lg(x.cum[kk as usize + 1] - x.cum[kk as usize]);
        } else if self.decode {
            self.core.norm();
            let (code, range) = self.core.code_range();
            let e = range / ft;
            let s = (code / e).min(ft - 1);
            let mut z = 0usize;
            while z + 1 < nk && x.cum[z + 1] <= s {
                z += 1;
            }
            self.core.set_code_range(
                code - e * x.cum[z],
                if z + 1 < nk {
                    e * (x.cum[z + 1] - x.cum[z])
                } else {
                    range - e * x.cum[z]
                },
            );
            kk = z as i32;
        } else {
            self.core
                .enc_cum(x.cum[kk as usize], x.cum[kk as usize + 1], ft);
        }
        self.bl_learn(&x, kk);
        kk
    }

    fn pvq_open(&mut self, b: i32, r: i32, off: i32, n: i32, k: i32) {
        let pr = if r == 1 {
            0
        } else if r == 3 {
            2
        } else {
            -1
        };
        self.ps_open(b as usize, r as usize);
        self.pvq_b = b;
        self.pvq_r = r;
        self.pvq_off = off;
        self.pvq_hp = self.ps_pf[b as usize][r as usize] == self.ctx.frame - 1;
        self.pvq_hx = pr >= 0 && self.ps_cf[b as usize][pr as usize] == self.ctx.frame;
        self.pvq_ls = 0;
        self.pvq_la = off;
        self.pvq_dens = bkt9(k * 4 / n.max(1));
        if self.pvq_hp {
            Self::pvq_pre(
                &mut self.pvq_pp,
                &self.ps_prev,
                b as usize,
                r as usize,
                off,
                n,
            );
        }
        if self.pvq_hx {
            Self::pvq_pre(
                &mut self.pvq_px,
                &self.ps_cur,
                b as usize,
                pr as usize,
                off,
                n,
            );
        }
        if self.pvq_ext {
            self.pvq_hp2 = self.ps_pf2[b as usize][r as usize] == self.ctx.frame - 2;
            self.pvq_cc = 0;
            self.pvq_nc = 0;
            self.pvq_right = false;
            if self.pvq_hp2 {
                Self::pvq_pre(
                    &mut self.pvq_pp2,
                    &self.ps_prev2,
                    b as usize,
                    r as usize,
                    off,
                    n,
                );
            }
        }
    }

    fn pvq_code(&mut self, b: i32, n: i32, k: i32, y: &mut [i32]) {
        let r = self.ctx.pvqrole & 3;
        let off = if self.ctx.pvqoff < 0 || self.ctx.pvqoff + n > 256 {
            0
        } else {
            self.ctx.pvqoff
        };
        self.pvq_b = b;
        self.pvq_r = r;
        self.pvq_off = off;
        self.pvq_ls = 0;
        self.pvq_la = off;
        self.pvq_dens = bkt9(k * 4 / n.max(1));
        if !self.decode {
            self.pvq_cum[0] = 0;
            for j in 0..n as usize {
                self.pvq_cum[j + 1] = self.pvq_cum[j] + y[j].abs();
            }
        }
        if self.cfg.lev < 7 {
            if self.decode {
                self.flat_dec(b, n, k, 0, y);
            } else {
                self.flat_enc(b, n, k, 0, y, 0);
            }
            return;
        }
        self.pvq_open(b, r, off, n, k);
        if self.decode {
            for v in y.iter_mut().take(n as usize) {
                *v = 0;
            }
        }
        self.pvq_node(b, off, n, k, 0, 0, y);
        self.ps_store(b as usize, r as usize, off, n, y);
    }

    fn pvq_note(&mut self, b: i32, n: i32, k: i32, v: u32) {
        let r = (self.ctx.pvqrole & 3) as usize;
        let off = if self.ctx.pvqoff < 0 || self.ctx.pvqoff + n > 256 {
            0
        } else {
            self.ctx.pvqoff
        };
        let mut y = [0i32; cwrs::CW_N + 2];
        self.cw.dec(n, k, v, &mut y);
        self.ps_open(b as usize, r);
        self.ps_store(b as usize, r, off, n, &y);
    }

    fn acm_op(&mut self, op: &mut Op, pdf: opa::Pdf) -> i32 {
        self.acm_opno += 1;
        let acmt = self.cfg.feat & (OF_ACMX | OF_ACMQ) != 0;
        let b = self.ctx.band.clamp(0, NB as i32 - 1);
        let c = (self.ctx.ch & 1) as usize;
        let nb = op.ftb as i32;
        let mut ctx_opt = None;
        let mut inc = 0;
        let mut cap = 0;
        let mut kind = 2; // OPA_CUM
        let mut p1 = 0u32;
        let mut split = false;
        let mut pp = None;
        let mut th_me = None;
        let mut pvq_n = 0;
        let mut pvq_k = 0;
        if acmt {
            self.fr_sync();
            match op.kind {
                OpKind::Icdf => {
                    if let opa::Pdf::U8(table) = pdf {
                        let id = core::tab_hash(table, false, op.ftb);
                        let pr =
                            self.core
                                .prior_icdf(id, table, op.ftb, self.kp_scale(OpKind::Icdf));
                        let key = id
                            ^ ((op.site as u64) << 40)
                            ^ ((self.site_hist[op.site as usize] as u64) << 3);
                        ctx_opt = Some(self.core.ctx_find(key, pr));
                        inc = self.kp_inc(OpKind::Icdf);
                        cap = self.kp_cap(OpKind::Icdf);
                    }
                }
                OpKind::Icdf16 => {
                    if let opa::Pdf::U16(table) = pdf {
                        let id = core::tab_hash16(table, op.ftb);
                        let pr = self.core.prior_icdf16(
                            id,
                            table,
                            op.ftb,
                            self.kp_scale(OpKind::Icdf16),
                        );
                        let key = id
                            ^ ((op.site as u64) << 40)
                            ^ ((self.site_hist[op.site as usize] as u64) << 3);
                        ctx_opt = Some(self.core.ctx_find(key, pr));
                        inc = self.kp_inc(OpKind::Icdf16);
                        cap = self.kp_cap(OpKind::Icdf16);
                    }
                }
                OpKind::Logp => {
                    let key = self.logp_key(op, b);
                    let init = (65535u32 - (65536u32 >> op.ftb.min(15))) as u16;
                    let slot = self.core.bin_slot(key, init);
                    pp = Some(slot);
                    kind = 1;
                    p1 = 65536 - self.core.bin_prob(slot) as u32;
                }
                OpKind::Laplace => {
                    let pr = self.core.prior_laplace(
                        op.aux,
                        op.ftb as i32,
                        self.kp_scale(OpKind::Laplace),
                    );
                    let mut q5 = 0;
                    let key = self.lap_key(b, c, false, &mut q5);
                    ctx_opt = Some(self.core.ctx_find(key, pr));
                    inc = self.kp_inc(OpKind::Laplace);
                    cap = self.kp_cap(OpKind::Laplace);
                }
                OpKind::Theta => {
                    let (ctx, me, _qn) = self.th_open_ctx(op, b);
                    ctx_opt = Some(ctx);
                    th_me = Some((me, op.nsym as i32 - 1));
                    inc = self.th_inc;
                    cap = self.kp_cap(OpKind::Theta);
                }
                OpKind::Uint => {
                    if op.site == crate::trace::site::OREC_S_CELT_PVQ {
                        let n = self.ctx.pvq_n;
                        let k = self.ctx.pvq_k;
                        let off = if self.ctx.pvqoff < 0 || self.ctx.pvqoff + n > 256 {
                            0
                        } else {
                            self.ctx.pvqoff
                        };
                        self.pvq_open(b, self.ctx.pvqrole & 3, off, n, k);
                        split = true;
                        pvq_n = n;
                        pvq_k = k;
                    } else if op.nsym <= 1024 {
                        let pr = self
                            .core
                            .prior_uniform(op.nsym as usize, self.kp_scale(OpKind::Uint));
                        let key =
                            (0x6000_0000u64 << 32) | ((op.site as u64) << 20) | op.nsym as u64;
                        ctx_opt = Some(self.core.ctx_find(key, pr));
                        inc = self.kp_inc(OpKind::Uint);
                        cap = self.kp_cap(OpKind::Uint);
                    }
                }
                OpKind::Bits => {
                    if op.site == crate::trace::site::OREC_S_CELT_FINE && (1..=8).contains(&nb) {
                        ctx_opt = Some(self.fine_ctx(b, c, nb));
                    } else if op.site == crate::trace::site::OREC_S_CELT_FINALISE && nb == 1 {
                        ctx_opt = Some(self.final_ctx(b, c));
                    } else if (1..=8).contains(&nb) && self.ctx.ftb == nb {
                        ctx_opt = Some(self.bits_ctx(b, c, nb, false));
                    }
                    inc = self.kp_inc(OpKind::Bits);
                    cap = self.kp_cap(OpKind::Bits);
                }
            }
        }
        let pri = if acmt {
            let (cum, n) = if let Some(c) = ctx_opt {
                let f = self.core.ctx_freq(c);
                let mut cum = vec![0u32; f.len() + 1];
                for i in 0..f.len() {
                    cum[i + 1] = cum[i] + f[i];
                }
                (cum, f.len())
            } else {
                (Vec::new(), 0)
            };
            Some(opa::OpaPri {
                kind,
                p1,
                cum,
                n,
                split,
            })
        } else {
            None
        };
        let mut o = self.opa.take().expect("acm model");
        o.op(self, op, self.decode, pdf, pri.as_ref());
        self.opa = Some(o);
        let v = op.v;
        if acmt {
            if let Some(ctx) = ctx_opt {
                let s = if op.kind == OpKind::Laplace {
                    if v + LAPW < 0 || v + LAPW >= LAPN - 1 {
                        LAPN - 1
                    } else {
                        v + LAPW
                    }
                } else {
                    v
                };
                let n = self.core.ctx_freq(ctx).len() as i32;
                self.core
                    .ctx_update_pub(ctx, s.clamp(0, n - 1) as usize, inc, cap);
            }
            match op.kind {
                OpKind::Icdf | OpKind::Icdf16 => self.icdf_note(op.site, b, c, v),
                OpKind::Logp => {
                    if let Some(slot) = pp {
                        self.core.bin_update(slot, v != 0);
                    }
                    self.logp_note(op.site, b, c, v);
                }
                OpKind::Laplace => self.lap_note(b, c, v),
                OpKind::Theta => {
                    if let Some((me, qn)) = th_me {
                        self.th_close_ctx(me, b, qn, v);
                    }
                }
                OpKind::Uint => {
                    if split {
                        self.pvq_note(b, pvq_n, pvq_k, v as u32);
                    }
                }
                OpKind::Bits => {
                    if op.site == crate::trace::site::OREC_S_CELT_FINE && (1..=8).contains(&nb) {
                        self.fine_upd(b, c, nb, v);
                        self.prev_fine[b as usize][c] = v;
                    } else if op.site == crate::trace::site::OREC_S_CELT_FINALISE && nb == 1 {
                        self.final_note(b, c, v);
                    }
                }
            }
        }
        if std::env::var_os("OADBG").is_some() {
            eprintln!(
                "OA op={} site={} k={} v={} fb={}",
                self.acm_opno, op.site, op.kind as u8, op.v, self.ctx.ftb
            );
        }
        op.v
    }

    fn th_open_ctx(&mut self, op: &Op, b: i32) -> (usize, usize, i32) {
        let qn = (op.nsym as i32 - 1).max(1);
        let mode = op.ftb as i32;
        let n = op.aux as i32;
        if self.ctx.cframe != self.th_frame {
            self.th_frame = self.ctx.cframe;
            self.th_band = -1;
            self.th_cur = [-1; NB];
        }
        if b != self.th_band {
            self.th_band = b;
            self.th_k = 0;
        } else {
            self.th_k += 1;
        }
        let _k = self.th_k.min(3);
        let pr = self.core.prior_theta(mode, qn, self.th_sc);
        let mut px = -1;
        let mut np = -1;
        let r = (self.ctx.pvqrole & 3) as i32;
        let st = i32::from(op.stereo);
        let me = self.th_at(b, r, st, self.ctx.pvqoff, n);
        let mut pt = None;
        if st == 0 && (r == 1 || r == 3) {
            pt = Some(self.th_at(b, r - 1, 0, self.ctx.pvqoff, n));
        }
        if let Some(p) = pt {
            if self.tn[p].frame == self.ctx.frame {
                px = Self::th_scale(self.tn[p].v as i32, self.tn[p].qn as i32, qn);
            }
        }
        let f = self.tn[me].frame;
        if f >= self.ctx.frame - 2 && f < self.ctx.frame {
            np = Self::th_scale(self.tn[me].v as i32, self.tn[me].qn as i32, qn);
        }
        let q = Self::th_q(px, np, qn + 1);
        let key = ((b as u64) << 24)
            | ((mode as u64) << 22)
            | ((bkt_n(n) as u64) << 19)
            | (((qn & 255) as u64) << 11)
            | (q as u64);
        (self.core.ctx_find(key, pr), me, qn)
    }

    fn th_close_ctx(&mut self, me: usize, b: i32, qn: i32, v: i32) {
        self.tn[me].v = v as i16;
        self.tn[me].qn = qn as u16;
        self.tn[me].frame = self.ctx.frame;
        if self.th_k == 0 {
            self.th_cur[b as usize] = v;
            self.th_curq[b as usize] = qn;
        }
    }

    fn om_uint(&mut self, op: &mut Op) -> i32 {
        self.enter();
        let b = self.b();
        let v = op.nsym;
        if self.ctx.pvq_k > 0 && v > 16 {
            self.pvq_killed = true;
            let nb = bkt_n(self.ctx.pvq_n) as u64;
            let kb = bkt_k(self.ctx.pvq_k) as u64;
            let key = (0x5000_0000u64 << 32) | ((b as u64) << 8) | (nb << 4) | kb;
            let slot = self.core.bin_slot(key, (65535 - (65536 >> 10)) as u16);
            let bi = b as usize;
            let nbi = nb as usize & 7;
            let kbi = kb as usize & 7;
            let last = self.last_pvq[bi][nbi][kbi];
            let hv = self.have_pvq[bi][nbi][kbi] && self.last_pvq_v[bi][nbi][kbi] == v;
            let mut rep = i32::from(!self.decode && hv && op.v as u32 == last);
            let ok = self.pvq_fits(self.ctx.pvq_n, self.ctx.pvq_k, v);
            if hv {
                self.core.p_bit(slot, &mut rep);
                if rep != 0 {
                    if self.cfg.lev >= 7 && ok {
                        let (n, k) = (self.ctx.pvq_n, self.ctx.pvq_k);
                        self.pvq_note(b, n, k, last);
                    }
                    self.ctx.pvq_k = 0;
                    op.v = last as i32;
                    return op.v;
                }
            }
            if self.cfg.lev != 0 && ok {
                // Flat tree.
                let n = self.ctx.pvq_n;
                let k = self.ctx.pvq_k;
                let mut y = [0i32; cwrs::CW_N + 2];
                if !self.decode {
                    self.cw.dec(n, k, op.v as u32, &mut y);
                }
                self.pvq_code(b, n, k, &mut y);
                if self.decode {
                    op.v = self.cw.enc(n, k, &y) as i32;
                }
            } else if self.cfg.lev == 0 && ok {
                let mut x = op.v as u32;
                self.core.p_uniform(&mut x, v);
                op.v = x as i32;
            } else {
                let mut x = if self.decode { 0 } else { op.v as u32 };
                if !self.decode && hv && x > last {
                    x -= 1;
                }
                self.core.p_uniform(&mut x, if hv { v - 1 } else { v });
                if self.decode {
                    if hv && x >= last {
                        x += 1;
                    }
                    op.v = x as i32;
                }
            }
            self.ctx.pvq_k = 0;
            self.last_pvq[bi][nbi][kbi] = op.v as u32;
            self.last_pvq_v[bi][nbi][kbi] = v;
            self.have_pvq[bi][nbi][kbi] = true;
            return op.v;
        }
        if v <= 1024 {
            let pr = self
                .core
                .prior_uniform(v as usize, self.kp_scale(OpKind::Uint));
            let key = (0x6000_0000u64 << 32) | ((op.site as u64) << 20) | (op.nsym as u64);
            let ctx = self.core.ctx_find(key, pr);
            let mut x = op.v;
            self.core.ctx_code(
                ctx,
                self.kp_inc(OpKind::Uint),
                self.kp_cap(OpKind::Uint),
                &mut x,
            );
            op.v = x;
        } else {
            let mut x = op.v as u32;
            self.core.p_uniform(&mut x, v);
            op.v = x as i32;
        }
        op.v
    }
}

impl Model for Balrogg {
    fn model_len(&self) -> usize {
        self.core.stream_bytes().len()
    }

    fn take_pvq_killed(&mut self) -> bool {
        let v = self.pvq_killed;
        self.pvq_killed = false;
        v
    }

    fn enc_state(&self) -> (u32, u32, u32, usize) {
        self.core.enc_state()
    }

    fn set_mode(&mut self, decode: bool) {
        self.decode = decode;
        self.core.decode = decode;
    }

    fn set_context(&mut self, ctx: &CeltContext) {
        self.ctx = *ctx;
    }

    fn icdf(&mut self, op: &mut Op) -> i32 {
        op.v
    }

    fn icdf_table(&mut self, op: &mut Op, table: &[u8]) -> i32 {
        self.enter();
        if self.cfg.acm != 0 {
            return self.acm_op(op, opa::Pdf::U8(table));
        }
        if self.cfg.oz != 0
            && (self.cfg.oz != 2 || op.site == crate::trace::site::OREC_S_CELT_COARSE_SMALL)
        {
            let v = self.oz_icdf_u8(op, table);
            self.oz_icdf_note(op, v);
            if self.cfg.oz == 2 {
                self.site_hist[op.site as usize] = v.clamp(0, 7) as u8;
            }
            op.v = v;
            return v;
        }
        let id = core::tab_hash(table, false, op.ftb);
        let b = self.b();
        let c = (self.ctx.ch & 1) as usize;
        let pr = self
            .core
            .prior_icdf(id, table, op.ftb, self.kp_scale(OpKind::Icdf));
        let key = id ^ ((op.site as u64) << 40) ^ ((self.site_hist[op.site as usize] as u64) << 3);
        let ctx = self.core.ctx_find(key, pr);
        let mut v = op.v;
        self.core.ctx_code(
            ctx,
            self.kp_inc(OpKind::Icdf),
            self.kp_cap(OpKind::Icdf),
            &mut v,
        );
        op.v = v;
        self.icdf_note(op.site, b, c, v);
        v
    }

    fn icdf16(&mut self, op: &mut Op) -> i32 {
        op.v
    }

    fn icdf16_table(&mut self, op: &mut Op, table: &[u16]) -> i32 {
        self.enter();
        if self.cfg.acm != 0 {
            return self.acm_op(op, opa::Pdf::U16(table));
        }
        if self.cfg.oz != 0
            && (self.cfg.oz != 2 || op.site == crate::trace::site::OREC_S_CELT_COARSE_SMALL)
        {
            let v = self.oz_icdf_u16(op, table);
            self.oz_icdf_note(op, v);
            if self.cfg.oz == 2 {
                self.site_hist[op.site as usize] = v.clamp(0, 7) as u8;
            }
            op.v = v;
            return v;
        }
        let id = core::tab_hash16(table, op.ftb);
        let b = self.b();
        let c = (self.ctx.ch & 1) as usize;
        let pr = self
            .core
            .prior_icdf16(id, table, op.ftb, self.kp_scale(OpKind::Icdf16));
        let key = id ^ ((op.site as u64) << 40) ^ ((self.site_hist[op.site as usize] as u64) << 3);
        let ctx = self.core.ctx_find(key, pr);
        let mut v = op.v;
        self.core.ctx_code(
            ctx,
            self.kp_inc(OpKind::Icdf16),
            self.kp_cap(OpKind::Icdf16),
            &mut v,
        );
        op.v = v;
        self.icdf_note(op.site, b, c, v);
        v
    }

    fn logp(&mut self, op: &mut Op) -> i32 {
        self.enter();
        if self.cfg.acm != 0 {
            return self.acm_op(op, opa::Pdf::None);
        }
        if self.cfg.oz != 0
            && (self.cfg.oz != 2 || op.site == crate::trace::site::OREC_S_CELT_COARSE_BIT)
        {
            let v = self.oz_logp(op);
            self.oz_logp_coarse(op, v);
            if self.cfg.oz == 2 {
                let h = &mut self.site_hist[op.site as usize];
                *h = (*h << 1 | v as u8) & 3;
            }
            op.v = v;
            return v;
        }
        let b = self.b();
        let c = (self.ctx.ch & 1) as usize;
        let key = self.logp_key(op, b);
        let init = (65535u32 - (65536u32 >> op.ftb.min(15))) as u16;
        let mut v = op.v;
        if self.cfg.side != 0 && self.cfg.feat & OF_SLOGP != 0 {
            let slot = self.core.bin_slot(key, init);
            let p0 = self.core.bin_prob(slot) as u32;
            let lm = self.ctx.lm & 3;
            let tr = self.ctx.trans & 1;
            let k1 = key ^ (0x75u64 << 56) ^ ((lm as u64) << 44) ^ ((tr as u64) << 46);
            let k2 = key ^ (0x76u64 << 56) ^ ((b as u64) << 40) ^ ((c as u64) << 48);
            let bit = if self.decode { false } else { v != 0 };
            v = i32::from(self.sc.mix3(
                &mut self.core,
                p0,
                k1,
                k2,
                32 + (op.site as usize & 15),
                bit,
            ));
            self.core.bin_update(slot, v != 0);
        } else {
            self.core.om_bit(key, init, &mut v);
        }
        op.v = v;
        self.logp_note(op.site, b, c, v);
        v
    }

    fn laplace(&mut self, op: &mut Op) -> i32 {
        if self.cfg.acm != 0 {
            self.enter();
            return self.acm_op(op, opa::Pdf::None);
        }
        if self.cfg.oz != 0 {
            self.enter();
            let v = self.oz_laplace(op);
            if self.cfg.oz == 2 {
                let b = self.ctx.band.clamp(0, NB as i32 - 1) as usize;
                let c = (self.ctx.ch & 1) as usize;
                self.fr_qi[b][c] = v;
            }
            op.v = v;
            return v;
        }
        self.om_laplace(op)
    }

    fn angle(&mut self, op: &mut Op) -> i32 {
        self.enter();
        if self.cfg.acm != 0 {
            return self.acm_op(op, opa::Pdf::None);
        }
        if self.cfg.oz != 0 && self.cfg.oz != 2 {
            let v = self.oz_theta(op, op.ftb as i32);
            op.v = v;
            return v;
        }
        let b = self.b();
        let stereo = op.stereo;
        if self.cfg.feat & OF_THCTX == 0 {
            let qn = (op.nsym as i32 - 1).max(1);
            let mode = op.ftb as i32;
            let pr = self.core.prior_theta(mode, qn, self.th_sc);
            let key = ((b as u64) << 24)
                | ((mode as u64) << 22)
                | ((bkt_n(op.aux as i32) as u64) << 19)
                | (((qn & 255) as u64) << 11)
                | ((self.prev_theta[b as usize] & 7) as u64);
            let ctx = self.core.ctx_find(key, pr);
            let mut v = op.v;
            self.core
                .ctx_code(ctx, self.th_inc, self.kp_cap(OpKind::Theta), &mut v);
            op.v = v;
            self.prev_theta[b as usize] = v * 8 / (qn + 1);
            v
        } else {
            self.om_theta(op, b, stereo)
        }
    }

    fn uint(&mut self, op: &mut Op) -> i32 {
        if self.cfg.acm != 0 {
            self.enter();
            return self.acm_op(op, opa::Pdf::None);
        }
        if self.cfg.oz != 0
            && self.cfg.oz != 2
            && !(self.oz_tree() && self.ctx.pvq_k > 0 && op.nsym > 16)
        {
            self.enter();
            let v = self.oz_uint(op);
            self.oz.zs_hist[op.site as usize] = v.clamp(0, 15) as u8;
            op.v = v;
            return v;
        }
        self.om_uint(op)
    }

    fn bits(&mut self, op: &mut Op) -> i32 {
        self.enter();
        if self.cfg.acm != 0 {
            return self.acm_op(op, opa::Pdf::None);
        }
        if self.cfg.oz != 0 && self.cfg.oz != 2 {
            let v = self.oz_bits(op);
            self.oz.zs_hist[op.site as usize] = (v & 15) as u8;
            op.v = v;
            return v;
        }
        let b = self.b();
        let c = (self.ctx.ch & 1) as usize;
        let nb = op.ftb as i32;
        let g1 = self.cfg.feat & OF_FINE == 0 || self.lm0();
        let mut v = op.v;
        if !g1 && op.site == crate::trace::site::OREC_S_CELT_FINE && (1..=8).contains(&nb) {
            self.om_fine(op, b, c);
            return op.v;
        }
        if !g1 && op.site == crate::trace::site::OREC_S_CELT_FINALISE && nb == 1 {
            self.om_final(op, b, c);
            return op.v;
        }
        if (1..=8).contains(&nb) && self.ctx.ftb == nb {
            let ctx = self.bits_ctx(b, c, nb, g1);
            self.core.ctx_code(
                ctx,
                self.kp_inc(OpKind::Bits),
                self.kp_cap(OpKind::Bits),
                &mut v,
            );
            op.v = v;
            self.bits_note(op, b, c, nb, g1, v);
        } else {
            let mut x = op.v as u32;
            self.core.p_raw(&mut x, nb);
            op.v = x as i32;
        }
        op.v
    }

    fn frame(&mut self, _orig: &[u8], _mirror: Option<&[u8]>) {}

    fn frame_patch(&mut self, buf: &mut [u8], mirror: Option<&[u8]>) {
        self.om_frame(buf, mirror);
    }
}

// ---------------------------------------------------------------- helpers

fn om_opaf(f: u32) -> i32 {
    (if f & OF_ACMX != 0 { opa::OPA_XIN } else { 0 })
        | (if f & OF_ACMQ != 0 { opa::OPA_PRI } else { 0 })
        | (if f & OF_ACML != 0 { opa::OPA_LITE } else { 0 })
        | (if f & OF_ACMN != 0 { opa::OPA_CAP } else { 0 })
        | (if f & OF_ACMF != 0 { opa::OPA_FS } else { 0 })
        | ((((f & OF_ACMP) / OF_ACMP1) as i32) << 9)
}

fn unzig(v: i32) -> i32 {
    (v >> 1) ^ -(v & 1)
}

pub(crate) fn split_raw_pub(raw: &mut [u32], n1: i32, n2: i32, k: i32, cw: &cwrs::Cw) {
    for j in 0..=k as usize {
        let t = cw.v(n1, j as i32) as u64 * cw.v(n2, k - j as i32) as u64;
        raw[j] = if t >= cwrs::CW_BAD as u64 {
            cwrs::CW_BAD - 1
        } else {
            t as u32
        };
    }
}

fn th_raw(mode: i32, qn: i32, raw: &mut [u32]) {
    for i in 0..=qn as usize {
        raw[i] = if mode == 1 {
            1
        } else if mode == 0 {
            if i as i32 <= qn / 2 {
                3
            } else {
                1
            }
        } else if i as i32 <= qn >> 1 {
            i as u32 + 1
        } else {
            (qn + 1 - i as i32) as u32
        };
    }
}

fn bkt9(x: i32) -> i32 {
    if x <= 2 {
        x.max(0)
    } else if x <= 4 {
        3
    } else if x <= 8 {
        4
    } else if x <= 16 {
        5
    } else if x <= 32 {
        6
    } else if x <= 64 {
        7
    } else {
        8
    }
}

fn bkt_n(n: i32) -> i32 {
    if n <= 2 {
        0
    } else if n <= 4 {
        1
    } else if n <= 8 {
        2
    } else if n <= 16 {
        3
    } else if n <= 32 {
        4
    } else if n <= 64 {
        5
    } else if n <= 128 {
        6
    } else {
        7
    }
}

fn bkt_k(k: i32) -> i32 {
    if k <= 0 {
        0
    } else if k < 3 {
        1
    } else if k < 6 {
        2
    } else if k < 12 {
        3
    } else if k < 24 {
        4
    } else if k < 48 {
        5
    } else if k < 96 {
        6
    } else {
        7
    }
}

const KP2: [(i32, i32, i32); 7] = [
    (384, 42, 16384),
    (384, 42, 16384),
    (256, 24, 8192),
    (512, 16, 16384),
    (1024, 24, 8192),
    (512, 72, 16384),
    (768, 24, 16384),
];

const EB: [i32; NB + 1] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100,
];

fn opa_dynest(
    l0: &[i32; NB],
    l1: &[i32; NB],
    c: i32,
    start: i32,
    end: i32,
    lm: i32,
    est: &mut [u8; NB],
) {
    static NF: [i32; NB] = [
        -5321, -5255, -5107, -4971, -4880, -4786, -4673, -4604, -4564, -4474, -4396, -4314, -4246,
        -4127, -3988, -3894, -3797, -3745, -3626, -3391, -3105,
    ];
    *est = [0; NB];
    let end = end.min(NB as i32);
    if start < 0 || end - start < 1 {
        return;
    }
    let l = [l0, l1];
    let mut f = [[0i32; NB]; 2];
    for j in 0..c as usize {
        let e = l[if c == 2 { j } else { 0 }];
        let g = &mut f[j];
        let mut last = start as usize;
        g[start as usize] = e[start as usize];
        for i in start as usize + 1..end as usize {
            if e[i] > e[i - 1] + 128 {
                last = i;
            }
            g[i] = (g[i - 1] + 384).min(e[i]);
        }
        let mut i = last as i32 - 1;
        while i >= start {
            let ii = i as usize;
            g[ii] = g[ii].min((g[ii + 1] + 512).min(e[ii]));
            i -= 1;
        }
        if end - start >= 5 {
            for i in start as usize + 2..end as usize - 2 {
                g[i] = g[i].max(med5(&e[i - 2..i + 3]) - 256);
            }
            let t = med3(&e[start as usize..start as usize + 3]) - 256;
            g[start as usize] = g[start as usize].max(t);
            g[start as usize + 1] = g[start as usize + 1].max(t);
            let t = med3(&e[end as usize - 3..end as usize]) - 256;
            g[end as usize - 2] = g[end as usize - 2].max(t);
            g[end as usize - 1] = g[end as usize - 1].max(t);
        }
        for i in start as usize..end as usize {
            g[i] = g[i].max(NF[i]);
        }
    }
    for i in start as usize..end as usize {
        let w = ((c * (EB[i + 1] - EB[i])) << lm) as i32;
        let mut x = if c == 2 {
            let a = f[1][i].max(f[0][i] - 1024);
            let b = f[0][i].max(f[1][i] - 1024);
            (0.max(l0[i] - b) + 0.max(l1[i] - a)) / 2
        } else {
            0.max(l0[i] - f[0][i])
        };
        if i < 8 {
            x *= 2;
        }
        if i >= 12 {
            x /= 2;
        }
        x = x.min(1024);
        x = (if w < 6 {
            x
        } else if w > 48 {
            x * 8
        } else {
            x * w / 6
        }) >> 7;
        est[i] = x.min(31) as u8;
    }
}

fn med3(x: &[i32]) -> i32 {
    let (a, b, c) = (x[0], x[1], x[2]);
    if a > b {
        if b > c {
            b
        } else if a > c {
            c
        } else {
            a
        }
    } else if a > c {
        a
    } else if b > c {
        c
    } else {
        b
    }
}

fn med5(x: &[i32]) -> i32 {
    let mut a = x[0];
    let mut b = x[1];
    let mut c = x[2];
    let mut d = x[3];
    let mut e = x[4];
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if d > e {
        std::mem::swap(&mut d, &mut e);
    }
    if a > d {
        std::mem::swap(&mut a, &mut d);
        std::mem::swap(&mut b, &mut e);
    }
    if b > c {
        std::mem::swap(&mut b, &mut c);
    }
    if b > d {
        std::mem::swap(&mut b, &mut d);
        std::mem::swap(&mut c, &mut e);
    }
    c.min(d)
}
