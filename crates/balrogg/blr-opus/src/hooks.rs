// SPDX-License-Identifier: GPL-3.0-only

//! Instrumented entropy layer (`oe_*`) ported from
//! `src/opus/parse/entdec.c`.
//!
//! In `OREC_ANALYZE` mode every entropy operation is decoded normally, handed
//! to the model, and appended to a log. `finish` replays that log with the
//! range encoder to build the mirror packet, then calls [`Model::frame`] with
//! the original and mirror bytes.
//!
//! In `OREC_SYNTH` mode the model supplies the values, the layer re-emits them
//! with the range encoder, and `finish` hands the reconstructed packet to
//! [`Model::frame`].
//!
//! The C code also has a `oe_derive` shortcut that reconstructs the mirror
//! from the range-decoder state without a log. Since the Rust encoder always
//! needs the log, replay is used unconditionally here; it is simpler and
//! equivalent when the log is complete.

use crate::celt::context::CeltContext;
use crate::ec::{self, EcCtx, OREC_ANALYZE, OREC_SYNTH};
use crate::laplace;
use crate::trace::{site, LoggedOp, Op, OpKind};

/// The model consuming recorded operations.
pub trait Model {
    /// Select encode (`analyze`) or decode (`synth`) mode for the model.
    fn set_mode(&mut self, _decode: bool) {}
    /// Handle an `ec_dec_icdf` operation.
    fn icdf(&mut self, op: &mut Op) -> i32;
    /// Handle an `ec_dec_icdf` operation, with the ICDF table.
    ///
    /// The balrogg model builds its prior from the table contents; the
    /// default forwards to [`Model::icdf`] so simple recorders do not need
    /// to implement it.
    fn icdf_table(&mut self, op: &mut Op, _table: &[u8]) -> i32 {
        self.icdf(op)
    }
    /// Handle an `ec_dec_icdf16` operation.
    fn icdf16(&mut self, op: &mut Op) -> i32;
    /// Handle an `ec_dec_icdf16` operation, with the 16-bit ICDF table.
    fn icdf16_table(&mut self, op: &mut Op, _table: &[u16]) -> i32 {
        self.icdf16(op)
    }
    /// Handle an `ec_dec_bit_logp` operation.
    fn logp(&mut self, op: &mut Op) -> i32;
    /// Handle an `ec_dec_uint` operation.
    fn uint(&mut self, op: &mut Op) -> i32;
    /// Handle an `ec_dec_bits` operation.
    fn bits(&mut self, op: &mut Op) -> i32;
    /// Handle a CELT coarse-energy Laplace operation.
    fn laplace(&mut self, op: &mut Op) -> i32;
    /// Handle a CELT theta operation.
    fn angle(&mut self, op: &mut Op) -> i32;
    /// Set the CELT context for the next operations.
    fn set_context(&mut self, _ctx: &CeltContext) {}

    /// Bytes emitted by the model range coder so far (diagnostics).
    fn model_len(&self) -> usize {
        0
    }

    /// Encoder state for diagnostics.
    fn enc_state(&self) -> (u32, u32, u32, usize) {
        (0, 0, 0, 0)
    }

    /// Whether the last `uint` consumed a PVQ value (clears `orec_pvqK`).
    fn take_pvq_killed(&mut self) -> bool {
        false
    }

    /// Consume the packet (immutable form).
    ///
    /// In analyze mode `orig` is the original packet and `mirror` is the
    /// replayed reconstruction; in synth mode `mirror` is `None` and `orig`
    /// is the reconstructed packet.
    fn frame(&mut self, _orig: &[u8], _mirror: Option<&[u8]>) {}
    /// Consume the packet, allowing a synthesising model to patch `buf`.
    fn frame_patch(&mut self, buf: &mut [u8], mirror: Option<&[u8]>) {
        self.frame(buf, mirror);
    }
}

