// SPDX-License-Identifier: GPL-3.0-only

//! libopus range coder (`ec_dec` / `ec_enc`), ported from
//! `src/opus/parse/{entcode.h,entdec.c,entenc.c}`.
//!
//! This is the entropy coder used by the Opus bitstream, distinct from
//! balrogg's model range coder in `blr-core::rc`. The instrumented balrogg
//! decoder records every symbol produced through this API, so the port keeps
//! the same state layout and operation order as C.
//!
//! The C code uses one `ec_ctx` for both directions; [`EcCtx`] does the same.
//! `decode_*` methods are only valid on a decoder instance (`init_decoder`),
//! `enc_*` only on an encoder (`init_encoder`). The hook layer switches
//! between the two when it synthesises a packet.

/// Bits per coded symbol byte.
pub const EC_SYM_BITS: u32 = 8;
/// Total range-coder precision.
pub const EC_CODE_BITS: u32 = 32;
/// Maximum symbol value.
pub const EC_SYM_MAX: u32 = (1 << EC_SYM_BITS) - 1;
/// Shift used when flushing the top symbol.
pub const EC_CODE_SHIFT: u32 = EC_CODE_BITS - EC_SYM_BITS - 1;
/// Top of the range.
pub const EC_CODE_TOP: u32 = 1 << (EC_CODE_BITS - 1);
/// Bottom of the normalisation interval.
pub const EC_CODE_BOT: u32 = EC_CODE_TOP >> EC_SYM_BITS;
/// Extra bits handled by the first symbol.
pub const EC_CODE_EXTRA: u32 = (EC_CODE_BITS - 2) % EC_SYM_BITS + 1;
/// Width of the raw-bits window.
pub const EC_WINDOW_SIZE: u32 = 32;
/// Split point for `ec_uint`.
pub const EC_UINT_BITS: u32 = 8;
/// Fractional resolution of `ec_tell_frac`.
pub const BITRES: u32 = 3;

/// `ORE C_OFF`: no recording, plain libopus behaviour.
pub const OREC_OFF: i32 = 0;
/// Recording while analysing an existing packet.
pub const OREC_ANALYZE: i32 = 1;
/// Re-emitting a packet from the model.
pub const OREC_SYNTH: i32 = 2;

/// `EC_ILOG`: position of the highest set bit, or `0` for zero.
#[inline]
pub fn ilog(x: u32) -> u32 {
    if x == 0 {
        0
    } else {
        EC_CODE_BITS - x.leading_zeros()
    }
}

/// The libopus entropy context.
#[derive(Debug, Clone)]
pub struct EcCtx {
    /// Backing buffer. Only `storage` bytes are part of the stream.
    pub buf: Vec<u8>,
    /// Number of valid bytes in `buf`.
    pub storage: u32,
    /// Bytes written from the end (raw bits).
    pub end_offs: u32,
    /// Raw-bit window.
    pub end_window: u32,
    /// Number of valid bits in `end_window`.
    pub nend_bits: i32,
    /// Total bits consumed/emitted.
    pub nbits_total: i32,
    /// Forward byte offset.
    pub offs: u32,
    /// Range.
    pub rng: u32,
    /// Coded value / low part.
    pub val: u32,
    /// Saved division factor.
    pub ext: u32,
    /// Previous symbol, used by normalisation.
    pub rem: i32,
    /// Non-zero on overflow or invalid input.
    pub error: i32,
    /// Number of normalisations (used by the hook layer).
    pub nnorm: u32,
    /// Number of raw bits consumed (used by the hook layer).
    pub nraw: u32,
    /// Storage at the last recorded operation (hook layer).
    pub ostorage: u32,
    /// Hook context slot, or -1 when not recording.
    pub oslot: i32,
    /// `OREC_OFF`, `OREC_ANALYZE` or `OREC_SYNTH`.
    pub orec_mode: i32,
}

impl EcCtx {
    fn blank(buf: Vec<u8>, storage: u32) -> Self {
        Self {
            buf,
            storage,
            end_offs: 0,
            end_window: 0,
            nend_bits: 0,
            nbits_total: 0,
            offs: 0,
            rng: 0,
            val: 0,
            ext: 0,
            rem: -1,
            error: 0,
            nnorm: 0,
            nraw: 0,
            ostorage: storage,
            oslot: -1,
            orec_mode: OREC_OFF,
        }
    }