/// Instrumented range coder.
pub struct Hook<M: Model> {
    /// Underlying entropy coder.
    pub ec: EcCtx,
    /// `OREC_ANALYZE` or `OREC_SYNTH`.
    pub mode: i32,
    /// Model receiving the operations.
    pub model: M,
    /// Current CELT context, copied to the model before operations.
    pub ctx: CeltContext,
    pub(crate) log: Vec<LoggedOp>,
    pub(crate) orig: Vec<u8>,
    pub(crate) initial_storage: u32,
    th1: bool,
    ended: bool,
    last_out: Vec<u8>,
}

impl<M: Model> Hook<M> {
    /// Start analysing a packet.
    pub fn analyze(buf: Vec<u8>, storage: u32, model: M) -> Self {
        let orig = buf[..storage as usize].to_vec();
        let ec = EcCtx::new_decoder(buf, storage);
        let mut model = model;
        model.set_mode(false);
        Self {
            ec,
            mode: OREC_ANALYZE,
            model,
            ctx: CeltContext::default(),
            log: Vec::new(),
            orig,
            initial_storage: storage,
            th1: true,
            ended: false,
            last_out: Vec::new(),
        }
    }

    /// Start synthesising a packet. The buffer must hold `storage` bytes.
    pub fn synthesize(buf: Vec<u8>, storage: u32, model: M) -> Self {
        let ec = EcCtx::new_encoder(buf, storage);
        let mut model = model;
        model.set_mode(true);
        Self {
            ec,
            mode: OREC_SYNTH,
            model,
            ctx: CeltContext::default(),
            log: Vec::new(),
            orig: Vec::new(),
            initial_storage: storage,
            th1: true,
            ended: false,
            last_out: Vec::new(),
        }
    }

    /// Select the theta mode-1 encoding (`orec_th1`).
    pub fn set_th1(&mut self, on: bool) {
        self.th1 = on;
    }

    /// Recorded operations (analyze mode).
    pub fn log(&self) -> &[LoggedOp] {
        &self.log
    }

    /// Borrow the model, e.g. to set the CELT context.
    pub fn model_mut(&mut self) -> &mut M {
        &mut self.model
    }

    /// Re-initialise the entropy coder for a new frame, keeping the model and
    /// context. This mirrors the per-frame `ec_dec_init` in `opus_dec.c`.
    ///
    /// The direction follows the hook mode: analyze uses a range decoder,
    /// synth uses a range encoder writing into the packet buffer.
    pub fn begin_frame(&mut self, data: &[u8], storage: u32) {
        if self.mode == OREC_ANALYZE {
            self.ec = EcCtx::new_decoder(data.to_vec(), storage);
            self.model.set_mode(false);
            self.log.clear();
            self.orig = data[..storage as usize].to_vec();
        } else {
            self.ec = EcCtx::new_encoder(data[..storage as usize].to_vec(), storage);
            self.model.set_mode(true);
        }
        self.initial_storage = storage;
        self.ended = false;
    }

    /// Backwards-compatible name for [`Hook::begin_frame`] in analyze mode.
    pub fn begin_frame_analyze(&mut self, data: &[u8], storage: u32) {
        self.mode = OREC_ANALYZE;
        self.begin_frame(data, storage);
    }

    /// The current CELT context.
    pub fn ctx(&self) -> &CeltContext {
        &self.ctx
    }

    /// Update the CELT context.
    pub fn ctx_mut(&mut self) -> &mut CeltContext {
        &mut self.ctx
    }

    /// Copy the current CELT context into the model.
    pub fn sync_ctx(&mut self) {
        let ctx = self.ctx;
        self.model.set_context(&ctx);
    }

    /// Consume the hook and return its model without replaying the log.
    pub fn into_model(self) -> M {
        self.model
    }

    /// Decode one bit with a model probability.
    pub fn dec_bit_logp(&mut self, logp: u32, site: i32) -> bool {
        let mut op = Op {
            kind: OpKind::Logp,
            site,
            v: 0,
            ftb: logp,
            nsym: 2,
            aux: 0,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = self.ec.dec_bit_logp(logp);
            op.v = i32::from(v);
            self.model.logp(&mut op);
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            v
        } else {
            let v = self.model.logp(&mut op);
            self.ec.enc_bit_logp(v != 0, logp);
            self.ec.ostorage = self.ec.storage;
            v != 0
        }
    }