    /// Create a decoder over `buf`. `storage` must fit in `buf`; the buffer is
    /// zero-extended if needed.
    pub fn new_decoder(mut buf: Vec<u8>, storage: u32) -> Self {
        if buf.len() < storage as usize {
            buf.resize(storage as usize, 0);
        }
        let mut d = Self::blank(buf, storage);
        d.init_decoder_in_place();
        d
    }

    /// Create an encoder writing into `buf`, which must hold `storage` bytes.
    pub fn new_encoder(mut buf: Vec<u8>, storage: u32) -> Self {
        if buf.len() < storage as usize {
            buf.resize(storage as usize, 0);
        }
        let mut e = Self::blank(buf, storage);
        e.init_encoder_in_place();
        e
    }

    /// Re-initialise this context as a decoder.
    pub fn init_decoder(&mut self, mut buf: Vec<u8>, storage: u32) {
        if buf.len() < storage as usize {
            buf.resize(storage as usize, 0);
        }
        self.buf = buf;
        self.storage = storage;
        self.init_decoder_in_place();
    }

    /// Re-initialise this context as an encoder.
    pub fn init_encoder(&mut self, mut buf: Vec<u8>, storage: u32) {
        if buf.len() < storage as usize {
            buf.resize(storage as usize, 0);
        }
        self.buf = buf;
        self.storage = storage;
        self.init_encoder_in_place();
    }

    /// Number of bytes used (front bytes plus raw bits at the end).
    pub fn written_len(&self) -> u32 {
        self.offs + self.end_offs
    }

    // --- decoder ---------------------------------------------------------

    fn init_decoder_in_place(&mut self) {
        self.end_offs = 0;
        self.end_window = 0;
        self.nend_bits = 0;
        self.nbits_total = EC_CODE_BITS as i32 + 1
            - ((EC_CODE_BITS - EC_CODE_EXTRA) / EC_SYM_BITS) as i32 * EC_SYM_BITS as i32;
        self.offs = 0;
        self.rng = 1 << EC_CODE_EXTRA;
        self.rem = self.read_byte() as i32;
        self.val = self.rng - 1 - ((self.rem as u32) >> (EC_SYM_BITS - EC_CODE_EXTRA));
        self.error = 0;
        self.normalize_dec();
        self.nnorm = 0;
        self.nraw = 0;
        self.ostorage = self.storage;
        self.oslot = -1;
    }

    #[inline]
    fn read_byte(&mut self) -> u8 {
        if self.offs < self.storage {
            let b = self.buf[self.offs as usize];
            self.offs += 1;
            b
        } else {
            0
        }
    }

    #[inline]
    fn read_byte_from_end(&mut self) -> u8 {
        if self.end_offs < self.storage {
            self.end_offs += 1;
            self.buf[(self.storage - self.end_offs) as usize]
        } else {
            0
        }
    }

    #[inline]
    fn normalize_dec(&mut self) {
        while self.rng <= EC_CODE_BOT {
            let sym = self.rem;
            self.nbits_total += EC_SYM_BITS as i32;
            self.rng <<= EC_SYM_BITS;
            self.nnorm += 1;
            self.rem = self.read_byte() as i32;
            let sym = ((sym << EC_SYM_BITS) | self.rem) >> (EC_SYM_BITS - EC_CODE_EXTRA);
            self.val = ((self.val << EC_SYM_BITS) + ((EC_SYM_MAX as i32 & !sym) as u32))
                & (EC_CODE_TOP - 1);
        }
    }

    /// Decode a value in `[0, ft)`. `ft` must be greater than zero.
    #[inline]
    pub fn decode(&mut self, ft: u32) -> u32 {
        self.ext = self.rng / ft;
        let s = self.val / self.ext;
        ft - (s + 1).min(ft)
    }

    /// Decode a value in `[0, 1 << bits)` with a binary model.
    #[inline]
    pub fn decode_bin(&mut self, bits: u32) -> u32 {
        self.ext = self.rng >> bits;
        let s = self.val / self.ext;
        let ft = 1u32 << bits;
        ft - (s + 1).min(ft)
    }

    /// Update the decoder after [`decode`](Self::decode).
    #[inline]
    pub fn dec_update(&mut self, fl: u32, fh: u32, ft: u32) {
        let s = self.ext.wrapping_mul(ft - fh);
        self.val = self.val.wrapping_sub(s);
        self.rng = if fl > 0 {
            self.ext.wrapping_mul(fh - fl)
        } else {
            self.rng.wrapping_sub(s)
        };
        self.normalize_dec();
    }