    /// Decode a symbol from an inverse-CDF table.
    pub fn dec_icdf(&mut self, icdf: &[u8], ftb: u32, site: i32) -> i32 {
        let mut op = Op {
            kind: OpKind::Icdf,
            site,
            v: 0,
            ftb,
            nsym: 0,
            aux: 0,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = self.ec.dec_icdf(icdf, ftb);
            op.v = v;
            self.model.icdf_table(&mut op, icdf);
            let idx = v as usize;
            op.nsym = icdf[idx] as u32;
            op.aux = if v > 0 { icdf[idx - 1] as u32 } else { 0 };
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            v
        } else {
            let v = self.model.icdf_table(&mut op, icdf);
            self.ec.enc_icdf(v, icdf, ftb);
            self.ec.ostorage = self.ec.storage;
            v
        }
    }

    /// Decode a symbol from a 16-bit inverse-CDF table.
    pub fn dec_icdf16(&mut self, icdf: &[u16], ftb: u32, site: i32) -> i32 {
        let mut op = Op {
            kind: OpKind::Icdf16,
            site,
            v: 0,
            ftb,
            nsym: 0,
            aux: 0,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = self.ec.dec_icdf16(icdf, ftb);
            op.v = v;
            self.model.icdf16_table(&mut op, icdf);
            let idx = v as usize;
            op.nsym = icdf[idx] as u32;
            op.aux = if v > 0 { icdf[idx - 1] as u32 } else { 0 };
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            v
        } else {
            let v = self.model.icdf16_table(&mut op, icdf);
            self.ec.enc_icdf16(v, icdf, ftb);
            self.ec.ostorage = self.ec.storage;
            v
        }
    }

    /// Decode a uniform value in `[0, ft)`.
    pub fn dec_uint(&mut self, ft: u32, site: i32) -> u32 {
        let mut op = Op {
            kind: OpKind::Uint,
            site,
            v: 0,
            ftb: 0,
            nsym: ft,
            aux: 0,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = self.ec.dec_uint(ft) as i32;
            op.v = v;
            self.model.uint(&mut op);
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            // `om_uint` clears `orec_pvqK` after a PVQ value; mirror that in
            // the decoder context so a later theta op sees the same state.
            if self.model.take_pvq_killed() {
                self.ctx.pvq_k = 0;
            }
            v as u32
        } else {
            let v = self.model.uint(&mut op);
            self.ec.enc_uint(v as u32, ft);
            self.ec.ostorage = self.ec.storage;
            // `om_uint` clears `orec_pvqK` after a PVQ value; mirror that in
            // the decoder context so a later theta op sees the same state.
            if self.model.take_pvq_killed() {
                self.ctx.pvq_k = 0;
            }
            v as u32
        }
    }

    /// Decode raw bits.
    pub fn dec_bits(&mut self, bits: u32, site: i32) -> u32 {
        let mut op = Op {
            kind: OpKind::Bits,
            site,
            v: 0,
            ftb: bits,
            nsym: 0,
            aux: 0,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = self.ec.dec_bits(bits) as i32;
            op.v = v;
            self.model.bits(&mut op);
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            v as u32
        } else {
            let v = self.model.bits(&mut op);
            self.ec.enc_bits(v as u32, bits);
            self.ec.ostorage = self.ec.storage;
            v as u32
        }
    }

    /// Decode a CELT coarse-energy value.
    pub fn laplace(&mut self, fs: u32, decay: i32) -> i32 {
        let mut op = Op {
            kind: OpKind::Laplace,
            site: site::OREC_S_CELT_COARSE,
            v: 0,
            ftb: decay as u32,
            nsym: 0,
            aux: fs,
            stereo: false,
        };
        if self.mode == OREC_ANALYZE {
            let v = laplace::decode_raw(&mut self.ec, fs, decay);
            op.v = v;
            self.model.laplace(&mut op);
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            v
        } else {
            let v = self.model.laplace(&mut op);
            let mut enc = v;
            laplace::encode(&mut self.ec, &mut enc, fs, decay);
            debug_assert_eq!(enc, v, "Laplace value was clamped");
            self.ec.ostorage = self.ec.storage;
            v
        }
    }