    /// Decode one bit with probability `1/2^logp`.
    #[inline]
    pub fn dec_bit_logp(&mut self, logp: u32) -> bool {
        let r = self.rng;
        let v = self.val;
        let s = r >> logp;
        let ret = v < s;
        if !ret {
            self.val = v - s;
        }
        self.rng = if ret { s } else { r - s };
        self.normalize_dec();
        ret
    }

    /// Decode a symbol from an inverse-CDF table.
    #[inline]
    pub fn dec_icdf(&mut self, icdf: &[u8], ftb: u32) -> i32 {
        let v = self.val;
        let r = self.rng >> ftb;
        let mut s = self.rng;
        let mut t;
        let mut ret: i32 = -1;
        loop {
            t = s;
            ret += 1;
            let f = icdf.get(ret as usize).copied().unwrap_or(0) as u32;
            s = r.wrapping_mul(f);
            if v >= s {
                break;
            }
        }
        self.val = v - s;
        self.rng = t - s;
        self.normalize_dec();
        ret
    }

    /// Decode a symbol from a 16-bit inverse-CDF table.
    #[inline]
    pub fn dec_icdf16(&mut self, icdf: &[u16], ftb: u32) -> i32 {
        let v = self.val;
        let r = self.rng >> ftb;
        let mut s = self.rng;
        let mut t;
        let mut ret: i32 = -1;
        loop {
            t = s;
            ret += 1;
            let f = icdf.get(ret as usize).copied().unwrap_or(0) as u32;
            s = r.wrapping_mul(f);
            if v >= s {
                break;
            }
        }
        self.val = v - s;
        self.rng = t - s;
        self.normalize_dec();
        ret
    }

    /// Decode raw bits from the end of the stream.
    pub fn dec_bits(&mut self, bits: u32) -> u32 {
        assert!(bits <= EC_WINDOW_SIZE, "raw bit count too large");
        let mut w = self.end_window;
        let mut avail = self.nend_bits;
        if avail < bits as i32 {
            loop {
                w |= (self.read_byte_from_end() as u32) << (avail as u32);
                avail += EC_SYM_BITS as i32;
                if avail > EC_WINDOW_SIZE as i32 - EC_SYM_BITS as i32 {
                    break;
                }
            }
        }
        let ret = w & ((1u32 << bits) - 1);
        w >>= bits;
        avail -= bits as i32;
        self.end_window = w;
        self.nend_bits = avail;
        self.nbits_total += bits as i32;
        self.nraw += bits;
        ret
    }

    /// Decode a uniform value in `[0, ft)`.
    pub fn dec_uint(&mut self, ft: u32) -> u32 {
        assert!(ft > 1, "ec_dec_uint needs ft > 1");
        let mut ft = ft - 1;
        let mut ftb = ilog(ft) as i32;
        if ftb > EC_UINT_BITS as i32 {
            ftb -= EC_UINT_BITS as i32;
            let f = (ft >> ftb) + 1;
            let s = self.decode(f);
            self.dec_update(s, s + 1, f);
            let t = s.wrapping_shl(ftb as u32) | self.dec_bits(ftb as u32);
            if t <= ft {
                return t;
            }
            self.error |= 1;
            return ft;
        }
        ft += 1;
        let s = self.decode(ft);
        self.dec_update(s, s + 1, ft);
        s
    }

    /// Shrink the usable storage, e.g. after removing a redundancy tail.
    #[inline]
    pub fn shrink(&mut self, n: u32) {
        if self.orec_mode == OREC_ANALYZE && self.nraw != 0 {
            self.error |= 4;
        }
        self.storage -= n;
    }

    /// `ec_tell`.
    #[inline]
    pub fn tell(&self) -> i32 {
        self.nbits_total - ilog(self.rng) as i32
    }

    /// `ec_tell_frac`.
    pub fn tell_frac(&self) -> u32 {
        const CORRECTION: [u32; 8] = [35733, 38967, 42495, 46340, 50535, 55109, 60097, 65535];
        let nbits = (self.nbits_total as u32) << BITRES;
        let mut l = ilog(self.rng);
        let r = self.rng >> (l - 16);
        let mut b = (r >> 12) - 8;
        if r > CORRECTION[b as usize] {
            b += 1;
        }
        l = (l << 3) + b;
        nbits - l
    }

    // --- encoder ---------------------------------------------------------