    /// Decode a CELT theta value (`orec_dec_theta`).
    pub fn theta(&mut self, qn: i32, stereo: bool, n: i32, b0: i32) -> i32 {
        let mode = if stereo && n > 2 {
            0
        } else if b0 > 1 || stereo {
            1
        } else {
            2
        };
        let nsym = (qn + 1) as u32;
        if mode == 1 && !self.th1 {
            return self.dec_uint(nsym, site::OREC_S_CELT_THETA) as i32;
        }
        let mut op = Op {
            kind: OpKind::Theta,
            site: site::OREC_S_CELT_THETA,
            v: 0,
            ftb: mode as u32,
            nsym,
            aux: n as u32,
            stereo,
        };
        if self.mode == OREC_ANALYZE {
            let itheta = if mode == 1 {
                self.ec.dec_uint(nsym) as i32
            } else if mode == 0 {
                let p0 = 3;
                let x0 = qn / 2;
                let f = p0 * (x0 + 1) + x0;
                let fs = self.ec.decode(f as u32) as i32;
                if fs < (x0 + 1) * p0 {
                    fs / p0
                } else {
                    x0 + 1 + (fs - (x0 + 1) * p0)
                }
            } else {
                let f = ((qn >> 1) + 1) * ((qn >> 1) + 1);
                let fm = self.ec.decode(f as u32) as i32;
                if fm < (((qn >> 1) * ((qn >> 1) + 1)) >> 1) {
                    (isqrt32(8 * fm as u32 + 1) as i32 - 1) >> 1
                } else {
                    (2 * (qn + 1) - isqrt32(8 * (f - fm - 1) as u32 + 1) as i32) >> 1
                }
            };
            if mode != 1 {
                let (fl, fh, ft) = theta_interval(mode, qn, itheta);
                self.ec.dec_update(fl, fh, ft);
            }
            op.v = itheta;
            self.model.angle(&mut op);
            self.log.push(LoggedOp {
                op,
                storage: self.ec.storage,
            });
            itheta
        } else {
            let itheta = self.model.angle(&mut op);
            if mode == 1 {
                self.ec.enc_uint(itheta as u32, nsym);
            } else {
                let (fl, fh, ft) = theta_interval(mode, qn, itheta);
                self.ec.encode(fl, fh, ft);
            }
            self.ec.ostorage = self.ec.storage;
            itheta
        }
    }

    /// Remove a redundancy tail (`ec_dec_shrink`).
    pub fn shrink(&mut self, n: u32) {
        self.ec.shrink(n);
    }

    /// `ec_tell`.
    pub fn tell(&self) -> i32 {
        self.ec.tell()
    }

    /// `ec_tell_frac`.
    pub fn tell_frac(&self) -> u32 {
        self.ec.tell_frac()
    }

    /// Finish the current frame and hand it to the model.
    ///
    /// In analyze mode this replays the recorded operations and returns the
    /// mirror packet; in synth mode it flushes the range encoder and patches
    /// the reconstructed packet through the model.
    pub fn finish_frame_ec(&mut self) -> (Vec<u8>, Option<Vec<u8>>) {
        let res = if self.mode == OREC_ANALYZE {
            let mirror = self.replay();
            let n = mirror.len().min(self.orig.len());
            (self.orig[..n].to_vec(), Some(mirror))
        } else {
            self.ec.storage = self.ec.ostorage;
            self.ec.enc_done();
            let n = self.ec.storage as usize;
            (self.ec.buf[..n].to_vec(), None)
        };
        self.ended = true;
        self.last_out = res.0.clone();
        res
    }

    /// Bytes emitted by the model range coder so far.
    pub fn model_len(&self) -> usize {
        self.model.model_len()
    }

    /// Apply the model's frame patch for a deferred frame context.
    pub fn patch_frame(&mut self, buf: &mut [u8], mirror: Option<&[u8]>) {
        self.model.frame_patch(buf, mirror);
    }