    fn init_encoder_in_place(&mut self) {
        self.end_offs = 0;
        self.end_window = 0;
        self.nend_bits = 0;
        self.nbits_total = EC_CODE_BITS as i32 + 1;
        self.offs = 0;
        self.rng = EC_CODE_TOP;
        self.rem = -1;
        self.val = 0;
        self.ext = 0;
        self.error = 0;
        self.nnorm = 0;
        self.nraw = 0;
        self.ostorage = self.storage;
        self.oslot = -1;
    }

    #[inline]
    fn write_byte(&mut self, v: u8) -> i32 {
        if self.offs + self.end_offs >= self.storage {
            return -1;
        }
        self.buf[self.offs as usize] = v;
        self.offs += 1;
        0
    }

    #[inline]
    fn write_byte_at_end(&mut self, v: u8) -> i32 {
        if self.offs + self.end_offs >= self.storage {
            return -1;
        }
        self.end_offs += 1;
        self.buf[(self.storage - self.end_offs) as usize] = v;
        0
    }

    fn enc_carry_out(&mut self, c: i32) {
        if c != EC_SYM_MAX as i32 {
            let carry = c >> EC_SYM_BITS as i32;
            if self.rem >= 0 {
                let e = self.write_byte((self.rem + carry) as u8);
                self.error |= e;
            }
            if self.ext > 0 {
                let sym = ((EC_SYM_MAX as i32 + carry) & EC_SYM_MAX as i32) as u8;
                loop {
                    let e = self.write_byte(sym);
                    self.error |= e;
                    self.ext -= 1;
                    if self.ext == 0 {
                        break;
                    }
                }
            }
            self.rem = c & EC_SYM_MAX as i32;
        } else {
            self.ext += 1;
        }
    }

    #[inline]
    fn normalize_enc(&mut self) {
        while self.rng <= EC_CODE_BOT {
            self.enc_carry_out((self.val >> EC_CODE_SHIFT) as i32);
            self.val = (self.val << EC_SYM_BITS) & (EC_CODE_TOP - 1);
            self.rng <<= EC_SYM_BITS;
            self.nbits_total += EC_SYM_BITS as i32;
        }
    }

    /// Encode `[fl, fh)` out of `ft`.
    #[inline]
    pub fn encode(&mut self, fl: u32, fh: u32, ft: u32) {
        let r = self.rng / ft;
        if fl > 0 {
            self.val = self
                .val
                .wrapping_add(self.rng.wrapping_sub(r.wrapping_mul(ft - fl)));
            self.rng = r.wrapping_mul(fh - fl);
        } else {
            self.rng = self.rng.wrapping_sub(r.wrapping_mul(ft - fh));
        }
        self.normalize_enc();
    }

    /// Encode `[fl, fh)` out of `1 << bits`.
    #[inline]
    pub fn encode_bin(&mut self, fl: u32, fh: u32, bits: u32) {
        let r = self.rng >> bits;
        let ft = 1u32 << bits;
        if fl > 0 {
            self.val = self
                .val
                .wrapping_add(self.rng.wrapping_sub(r.wrapping_mul(ft - fl)));
            self.rng = r.wrapping_mul(fh - fl);
        } else {
            self.rng = self.rng.wrapping_sub(r.wrapping_mul(ft - fh));
        }
        self.normalize_enc();
    }

    /// Encode one bit with probability `1/2^logp`.
    #[inline]
    pub fn enc_bit_logp(&mut self, bit: bool, logp: u32) {
        let r = self.rng;
        let l = self.val;
        let s = r >> logp;
        let r2 = r - s;
        if bit {
            self.val = l.wrapping_add(r2);
        }
        self.rng = if bit { s } else { r2 };
        self.normalize_enc();
    }

    /// Encode a symbol from an inverse-CDF table.
    #[inline]
    pub fn enc_icdf(&mut self, s: i32, icdf: &[u8], ftb: u32) {
        let r = self.rng >> ftb;
        if s > 0 {
            let a = icdf[(s - 1) as usize] as u32;
            let b = icdf[s as usize] as u32;
            self.val = self
                .val
                .wrapping_add(self.rng.wrapping_sub(r.wrapping_mul(a)));
            self.rng = r.wrapping_mul(a - b);
        } else {
            self.rng = self.rng.wrapping_sub(r.wrapping_mul(icdf[0] as u32));
        }
        self.normalize_enc();
    }

    /// Encode a symbol from a 16-bit inverse-CDF table.
    #[inline]
    pub fn enc_icdf16(&mut self, s: i32, icdf: &[u16], ftb: u32) {
        let r = self.rng >> ftb;
        if s > 0 {
            let a = icdf[(s - 1) as usize] as u32;
            let b = icdf[s as usize] as u32;
            self.val = self
                .val
                .wrapping_add(self.rng.wrapping_sub(r.wrapping_mul(a)));
            self.rng = r.wrapping_mul(a - b);
        } else {
            self.rng = self.rng.wrapping_sub(r.wrapping_mul(icdf[0] as u32));
        }
        self.normalize_enc();
    }

    /// Encode a uniform value in `[0, ft)`.
    pub fn enc_uint(&mut self, val: u32, ft: u32) {
        assert!(ft > 1, "ec_enc_uint needs ft > 1");
        let ft = ft - 1;
        let mut ftb = ilog(ft) as i32;
        if ftb > EC_UINT_BITS as i32 {
            ftb -= EC_UINT_BITS as i32;
            let f = (ft >> ftb) + 1;
            let fl = val >> ftb;
            self.encode(fl, fl + 1, f);
            self.enc_bits(val & ((1u32 << ftb) - 1), ftb as u32);
        } else {
            self.encode(val, val + 1, ft + 1);
        }
    }

    /// Encode raw bits at the end of the stream.
    pub fn enc_bits(&mut self, fl: u32, bits: u32) {
        assert!(bits > 0, "ec_enc_bits needs bits > 0");
        let mut window = self.end_window;
        let mut used = self.nend_bits;
        if used + bits as i32 > EC_WINDOW_SIZE as i32 {
            loop {
                let e = self.write_byte_at_end((window & EC_SYM_MAX) as u8);
                self.error |= e;
                window >>= EC_SYM_BITS;
                used -= EC_SYM_BITS as i32;
                if used < EC_SYM_BITS as i32 {
                    break;
                }
            }
        }
        window |= fl << (used as u32);
        used += bits as i32;
        self.end_window = window;
        self.nend_bits = used;
        self.nbits_total += bits as i32;
    }

    /// Finish the stream, padding and flushing the raw-bit window.
    pub fn enc_done(&mut self) {
        let mut l = EC_CODE_BITS as i32 - ilog(self.rng) as i32;
        let mut msk = (EC_CODE_TOP - 1) >> l;
        let mut end = self.val.wrapping_add(msk) & !msk;
        if (end | msk) >= self.val.wrapping_add(self.rng) {
            l += 1;
            msk >>= 1;
            end = self.val.wrapping_add(msk) & !msk;
        }
        while l > 0 {
            self.enc_carry_out((end >> EC_CODE_SHIFT) as i32);
            end = (end << EC_SYM_BITS) & (EC_CODE_TOP - 1);
            l -= EC_SYM_BITS as i32;
        }
        if self.rem >= 0 || self.ext > 0 {
            self.enc_carry_out(0);
        }
        let mut window = self.end_window;
        let mut used = self.nend_bits;
        while used >= EC_SYM_BITS as i32 {
            let e = self.write_byte_at_end((window & EC_SYM_MAX) as u8);
            self.error |= e;
            window >>= EC_SYM_BITS;
            used -= EC_SYM_BITS as i32;
        }
        if self.error == 0 {
            let start = self.offs as usize;
            let end = (self.storage - self.end_offs) as usize;
            if start <= end {
                self.buf[start..end].fill(0);
            }
            if used > 0 {
                if self.end_offs >= self.storage {
                    self.error = -1;
                } else {
                    let l = -l;
                    if self.offs + self.end_offs >= self.storage && l < used {
                        window &= (1u32 << l) - 1;
                        self.error = -1;
                    }
                    let idx = (self.storage - self.end_offs - 1) as usize;
                    self.buf[idx] |= window as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ilog_values() {
        assert_eq!(ilog(0), 0);
        assert_eq!(ilog(1), 1);
        assert_eq!(ilog(2), 2);
        assert_eq!(ilog(255), 8);
        assert_eq!(ilog(256), 9);
        assert_eq!(ilog(1 << 31), 32);
    }

    #[test]
    fn tiny_roundtrip() {
        let mut e = EcCtx::new_encoder(vec![0; 64], 64);
        let icdf = [224u8, 192, 160, 128, 96, 64, 32, 0];
        for i in 0..20 {
            e.enc_bit_logp(i & 1 == 0, 5);
            e.enc_icdf(i % 8, &icdf, 8);
        }
        e.enc_done();
        let mut d = EcCtx::new_decoder(e.buf.clone(), 64);
        for i in 0..20 {
            assert_eq!(d.dec_bit_logp(5), i & 1 == 0);
            assert_eq!(d.dec_icdf(&icdf, 8), i % 8);
        }
    }
}