    /// Finish the current frame and apply its model patch.
    pub fn end_frame(&mut self) -> Vec<u8> {
        let (mut out, mirror) = self.finish_frame_ec();
        self.patch_frame(&mut out, mirror.as_deref());
        self.last_out = out.clone();
        out
    }

    /// Finish the packet.
    pub fn finish(self) -> Vec<u8> {
        self.finish_with_model().0
    }

    /// Finish the packet and return the model for inspection.
    pub fn finish_with_model(mut self) -> (Vec<u8>, M) {
        if !self.ended {
            self.end_frame();
        }
        (self.last_out, self.model)
    }

    fn replay(&self) -> Vec<u8> {
        let cap = self.initial_storage;
        let mut e = EcCtx::new_encoder(vec![0; cap as usize], cap);
        for logged in &self.log {
            e.storage = logged.storage;
            encode_op(&mut e, &logged.op);
        }
        e.enc_done();
        let n = e.storage as usize;
        e.buf[..n].to_vec()
    }
}

/// Re-emit one logged operation (`oe_encode`).
fn encode_op(e: &mut EcCtx, op: &Op) {
    match op.kind {
        OpKind::Icdf => {
            let t = [op.aux as u8, op.nsym as u8];
            if op.v > 0 {
                e.enc_icdf(1, &t, op.ftb);
            } else {
                e.enc_icdf(0, &t[1..], op.ftb);
            }
        }
        OpKind::Icdf16 => {
            let t = [op.aux as u16, op.nsym as u16];
            if op.v > 0 {
                e.enc_icdf16(1, &t, op.ftb);
            } else {
                e.enc_icdf16(0, &t[1..], op.ftb);
            }
        }
        OpKind::Logp => e.enc_bit_logp(op.v != 0, op.ftb),
        OpKind::Uint => e.enc_uint(op.v as u32, op.nsym),
        OpKind::Bits => e.enc_bits(op.v as u32, op.ftb),
        OpKind::Laplace => {
            let mut v = op.v;
            laplace::encode(e, &mut v, op.aux, op.ftb as i32);
        }
        OpKind::Theta => {
            if op.ftb == 1 {
                e.enc_uint(op.v as u32, op.nsym);
            } else {
                let (fl, fh, ft) = theta_interval(op.ftb as i32, op.nsym as i32 - 1, op.v);
                e.encode(fl, fh, ft);
            }
        }
    }
}

/// The three CELT theta interval layouts.
fn theta_interval(mode: i32, qn: i32, x: i32) -> (u32, u32, u32) {
    if mode == 0 {
        let p0 = 3;
        let x0 = qn / 2;
        let ft = p0 * (x0 + 1) + x0;
        let fl = if x <= x0 {
            p0 * x
        } else {
            (x - 1 - x0) + (x0 + 1) * p0
        };
        let fh = if x <= x0 {
            p0 * (x + 1)
        } else {
            (x - x0) + (x0 + 1) * p0
        };
        (fl as u32, fh as u32, ft as u32)
    } else {
        let t = ((qn >> 1) + 1) * ((qn >> 1) + 1);
        let fs = if x <= (qn >> 1) { x + 1 } else { qn + 1 - x };
        let l = if x <= (qn >> 1) {
            (x * (x + 1)) >> 1
        } else {
            t - (((qn + 1 - x) * (qn + 2 - x)) >> 1)
        };
        (l as u32, (l + fs) as u32, t as u32)
    }
}

/// `isqrt32` from libopus.
fn isqrt32(mut val: u32) -> u32 {
    debug_assert!(val > 0);
    let mut g = 0u32;
    let mut bshift = (ec::ilog(val) as i32 - 1) >> 1;
    let mut b = 1u32 << bshift;
    loop {
        let t = ((g << 1) + b) << bshift;
        let m = if t <= val { u32::MAX } else { 0 };
        g += b & m;
        val -= t & m;
        b >>= 1;
        bshift -= 1;
        if bshift < 0 {
            break;
        }
    }
    g
}
