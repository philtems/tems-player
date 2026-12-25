//! Probability model (Annex B).
//!
//! This brick implements long-block frames, mono and stereo (per-band M/S).
//! Short blocks, PNS and TNS will be added as the format grows.

use super::pvq;
use super::range::stats::{self, Cat};
use super::range::{Prob, RangeDecoder, RangeEncoder, PROB_INIT};
use crate::tns::Tns;

/// Number of long-block bands.
pub const BANDS_LONG: usize = 49;

/// Number of short-block bands.
pub const BANDS_SHORT: usize = 14;

/// Shared probability tables (Annexe B).
#[derive(Debug, Clone)]
pub struct ProbTables {
    sf: [[Prob; 9]; 8],
    act: [[Prob; 2]; 8],
    zero: [[Prob; 8]; 8],
    exp: [[[Prob; 16]; 8]; 8],
    sign: [Prob; 8],
    stereo: [Prob; 3],
    pns_mode: Prob,
    pns_flag: [[Prob; 2]; 8],
    pns_sf: [[Prob; 8]; 8],
    intensity_flag: [[Prob; 2]; 8],
    intensity_sf: [[Prob; 6]; 8],
    tns_mode: Prob,
    pvq_mode: Prob,
    pvq_k: [[Prob; 16]; 8],
    pvq_sign: [Prob; 8],
}

impl Default for ProbTables {
    fn default() -> Self {
        // Per-frame adaptation starts from these priors. At low bitrates a
        // frame contains too few symbols per context to relearn 0.5 quickly,
        // so the priors carry most of the statistical information.
        const ACT: [[Prob; 2]; 8] = [
            [410, 205],
            [410, 205],
            [512, 307],
            [717, 512],
            [1024, 819],
            [1331, 1126],
            [1536, 1331],
            [1741, 1536],
        ];
        const EXP: [Prob; 4] = [1290, 881, 758, 717];
        let mut probs = Self {
            sf: [[PROB_INIT; 9]; 8],
            act: ACT,
            zero: [[PROB_INIT; 8]; 8],
            exp: [[[PROB_INIT; 16]; 8]; 8],
            sign: [PROB_INIT; 8],
            stereo: [PROB_INIT; 3],
            pns_mode: PROB_INIT,
            pns_flag: [[PROB_INIT; 2]; 8],
            pns_sf: [[PROB_INIT; 8]; 8],
            intensity_flag: [[PROB_INIT; 2]; 8],
            intensity_sf: [[PROB_INIT; 6]; 8],
            tns_mode: PROB_INIT,
            pvq_mode: PROB_INIT,
            pvq_k: [[PROB_INIT; 16]; 8],
            pvq_sign: [PROB_INIT; 8],
        };
        const ZERO: [Prob; 8] = [1024, 512, 307, 205, 1229, 1331, 1434, 1536];
        for bc in 0..8 {
            probs.zero[bc] = ZERO;
            for pe in 0..8 {
                for i in 0..16 {
                    probs.exp[bc][pe][i] = if i < EXP.len() { EXP[i] } else { 717 };
                }
            }
            probs.sf[bc][0] = 1495;
        }
        probs
    }
}

/// Number of bits of a PNS energy index (range 0..63).
pub const PNS_ENERGY_BITS: u32 = 6;
/// Largest valid PNS energy index.
pub const PNS_ENERGY_MAX: i32 = (1 << PNS_ENERGY_BITS) - 1;
/// Intensity scale range: `k = is / 4`, with `is` in `[-8, 7]`.
pub const INTENSITY_SCALE_MIN: i32 = -8;
/// Largest intensity scale code.
pub const INTENSITY_SCALE_MAX: i32 = 7;

/// Errors detected while decoding the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    /// A scalefactor exponent exceeded 8 or the value left `[-64, 63]`.
    InvalidScalefactor,
    /// A coefficient exponent exceeded 25.
    InvalidExponent,
    /// A PNS energy index left `[0, 63]`.
    InvalidPnsEnergy,
    /// An intensity scale left `[-8, 7]`.
    InvalidIntensity,
    /// A TNS coefficient code is outside `[-7, 7]`.
    InvalidTns,
    /// An invalid PVQ coefficient code or index.
    InvalidPvq,
    /// A tool is signalled but not implemented (intensity stereo, PNS, TNS).
    Unsupported,
}

/// Band class: 0 (low) to 7 (high).
#[inline]
pub fn band_class(band: usize, bands: usize) -> usize {
    ((band * 8) / bands).min(7)
}

/// Symbols of one mono, long-block frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonoLongFrame {
    pub global_gain: u8,
    /// First band using perceptual noise substitution, if any.
    pub pns_start_band: Option<u8>,
    /// Temporal noise shaping filter, if any.
    pub tns: Option<Tns>,
    pub scalefactors: Vec<i32>,
    pub band_active: Vec<bool>,
    /// PNS energy index (`0..=63`) per band, or `None` when the band is coded
    /// normally.
    pub pns: Vec<Option<i32>>,
    pub coefficients: Vec<Vec<i32>>,
}

/// The coded content of one channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelData {
    pub scalefactors: Vec<i32>,
    pub band_active: Vec<bool>,
    /// PNS energy index (`0..=63`) per band, or `None`.
    pub pns: Vec<Option<i32>>,
    /// Intensity scale (`-8..=7`, `k = is / 4`) for bands reconstructed from
    /// the other channel, or `None`.
    pub intensity: Vec<Option<i32>>,
    pub coefficients: Vec<Vec<i32>>,
}

/// Symbols of one stereo, long-block frame.
///
/// `ms_start_band` is `None` for L/R coding, or `Some(k)` when bands below
/// `k` are coded as mid/side and bands from `k` on are coded as L/R.
/// `pns_start_band` is shared by both channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StereoLongFrame {
    pub global_gain: [u8; 2],
    pub ms_start_band: Option<u8>,
    pub pns_start_band: Option<u8>,
    /// First band where channel 1 may be reconstructed from channel 0.
    pub intensity_start_band: Option<u8>,
    /// TNS filters for the left and right output channels.
    pub tns: [Option<Tns>; 2],
    pub channels: [ChannelData; 2],
}

/// Symbols of one parametric-stereo, long-block frame (profile 4).
///
/// Channel 0 is the full-band mid spectrum; channel 1 carries the true side
/// spectrum below `crossover_band` and is inactive above it. The high bands
/// are reconstructed from the mid channel and the per-group cues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PsLongFrame {
    pub global_gain: [u8; 2],
    pub crossover_band: u8,
    pub cues: Vec<crate::ps::PsCue>,
    pub tns: [Option<Tns>; 2],
    pub channels: [ChannelData; 2],
}

/// Number of short windows in an `EIGHT_SHORT` frame.
pub const SHORT_WINDOWS: usize = 8;

/// Band-active flags and coefficients of one short window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowData {
    pub band_active: Vec<bool>,
    pub coefficients: Vec<Vec<i32>>,
}

/// One channel of a short-block frame: shared scalefactors, one entry per
/// window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortChannel {
    pub scalefactors: Vec<i32>,
    pub windows: Vec<WindowData>,
}

/// Symbols of one mono, short-block frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonoShortFrame {
    pub global_gain: u8,
    pub scalefactors: Vec<i32>,
    pub windows: Vec<WindowData>,
}

/// Symbols of one stereo, short-block frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StereoShortFrame {
    pub global_gain: [u8; 2],
    pub ms_start_band: Option<u8>,
    pub channels: [ShortChannel; 2],
}

/// Zigzag `d -> u`: positive values map to odd, negative to even.
fn zigzag(d: i32) -> u32 {
    if d > 0 {
        d.unsigned_abs() * 2 - 1
    } else {
        d.unsigned_abs() * 2
    }
}

/// Inverse zigzag.
fn unzigzag(u: u32) -> i32 {
    if u & 1 == 1 {
        ((u + 1) / 2) as i32
    } else {
        -((u / 2) as i32)
    }
}

#[inline]
fn encode_scalefactor(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    bc: usize,
    prev_sf: i32,
    sf: i32,
) {
    let u = zigzag(sf - prev_sf);
    let e = 32 - u.leading_zeros();
    for i in 0..e {
        enc.encode_bit(&mut probs.sf[bc][i as usize], true);
    }
    enc.encode_bit(&mut probs.sf[bc][e as usize], false);
    for i in (0..e.saturating_sub(1)).rev() {
        enc.encode_bypass((u >> i) & 1 != 0);
    }
}

fn decode_scalefactor(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bc: usize,
    prev_sf: i32,
) -> Result<i32, ModelError> {
    let mut e = 0u32;
    loop {
        if e > 8 {
            return Err(ModelError::InvalidScalefactor);
        }
        let more = dec.decode_bit(&mut probs.sf[bc][e as usize]);
        if !more {
            break;
        }
        e += 1;
    }
    let mut u = if e == 0 { 0 } else { 1u32 << (e - 1) };
    for i in (0..e.saturating_sub(1)).rev() {
        if dec.decode_bypass() {
            u |= 1 << i;
        }
    }
    let sf = prev_sf + unzigzag(u);
    if !(-64..=63).contains(&sf) {
        return Err(ModelError::InvalidScalefactor);
    }
    Ok(sf)
}

#[inline]
fn encode_pns_energy(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    bc: usize,
    prev: i32,
    pe: i32,
) {
    stats::set_category(Cat::Pns);
    let u = zigzag(pe - prev);
    let e = 32 - u.leading_zeros();
    for i in 0..e {
        enc.encode_bit(&mut probs.pns_sf[bc][i as usize], true);
    }
    enc.encode_bit(&mut probs.pns_sf[bc][e as usize], false);
    for i in (0..e.saturating_sub(1)).rev() {
        enc.encode_bypass((u >> i) & 1 != 0);
    }
}

fn decode_pns_energy(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bc: usize,
    prev: i32,
) -> Result<i32, ModelError> {
    let mut e = 0u32;
    loop {
        if e > 7 {
            return Err(ModelError::InvalidScalefactor);
        }
        let more = dec.decode_bit(&mut probs.pns_sf[bc][e as usize]);
        if !more {
            break;
        }
        e += 1;
    }
    let mut u = if e == 0 { 0 } else { 1u32 << (e - 1) };
    for i in (0..e.saturating_sub(1)).rev() {
        if dec.decode_bypass() {
            u |= 1 << i;
        }
    }
    let pe = prev + unzigzag(u);
    if !(0..=PNS_ENERGY_MAX).contains(&pe) {
        return Err(ModelError::InvalidPnsEnergy);
    }
    Ok(pe)
}

#[inline]
fn encode_intensity_scale(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    bc: usize,
    prev: i32,
    is: i32,
) {
    stats::set_category(Cat::Intensity);
    let u = zigzag(is - prev);
    let e = 32 - u.leading_zeros();
    for i in 0..e {
        enc.encode_bit(&mut probs.intensity_sf[bc][i as usize], true);
    }
    enc.encode_bit(&mut probs.intensity_sf[bc][e as usize], false);
    for i in (0..e.saturating_sub(1)).rev() {
        enc.encode_bypass((u >> i) & 1 != 0);
    }
}

fn decode_intensity_scale(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bc: usize,
    prev: i32,
) -> Result<i32, ModelError> {
    let mut e = 0u32;
    loop {
        if e > 5 {
            return Err(ModelError::InvalidIntensity);
        }
        let more = dec.decode_bit(&mut probs.intensity_sf[bc][e as usize]);
        if !more {
            break;
        }
        e += 1;
    }
    let mut u = if e == 0 { 0 } else { 1u32 << (e - 1) };
    for i in (0..e.saturating_sub(1)).rev() {
        if dec.decode_bypass() {
            u |= 1 << i;
        }
    }
    let is = prev + unzigzag(u);
    if !(INTENSITY_SCALE_MIN..=INTENSITY_SCALE_MAX).contains(&is) {
        return Err(ModelError::InvalidIntensity);
    }
    Ok(is)
}

/// Per-band coefficient context: previous magnitude class and current zero run.
#[derive(Clone, Copy, Default)]
struct CoeffState {
    prev_e: u32,
    zero_run: u32,
}

/// Map the coefficient context to the eight `P_zero` slots: four for zero
/// runs (0, 1, 2, 3+) and four for the previous magnitude class.
#[inline]
fn zero_context(state: &CoeffState) -> usize {
    if state.prev_e == 0 {
        state.zero_run.min(3) as usize
    } else {
        4 + (state.prev_e.min(4) - 1) as usize
    }
}

#[inline]
fn k_code_bits(k: u32) -> f64 {
    let e = (32 - k.leading_zeros()) as f64;
    2.0 * e
}

fn scalar_cost(q: &[i32]) -> f64 {
    q.iter()
        .map(|&a| {
            if a == 0 {
                0.8
            } else {
                let e = (32 - a.unsigned_abs().leading_zeros()) as f64;
                1.0 + 1.6 * e
            }
        })
        .sum()
}

/// Conservative allowance for mode signalling and estimation error. The
/// scalar model is already tuned, so PVQ must win clearly to be selected.
const PVQ_MARGIN_BITS: f64 = 0.5;

fn pvq_data_cost(code: &pvq::PvqCode) -> f64 {
    1.0 + k_code_bits(code.k) + f64::from(code.bits) + f64::from(code.nonzero)
}

fn decide_pvq(coefficients: &[Vec<i32>], band_active: &[bool], widths: &[usize]) -> bool {
    let mut scalar = 0.0;
    let mut pvq = 0.0;
    let mut any = false;
    for (b, &active) in band_active.iter().enumerate() {
        if !active {
            continue;
        }
        let q = &coefficients[b];
        if q.len() != widths[b] {
            return false;
        }
        let Some(code) = pvq::encode(q) else {
            return false;
        };
        scalar += scalar_cost(q);
        pvq += pvq_data_cost(&code);
        any = true;
    }
    any && pvq + PVQ_MARGIN_BITS < scalar
}

fn encode_pvq_k(enc: &mut RangeEncoder, probs: &mut ProbTables, bc: usize, k: u32) {
    stats::set_category(Cat::Pvq);
    let e = 32 - k.leading_zeros();
    for i in 0..e {
        let bit = i + 1 < e;
        if i <= 15 {
            enc.encode_bit(&mut probs.pvq_k[bc][i as usize], bit);
        } else {
            enc.encode_bypass(bit);
        }
    }
    for i in (0..e.saturating_sub(1)).rev() {
        enc.encode_bypass((k >> i) & 1 != 0);
    }
}

fn decode_pvq_k(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bc: usize,
) -> Result<u32, ModelError> {
    let mut continuation = 0u32;
    loop {
        let bit = if continuation < 16 {
            dec.decode_bit(&mut probs.pvq_k[bc][continuation as usize])
        } else {
            dec.decode_bypass()
        };
        if !bit {
            break;
        }
        continuation += 1;
        if continuation > 31 {
            return Err(ModelError::InvalidPvq);
        }
    }
    let e = continuation + 1;
    let mut k = 1u32 << (e - 1);
    for i in (0..e.saturating_sub(1)).rev() {
        if dec.decode_bypass() {
            k |= 1 << i;
        }
    }
    if k == 0 {
        return Err(ModelError::InvalidPvq);
    }
    Ok(k)
}

#[inline]
fn encode_coefficient(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    bc: usize,
    state: &mut CoeffState,
    q: i32,
) {
    let pe = state.prev_e.min(7) as usize;
    let zc = zero_context(state);
    let a = q.unsigned_abs();
    stats::add_zero(a != 0);
    if a == 0 {
        stats::set_category(Cat::Zero);
        enc.encode_bit(&mut probs.zero[bc][zc], true);
        state.prev_e = 0;
        state.zero_run = (state.zero_run + 1).min(3);
        return;
    }
    stats::set_category(Cat::Zero);
    enc.encode_bit(&mut probs.zero[bc][zc], false);
    let e = 32 - a.leading_zeros();
    stats::add_magnitude(a);
    stats::set_category(Cat::Exponent);
    for i in 0..e {
        let bit = i + 1 < e;
        if i <= 15 {
            enc.encode_bit(&mut probs.exp[bc][pe][i as usize], bit);
        } else {
            enc.encode_bypass(bit);
        }
    }
    stats::set_category(Cat::Mantissa);
    for i in (0..e.saturating_sub(1)).rev() {
        enc.encode_bypass((a >> i) & 1 != 0);
    }
    stats::set_category(Cat::Sign);
    enc.encode_bit(&mut probs.sign[bc], q < 0);
    state.prev_e = e.min(7);
    state.zero_run = 0;
}

fn decode_coefficient(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bc: usize,
    state: &mut CoeffState,
) -> Result<i32, ModelError> {
    let pe = state.prev_e.min(7) as usize;
    let zc = zero_context(state);
    if dec.decode_bit(&mut probs.zero[bc][zc]) {
        state.prev_e = 0;
        state.zero_run = (state.zero_run + 1).min(3);
        return Ok(0);
    }
    let mut cont = 0u32;
    loop {
        let bit = if cont < 16 {
            dec.decode_bit(&mut probs.exp[bc][pe][cont as usize])
        } else {
            dec.decode_bypass()
        };
        if !bit {
            break;
        }
        cont += 1;
        if cont > 24 {
            return Err(ModelError::InvalidExponent);
        }
    }
    let e = cont + 1;
    let mut a = 1u32 << (e - 1);
    for i in (0..e.saturating_sub(1)).rev() {
        if dec.decode_bypass() {
            a |= 1 << i;
        }
    }
    let negative = dec.decode_bit(&mut probs.sign[bc]);
    state.prev_e = e.min(7);
    state.zero_run = 0;
    Ok(if negative { -(a as i32) } else { a as i32 })
}

fn encode_scalefactors(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    widths: &[usize],
    scalefactors: &[i32],
) {
    stats::set_category(Cat::Scalefactor);
    let bands = widths.len();
    assert_eq!(scalefactors.len(), bands);
    let mut prev_sf = 0i32;
    for b in 0..bands {
        let bc = band_class(b, bands);
        encode_scalefactor(enc, probs, bc, prev_sf, scalefactors[b]);
        prev_sf = scalefactors[b];
    }
}

fn encode_window(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    widths: &[usize],
    band_active: &[bool],
    pns: &[Option<i32>],
    intensity: &[Option<i32>],
    coefficients: &[Vec<i32>],
    pns_start_band: Option<u8>,
    intensity_start_band: Option<u8>,
    pvq_enabled: bool,
) {
    let bands = widths.len();
    assert_eq!(band_active.len(), bands);
    assert!(pns.len() == bands, "PNS vector length mismatch");
    assert!(intensity.len() == bands, "intensity vector length mismatch");
    let pns_start = pns_start_band.map(usize::from).unwrap_or(usize::MAX);
    let intensity_start = intensity_start_band.map(usize::from).unwrap_or(usize::MAX);
    let mut prev_active = false;
    let mut prev_pns = false;
    let mut prev_pe = 0i32;
    let mut prev_intensity = false;
    let mut prev_is = 0i32;
    let use_pvq = pvq_enabled && decide_pvq(coefficients, band_active, widths);
    if pvq_enabled {
        stats::add_pvq(use_pvq);
        stats::set_category(Cat::Pvq);
        enc.encode_bit(&mut probs.pvq_mode, use_pvq);
    }
    for b in 0..bands {
        let bc = band_class(b, bands);
        if b >= pns_start {
            stats::set_category(Cat::Pns);
            let is_pns = pns[b].is_some();
            enc.encode_bit(&mut probs.pns_flag[bc][usize::from(prev_pns)], is_pns);
            prev_pns = is_pns;
            if let Some(pe) = pns[b] {
                encode_pns_energy(enc, probs, bc, prev_pe, pe);
                prev_pe = pe;
                prev_active = false;
                continue;
            }
        }
        if b >= intensity_start {
            stats::set_category(Cat::Intensity);
            let is_intensity = intensity[b].is_some();
            enc.encode_bit(
                &mut probs.intensity_flag[bc][usize::from(prev_intensity)],
                is_intensity,
            );
            prev_intensity = is_intensity;
            if let Some(is) = intensity[b] {
                encode_intensity_scale(enc, probs, bc, prev_is, is);
                prev_is = is;
                prev_active = false;
                continue;
            }
        }
        let active = band_active[b];
        stats::set_category(Cat::Active);
        enc.encode_bit(&mut probs.act[bc][usize::from(prev_active)], active);
        prev_active = active;
        if active {
            if use_pvq {
                let qvec = &coefficients[b];
                let code = pvq::encode(qvec).expect("PVQ decision guarantees an encodable band");
                encode_pvq_k(enc, probs, bc, code.k);
                stats::set_category(Cat::Pvq);
                for i in (0..code.bits).rev() {
                    enc.encode_bypass((code.index >> i) & 1 != 0);
                }
                for &q in qvec.iter() {
                    if q != 0 {
                        enc.encode_bit(&mut probs.pvq_sign[bc], q < 0);
                    }
                }
            } else {
                let mut state = CoeffState::default();
                for k in 0..widths[b] {
                    let q = coefficients[b].get(k).copied().unwrap_or(0);
                    encode_coefficient(enc, probs, bc, &mut state, q);
                }
            }
        }
    }
}

fn encode_channel(
    enc: &mut RangeEncoder,
    probs: &mut ProbTables,
    widths: &[usize],
    scalefactors: &[i32],
    band_active: &[bool],
    pns: &[Option<i32>],
    intensity: &[Option<i32>],
    coefficients: &[Vec<i32>],
    pns_start_band: Option<u8>,
    intensity_start_band: Option<u8>,
    pvq_enabled: bool,
) {
    encode_scalefactors(enc, probs, widths, scalefactors);
    encode_window(
        enc,
        probs,
        widths,
        band_active,
        pns,
        intensity,
        coefficients,
        pns_start_band,
        intensity_start_band,
        pvq_enabled,
    );
}

fn encode_tns(enc: &mut RangeEncoder, probs: &mut ProbTables, tns: Option<Tns>) {
    stats::set_category(Cat::Tns);
    enc.encode_bit(&mut probs.tns_mode, tns.is_some());
    if let Some(tns) = tns {
        for &coeff in &tns.coeffs {
            let code = (coeff as u8) & 0x0F;
            for i in (0..4).rev() {
                enc.encode_bypass((code >> i) & 1 != 0);
            }
        }
    }
}

fn decode_tns(dec: &mut RangeDecoder, probs: &mut ProbTables) -> Result<Option<Tns>, ModelError> {
    if !dec.decode_bit(&mut probs.tns_mode) {
        return Ok(None);
    }
    let mut coeffs = [0i8; crate::tns::ORDER];
    for slot in &mut coeffs {
        let mut code = 0u8;
        for _ in 0..4 {
            code = (code << 1) | u8::from(dec.decode_bypass());
        }
        let value = if code & 8 != 0 {
            code as i8 - 16
        } else {
            code as i8
        };
        if !(-7..=7).contains(&value) {
            return Err(ModelError::InvalidTns);
        }
        *slot = value;
    }
    Ok(Some(Tns { coeffs }))
}

fn encode_pns_header(enc: &mut RangeEncoder, probs: &mut ProbTables, start: Option<u8>) {
    enc.encode_bit(&mut probs.pns_mode, start.is_some());
    if let Some(start) = start {
        for i in (0..6).rev() {
            enc.encode_bypass((start >> i) & 1 != 0);
        }
    }
}

fn decode_pns_header(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
) -> Result<Option<u8>, ModelError> {
    if !dec.decode_bit(&mut probs.pns_mode) {
        return Ok(None);
    }
    let mut start = 0u8;
    for _ in 0..6 {
        start = (start << 1) | u8::from(dec.decode_bypass());
    }
    Ok(Some(start))
}

fn decode_scalefactors(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    bands: usize,
) -> Result<Vec<i32>, ModelError> {
    let mut scalefactors = Vec::with_capacity(bands);
    let mut prev_sf = 0i32;
    for b in 0..bands {
        let bc = band_class(b, bands);
        let sf = decode_scalefactor(dec, probs, bc, prev_sf)?;
        scalefactors.push(sf);
        prev_sf = sf;
    }
    Ok(scalefactors)
}

fn decode_window(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    widths: &[usize],
    pns_start_band: Option<u8>,
    intensity_start_band: Option<u8>,
    pvq_enabled: bool,
) -> Result<(WindowData, Vec<Option<i32>>, Vec<Option<i32>>), ModelError> {
    let bands = widths.len();
    let pns_start = pns_start_band.map(usize::from).unwrap_or(usize::MAX);
    let intensity_start = intensity_start_band.map(usize::from).unwrap_or(usize::MAX);
    let mut band_active = Vec::with_capacity(bands);
    let mut coefficients = Vec::with_capacity(bands);
    let mut pns = vec![None; bands];
    let mut intensity = vec![None; bands];
    let mut prev_active = false;
    let mut prev_pns = false;
    let mut prev_pe = 0i32;
    let mut prev_intensity = false;
    let mut prev_is = 0i32;
    let use_pvq = pvq_enabled && dec.decode_bit(&mut probs.pvq_mode);
    for b in 0..bands {
        let bc = band_class(b, bands);
        if b >= pns_start {
            let is_pns = dec.decode_bit(&mut probs.pns_flag[bc][usize::from(prev_pns)]);
            prev_pns = is_pns;
            if is_pns {
                let pe = decode_pns_energy(dec, probs, bc, prev_pe)?;
                prev_pe = pe;
                pns[b] = Some(pe);
                band_active.push(false);
                coefficients.push(Vec::new());
                prev_active = false;
                continue;
            }
        }
        if b >= intensity_start {
            let is_intensity =
                dec.decode_bit(&mut probs.intensity_flag[bc][usize::from(prev_intensity)]);
            prev_intensity = is_intensity;
            if is_intensity {
                let is = decode_intensity_scale(dec, probs, bc, prev_is)?;
                prev_is = is;
                intensity[b] = Some(is);
                band_active.push(false);
                coefficients.push(Vec::new());
                prev_active = false;
                continue;
            }
        }
        let active = dec.decode_bit(&mut probs.act[bc][usize::from(prev_active)]);
        prev_active = active;
        band_active.push(active);
        if active {
            if use_pvq {
                let k = decode_pvq_k(dec, probs, bc)?;
                if k > 1_000_000 {
                    return Err(ModelError::InvalidPvq);
                }
                let n = widths[b];
                let big = (n as u32)
                    .checked_add(k)
                    .and_then(|value| value.checked_sub(1))
                    .ok_or(ModelError::InvalidPvq)?;
                let codespace = pvq::binomial(big, k).ok_or(ModelError::InvalidPvq)?;
                let bits = pvq::bits_for_codespace(codespace);
                let mut index = 0u128;
                for _ in 0..bits {
                    index = (index << 1) | u128::from(dec.decode_bypass());
                }
                let magnitudes = pvq::unrank(n, k, index).ok_or(ModelError::InvalidPvq)?;
                let nonzero = magnitudes.iter().filter(|&&m| m > 0).count();
                let mut signs = Vec::with_capacity(nonzero);
                for _ in 0..nonzero {
                    signs.push(dec.decode_bit(&mut probs.pvq_sign[bc]));
                }
                let band = pvq::apply_signs(&magnitudes, &signs).ok_or(ModelError::InvalidPvq)?;
                coefficients.push(band);
                continue;
            }
            let mut state = CoeffState::default();
            let mut band = Vec::with_capacity(widths[b]);
            for _ in 0..widths[b] {
                band.push(decode_coefficient(dec, probs, bc, &mut state)?);
            }
            coefficients.push(band);
        } else {
            coefficients.push(Vec::new());
        }
    }
    Ok((
        WindowData {
            band_active,
            coefficients,
        },
        pns,
        intensity,
    ))
}

fn decode_channel(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    widths: &[usize],
    pns_start_band: Option<u8>,
    intensity_start_band: Option<u8>,
    pvq_enabled: bool,
) -> Result<ChannelData, ModelError> {
    let scalefactors = decode_scalefactors(dec, probs, widths.len())?;
    let (window, pns, intensity) = decode_window(
        dec,
        probs,
        widths,
        pns_start_band,
        intensity_start_band,
        pvq_enabled,
    )?;
    Ok(ChannelData {
        scalefactors,
        band_active: window.band_active,
        pns,
        intensity,
        coefficients: window.coefficients,
    })
}

/// Encode one mono, long-block frame. `widths` holds the band widths.
pub fn encode_mono_long_frame(frame: &MonoLongFrame, widths: &[usize]) -> Vec<u8> {
    encode_mono_long_frame_mode(frame, widths, false)
}

/// Encode one mono, long-block frame, optionally using the PVQ coefficient
/// mode.
pub fn encode_mono_long_frame_mode(frame: &MonoLongFrame, widths: &[usize], pvq: bool) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for i in (0..8).rev() {
        enc.encode_bypass((frame.global_gain >> i) & 1 != 0);
    }
    stats::set_category(Cat::Pns);
    encode_pns_header(&mut enc, &mut probs, frame.pns_start_band);
    encode_tns(&mut enc, &mut probs, frame.tns);
    let no_intensity = vec![None; widths.len()];
    encode_channel(
        &mut enc,
        &mut probs,
        widths,
        &frame.scalefactors,
        &frame.band_active,
        &frame.pns,
        &no_intensity,
        &frame.coefficients,
        frame.pns_start_band,
        None,
        pvq,
    );
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one mono, long-block frame. `widths` holds the band widths.
pub fn decode_mono_long_frame(bytes: &[u8], widths: &[usize]) -> Result<MonoLongFrame, ModelError> {
    decode_mono_long_frame_mode(bytes, widths, false)
}

/// Decode one mono, long-block frame, optionally using the PVQ coefficient
/// mode.
pub fn decode_mono_long_frame_mode(
    bytes: &[u8],
    widths: &[usize],
    pvq: bool,
) -> Result<MonoLongFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = 0u8;
    for _ in 0..8 {
        global_gain = (global_gain << 1) | u8::from(dec.decode_bypass());
    }
    let pns_start_band = decode_pns_header(&mut dec, &mut probs)?;
    let tns = decode_tns(&mut dec, &mut probs)?;
    let data = decode_channel(&mut dec, &mut probs, widths, pns_start_band, None, pvq)?;
    Ok(MonoLongFrame {
        global_gain,
        pns_start_band,
        tns,
        scalefactors: data.scalefactors,
        band_active: data.band_active,
        pns: data.pns,
        coefficients: data.coefficients,
    })
}

/// Encode one stereo, long-block frame.
pub fn encode_stereo_long_frame(frame: &StereoLongFrame, widths: &[usize]) -> Vec<u8> {
    encode_stereo_long_frame_mode(frame, widths, false)
}

/// Encode one stereo, long-block frame, optionally using PVQ.
pub fn encode_stereo_long_frame_mode(
    frame: &StereoLongFrame,
    widths: &[usize],
    pvq: bool,
) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for ch in 0..2 {
        for i in (0..8).rev() {
            enc.encode_bypass((frame.global_gain[ch] >> i) & 1 != 0);
        }
    }
    stats::set_category(Cat::Stereo);
    match frame.ms_start_band {
        Some(start) => {
            enc.encode_bit(&mut probs.stereo[0], true);
            for i in (0..6).rev() {
                enc.encode_bypass((start >> i) & 1 != 0);
            }
        }
        None => enc.encode_bit(&mut probs.stereo[0], false),
    }
    enc.encode_bit(&mut probs.stereo[1], frame.intensity_start_band.is_some());
    if let Some(start) = frame.intensity_start_band {
        for i in (0..6).rev() {
            enc.encode_bypass((start >> i) & 1 != 0);
        }
    }
    enc.encode_bit(&mut probs.stereo[2], frame.pns_start_band.is_some());
    if let Some(start) = frame.pns_start_band {
        for i in (0..6).rev() {
            enc.encode_bypass((start >> i) & 1 != 0);
        }
    }
    for ch in 0..2 {
        encode_tns(&mut enc, &mut probs, frame.tns[ch]);
    }
    for ch in 0..2 {
        let intensity_start = if ch == 1 {
            frame.intensity_start_band
        } else {
            None
        };
        encode_channel(
            &mut enc,
            &mut probs,
            widths,
            &frame.channels[ch].scalefactors,
            &frame.channels[ch].band_active,
            &frame.channels[ch].pns,
            &frame.channels[ch].intensity,
            &frame.channels[ch].coefficients,
            frame.pns_start_band,
            intensity_start,
            pvq,
        );
    }
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one stereo, long-block frame.
pub fn decode_stereo_long_frame(
    bytes: &[u8],
    widths: &[usize],
) -> Result<StereoLongFrame, ModelError> {
    decode_stereo_long_frame_mode(bytes, widths, false)
}

/// Decode one stereo, long-block frame, optionally using PVQ.
pub fn decode_stereo_long_frame_mode(
    bytes: &[u8],
    widths: &[usize],
    pvq: bool,
) -> Result<StereoLongFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = [0u8; 2];
    for ch in 0..2 {
        for _ in 0..8 {
            global_gain[ch] = (global_gain[ch] << 1) | u8::from(dec.decode_bypass());
        }
    }
    let ms_start_band = if dec.decode_bit(&mut probs.stereo[0]) {
        let mut start = 0u8;
        for _ in 0..6 {
            start = (start << 1) | u8::from(dec.decode_bypass());
        }
        Some(start)
    } else {
        None
    };
    let intensity_start_band = if dec.decode_bit(&mut probs.stereo[1]) {
        let mut start = 0u8;
        for _ in 0..6 {
            start = (start << 1) | u8::from(dec.decode_bypass());
        }
        Some(start)
    } else {
        None
    };
    let pns_start_band = if dec.decode_bit(&mut probs.stereo[2]) {
        let mut start = 0u8;
        for _ in 0..6 {
            start = (start << 1) | u8::from(dec.decode_bypass());
        }
        Some(start)
    } else {
        None
    };
    let mut tns = [None; 2];
    for slot in &mut tns {
        *slot = decode_tns(&mut dec, &mut probs)?;
    }
    let ch0 = decode_channel(&mut dec, &mut probs, widths, pns_start_band, None, pvq)?;
    let ch1 = decode_channel(
        &mut dec,
        &mut probs,
        widths,
        pns_start_band,
        intensity_start_band,
        pvq,
    )?;
    Ok(StereoLongFrame {
        global_gain,
        ms_start_band,
        pns_start_band,
        intensity_start_band,
        tns,
        channels: [ch0, ch1],
    })
}

/// Encode one parametric-stereo, long-block frame (profile 4).
pub fn encode_ps_long_frame(frame: &PsLongFrame, widths: &[usize]) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for ch in 0..2 {
        for i in (0..8).rev() {
            enc.encode_bypass((frame.global_gain[ch] >> i) & 1 != 0);
        }
    }
    stats::set_category(Cat::Stereo);
    for i in (0..6).rev() {
        enc.encode_bypass((frame.crossover_band >> i) & 1 != 0);
    }
    for cue in &frame.cues {
        let ild = (i32::from(cue.ild) - i32::from(crate::ps::PS_ILD_MIN)) as u8;
        for i in (0..5).rev() {
            enc.encode_bypass((ild >> i) & 1 != 0);
        }
        let icc = cue.icc & 7;
        for i in (0..3).rev() {
            enc.encode_bypass((icc >> i) & 1 != 0);
        }
    }
    for ch in 0..2 {
        encode_tns(&mut enc, &mut probs, frame.tns[ch]);
    }
    let no_pns = vec![None; widths.len()];
    let no_intensity = vec![None; widths.len()];
    for ch in 0..2 {
        encode_channel(
            &mut enc,
            &mut probs,
            widths,
            &frame.channels[ch].scalefactors,
            &frame.channels[ch].band_active,
            &no_pns,
            &no_intensity,
            &frame.channels[ch].coefficients,
            None,
            None,
            false,
        );
    }
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one parametric-stereo, long-block frame (profile 4).
pub fn decode_ps_long_frame(bytes: &[u8], widths: &[usize]) -> Result<PsLongFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = [0u8; 2];
    for ch in 0..2 {
        for _ in 0..8 {
            global_gain[ch] = (global_gain[ch] << 1) | u8::from(dec.decode_bypass());
        }
    }
    let mut crossover_band = 0u8;
    for _ in 0..6 {
        crossover_band = (crossover_band << 1) | u8::from(dec.decode_bypass());
    }
    if usize::from(crossover_band) > widths.len() {
        return Err(ModelError::Unsupported);
    }
    let groups = crate::ps::cue_count(widths.len(), usize::from(crossover_band));
    let mut cues = Vec::with_capacity(groups);
    for _ in 0..groups {
        let mut ild_code = 0u8;
        for _ in 0..5 {
            ild_code = (ild_code << 1) | u8::from(dec.decode_bypass());
        }
        let mut icc = 0u8;
        for _ in 0..3 {
            icc = (icc << 1) | u8::from(dec.decode_bypass());
        }
        let ild = i32::from(crate::ps::PS_ILD_MIN) + i32::from(ild_code);
        if ild > i32::from(crate::ps::PS_ILD_MAX) {
            return Err(ModelError::Unsupported);
        }
        cues.push(crate::ps::PsCue {
            ild: ild as i8,
            icc,
        });
    }
    let mut tns = [None; 2];
    for slot in &mut tns {
        *slot = decode_tns(&mut dec, &mut probs)?;
    }
    let ch0 = decode_channel(&mut dec, &mut probs, widths, None, None, false)?;
    let ch1 = decode_channel(&mut dec, &mut probs, widths, None, None, false)?;
    Ok(PsLongFrame {
        global_gain,
        crossover_band,
        cues,
        tns,
        channels: [ch0, ch1],
    })
}

/// Encode one mono, long-block frame using the lightweight profile syntax.
///
/// The lightweight bitstream omits PNS and intensity headers/flags and only
/// carries scalar coefficient coding plus optional TNS. The frame structure is
/// the same as [`MonoLongFrame`] so the rest of the encoder can reuse it.
pub fn encode_mono_long_frame_light(frame: &MonoLongFrame, widths: &[usize]) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for i in (0..8).rev() {
        enc.encode_bypass((frame.global_gain >> i) & 1 != 0);
    }
    encode_tns(&mut enc, &mut probs, frame.tns);
    let bands = widths.len();
    let no_pns = vec![None; bands];
    let no_intensity = vec![None; bands];
    encode_channel(
        &mut enc,
        &mut probs,
        widths,
        &frame.scalefactors,
        &frame.band_active,
        &no_pns,
        &no_intensity,
        &frame.coefficients,
        None,
        None,
        false,
    );
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one mono, long-block frame in the lightweight profile syntax.
pub fn decode_mono_long_frame_light(
    bytes: &[u8],
    widths: &[usize],
) -> Result<MonoLongFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = 0u8;
    for _ in 0..8 {
        global_gain = (global_gain << 1) | u8::from(dec.decode_bypass());
    }
    let tns = decode_tns(&mut dec, &mut probs)?;
    let data = decode_channel(&mut dec, &mut probs, widths, None, None, false)?;
    Ok(MonoLongFrame {
        global_gain,
        pns_start_band: None,
        tns,
        scalefactors: data.scalefactors,
        band_active: data.band_active,
        pns: data.pns,
        coefficients: data.coefficients,
    })
}

/// Encode one stereo, long-block frame using the lightweight profile syntax.
///
/// Stereo signalling is a single full-band M/S bit; there is no partial M/S
/// start band, no intensity stereo and no PNS.
pub fn encode_stereo_long_frame_light(frame: &StereoLongFrame, widths: &[usize]) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for ch in 0..2 {
        for i in (0..8).rev() {
            enc.encode_bypass((frame.global_gain[ch] >> i) & 1 != 0);
        }
    }
    stats::set_category(Cat::Stereo);
    enc.encode_bit(&mut probs.stereo[0], frame.ms_start_band.is_some());
    for ch in 0..2 {
        encode_tns(&mut enc, &mut probs, frame.tns[ch]);
    }
    let bands = widths.len();
    let no_pns = vec![None; bands];
    let no_intensity = vec![None; bands];
    for ch in 0..2 {
        encode_channel(
            &mut enc,
            &mut probs,
            widths,
            &frame.channels[ch].scalefactors,
            &frame.channels[ch].band_active,
            &no_pns,
            &no_intensity,
            &frame.channels[ch].coefficients,
            None,
            None,
            false,
        );
    }
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one stereo, long-block frame in the lightweight profile syntax.
pub fn decode_stereo_long_frame_light(
    bytes: &[u8],
    widths: &[usize],
) -> Result<StereoLongFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = [0u8; 2];
    for ch in 0..2 {
        for _ in 0..8 {
            global_gain[ch] = (global_gain[ch] << 1) | u8::from(dec.decode_bypass());
        }
    }
    let ms_start_band = dec
        .decode_bit(&mut probs.stereo[0])
        .then_some(widths.len() as u8);
    let mut tns = [None; 2];
    for slot in &mut tns {
        *slot = decode_tns(&mut dec, &mut probs)?;
    }
    let ch0 = decode_channel(&mut dec, &mut probs, widths, None, None, false)?;
    let ch1 = decode_channel(&mut dec, &mut probs, widths, None, None, false)?;
    Ok(StereoLongFrame {
        global_gain,
        ms_start_band,
        pns_start_band: None,
        intensity_start_band: None,
        tns,
        channels: [ch0, ch1],
    })
}

/// Encode one mono, short-block frame. `widths` holds the 14 short band widths.
pub fn encode_mono_short_frame(frame: &MonoShortFrame, widths: &[usize]) -> Vec<u8> {
    encode_mono_short_frame_mode(frame, widths, false)
}

/// Encode one mono, short-block frame, optionally using PVQ.
pub fn encode_mono_short_frame_mode(
    frame: &MonoShortFrame,
    widths: &[usize],
    pvq: bool,
) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for i in (0..8).rev() {
        enc.encode_bypass((frame.global_gain >> i) & 1 != 0);
    }
    encode_scalefactors(&mut enc, &mut probs, widths, &frame.scalefactors);
    let no_pns = vec![None; widths.len()];
    let no_intensity = vec![None; widths.len()];
    for window in &frame.windows {
        encode_window(
            &mut enc,
            &mut probs,
            widths,
            &window.band_active,
            &no_pns,
            &no_intensity,
            &window.coefficients,
            None,
            None,
            pvq,
        );
    }
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

/// Decode one mono, short-block frame.
pub fn decode_mono_short_frame(
    bytes: &[u8],
    widths: &[usize],
) -> Result<MonoShortFrame, ModelError> {
    decode_mono_short_frame_mode(bytes, widths, false)
}

/// Decode one mono, short-block frame, optionally using PVQ.
pub fn decode_mono_short_frame_mode(
    bytes: &[u8],
    widths: &[usize],
    pvq: bool,
) -> Result<MonoShortFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = 0u8;
    for _ in 0..8 {
        global_gain = (global_gain << 1) | u8::from(dec.decode_bypass());
    }
    let scalefactors = decode_scalefactors(&mut dec, &mut probs, widths.len())?;
    let mut windows = Vec::with_capacity(SHORT_WINDOWS);
    for _ in 0..SHORT_WINDOWS {
        let (window, _, _) = decode_window(&mut dec, &mut probs, widths, None, None, pvq)?;
        windows.push(window);
    }
    Ok(MonoShortFrame {
        global_gain,
        scalefactors,
        windows,
    })
}

/// Encode one stereo, short-block frame.
pub fn encode_stereo_short_frame(frame: &StereoShortFrame, widths: &[usize]) -> Vec<u8> {
    encode_stereo_short_frame_mode(frame, widths, false)
}

/// Encode one stereo, short-block frame, optionally using PVQ.
pub fn encode_stereo_short_frame_mode(
    frame: &StereoShortFrame,
    widths: &[usize],
    pvq: bool,
) -> Vec<u8> {
    let _profile = crate::profile::timer();
    stats::reset_frame();
    let mut enc = RangeEncoder::new();
    let mut probs = ProbTables::default();
    stats::set_category(Cat::Gain);
    for ch in 0..2 {
        for i in (0..8).rev() {
            enc.encode_bypass((frame.global_gain[ch] >> i) & 1 != 0);
        }
    }
    stats::set_category(Cat::Stereo);
    match frame.ms_start_band {
        Some(start) => {
            enc.encode_bit(&mut probs.stereo[0], true);
            for i in (0..6).rev() {
                enc.encode_bypass((start >> i) & 1 != 0);
            }
        }
        None => enc.encode_bit(&mut probs.stereo[0], false),
    }
    enc.encode_bit(&mut probs.stereo[1], false);
    enc.encode_bit(&mut probs.stereo[2], false);
    let no_pns = vec![None; widths.len()];
    let no_intensity = vec![None; widths.len()];
    for ch in 0..2 {
        encode_scalefactors(
            &mut enc,
            &mut probs,
            widths,
            &frame.channels[ch].scalefactors,
        );
        for window in &frame.channels[ch].windows {
            encode_window(
                &mut enc,
                &mut probs,
                widths,
                &window.band_active,
                &no_pns,
                &no_intensity,
                &window.coefficients,
                None,
                None,
                pvq,
            );
        }
    }
    let out = enc.finish();
    crate::profile::stop(&crate::profile::RANGE_NS, _profile);
    out
}

fn decode_short_channel(
    dec: &mut RangeDecoder,
    probs: &mut ProbTables,
    widths: &[usize],
    pvq: bool,
) -> Result<ShortChannel, ModelError> {
    let scalefactors = decode_scalefactors(dec, probs, widths.len())?;
    let mut windows = Vec::with_capacity(SHORT_WINDOWS);
    for _ in 0..SHORT_WINDOWS {
        let (window, _, _) = decode_window(dec, probs, widths, None, None, pvq)?;
        windows.push(window);
    }
    Ok(ShortChannel {
        scalefactors,
        windows,
    })
}

/// Decode one stereo, short-block frame.
pub fn decode_stereo_short_frame(
    bytes: &[u8],
    widths: &[usize],
) -> Result<StereoShortFrame, ModelError> {
    decode_stereo_short_frame_mode(bytes, widths, false)
}

/// Decode one stereo, short-block frame, optionally using PVQ.
pub fn decode_stereo_short_frame_mode(
    bytes: &[u8],
    widths: &[usize],
    pvq: bool,
) -> Result<StereoShortFrame, ModelError> {
    let mut dec = RangeDecoder::new(bytes);
    let mut probs = ProbTables::default();
    let mut global_gain = [0u8; 2];
    for ch in 0..2 {
        for _ in 0..8 {
            global_gain[ch] = (global_gain[ch] << 1) | u8::from(dec.decode_bypass());
        }
    }
    let ms_start_band = if dec.decode_bit(&mut probs.stereo[0]) {
        let mut start = 0u8;
        for _ in 0..6 {
            start = (start << 1) | u8::from(dec.decode_bypass());
        }
        Some(start)
    } else {
        None
    };
    if dec.decode_bit(&mut probs.stereo[1]) {
        return Err(ModelError::Unsupported);
    }
    if dec.decode_bit(&mut probs.stereo[2]) {
        return Err(ModelError::Unsupported);
    }
    let ch0 = decode_short_channel(&mut dec, &mut probs, widths, pvq)?;
    let ch1 = decode_short_channel(&mut dec, &mut probs, widths, pvq)?;
    Ok(StereoShortFrame {
        global_gain,
        ms_start_band,
        channels: [ch0, ch1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).expect("hex byte"))
            .collect()
    }

    const W44_LONG: [usize; 49] = [
        3, 2, 3, 2, 2, 3, 2, 3, 3, 2, 3, 3, 3, 3, 3, 4, 3, 4, 4, 5, 4, 5, 6, 5, 7, 7, 7, 9, 9, 11,
        11, 13, 14, 15, 17, 19, 19, 22, 23, 25, 28, 31, 36, 42, 51, 66, 90, 136, 236,
    ];

    #[test]
    fn band_widths_cover_the_spectrum() {
        assert_eq!(W44_LONG.iter().sum::<usize>(), 1024);
    }

    #[test]
    fn v1_bypass_bits() {
        let bits = [0xA5u8, 0x3C];
        let mut enc = RangeEncoder::new();
        for byte in bits {
            for i in (0..8).rev() {
                enc.encode_bypass((byte >> i) & 1 != 0);
            }
        }
        let out = enc.finish();
        assert_eq!(out, hex("00 A5 3B FC 00 00"));

        let mut dec = RangeDecoder::new(&out);
        for byte in bits {
            for i in (0..8).rev() {
                assert_eq!(dec.decode_bypass(), (byte >> i) & 1 != 0);
            }
        }
    }

    #[test]
    fn v2_adaptive_bits() {
        let bytes = [0xB2u8, 0xE5, 0x4B, 0x99, 0x74, 0xAC, 0x36, 0xCA];
        let mut enc = RangeEncoder::new();
        let mut prob = PROB_INIT;
        for byte in bytes {
            for i in (0..8).rev() {
                enc.encode_bit(&mut prob, (byte >> i) & 1 != 0);
            }
        }
        let out = enc.finish();
        assert_eq!(out, hex("00 B0 A6 96 0B 7B D1 F7 C2 42 91 A0 00"));

        let mut dec = RangeDecoder::new(&out);
        let mut prob = PROB_INIT;
        for byte in bytes {
            for i in (0..8).rev() {
                assert_eq!(dec.decode_bit(&mut prob), (byte >> i) & 1 != 0);
            }
        }
        assert_eq!(prob, 1021);
    }

    #[test]
    fn v3_model_trace() {
        let bands = W44_LONG.len();
        let scalefactors: Vec<i32> = (0..bands).map(|b| b.min(5) as i32).collect();
        let mut band_active = vec![false; bands];
        band_active[0] = true;
        let mut coefficients = vec![Vec::new(); bands];
        coefficients[0] = vec![5, 0, -2];
        let frame = MonoLongFrame {
            global_gain: 200,
            pns_start_band: None,
            tns: None,
            scalefactors,
            band_active,
            pns: vec![None; bands],
            coefficients,
        };

        let out = encode_mono_long_frame(&frame, &W44_LONG);
        assert_eq!(
            out,
            hex("00 C8 27 96 24 63 8E 2D 0D 5E 92 40 00 00 00 00 00 00 00")
        );

        let decoded = decode_mono_long_frame(&out, &W44_LONG).expect("decode");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn mono_pvq_round_trip() {
        let bands = W44_LONG.len();
        let mut band_active = vec![false; bands];
        let mut coefficients = vec![Vec::new(); bands];
        let band = 40;
        let mut q = vec![0i32; W44_LONG[band]];
        q[5] = 1;
        q[20] = -2;
        band_active[band] = true;
        coefficients[band] = q;
        let frame = MonoLongFrame {
            global_gain: 200,
            pns_start_band: None,
            tns: None,
            scalefactors: vec![0; bands],
            band_active,
            pns: vec![None; bands],
            coefficients,
        };
        let scalar = encode_mono_long_frame_mode(&frame, &W44_LONG, false);
        let pvq = encode_mono_long_frame_mode(&frame, &W44_LONG, true);
        assert_ne!(scalar, pvq, "PVQ mode was not selected");
        let decoded = decode_mono_long_frame_mode(&pvq, &W44_LONG, true).expect("decode");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn mono_pns_round_trip() {
        let bands = W44_LONG.len();
        let mut band_active = vec![false; bands];
        band_active[0] = true;
        let mut coefficients = vec![Vec::new(); bands];
        coefficients[0] = vec![7, -3, 0];
        let mut pns = vec![None; bands];
        pns[20] = Some(30);
        pns[25] = Some(12);
        pns[40] = Some(0);
        let frame = MonoLongFrame {
            global_gain: 198,
            pns_start_band: Some(20),
            tns: None,
            scalefactors: (0..bands).map(|b| (b % 5) as i32 - 2).collect(),
            band_active,
            pns,
            coefficients,
        };
        let bytes = encode_mono_long_frame(&frame, &W44_LONG);
        let decoded = decode_mono_long_frame(&bytes, &W44_LONG).expect("decode");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn stereo_intensity_round_trip() {
        let bands = W44_LONG.len();
        let make = |value: i32, side: bool| {
            let mut band_active = vec![false; bands];
            let mut coefficients = vec![Vec::new(); bands];
            let mut intensity = vec![None; bands];
            for (b, &w) in W44_LONG.iter().enumerate() {
                if b < 24 {
                    band_active[b] = true;
                    coefficients[b] = vec![value; w];
                }
            }
            if side {
                intensity[24] = Some(-6);
                intensity[25] = Some(4);
                intensity[40] = Some(0);
            }
            ChannelData {
                scalefactors: (0..bands).map(|b| (b % 7) as i32 - 3).collect(),
                band_active,
                pns: vec![None; bands],
                intensity,
                coefficients,
            }
        };
        let frame = StereoLongFrame {
            global_gain: [200, 205],
            ms_start_band: Some(bands as u8),
            pns_start_band: None,
            intensity_start_band: Some(24),
            tns: [None, None],
            channels: [make(5, false), make(-2, true)],
        };
        let bytes = encode_stereo_long_frame(&frame, &W44_LONG);
        let decoded = decode_stereo_long_frame(&bytes, &W44_LONG).expect("decode");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn scalefactor_zigzag_round_trip() {
        for d in -128..=127 {
            assert_eq!(unzigzag(zigzag(d)), d);
        }
    }

    #[test]
    fn stereo_long_frame_round_trip() {
        let bands = W44_LONG.len();
        let make = |value: i32| {
            let mut band_active = Vec::with_capacity(bands);
            let mut coefficients = Vec::with_capacity(bands);
            for (b, &w) in W44_LONG.iter().enumerate() {
                let active = b % 3 != 2;
                band_active.push(active);
                if active {
                    coefficients.push(vec![value; w]);
                } else {
                    coefficients.push(Vec::new());
                }
            }
            ChannelData {
                scalefactors: (0..bands).map(|b| (b % 7) as i32 - 3).collect(),
                band_active,
                pns: vec![None; bands],
                intensity: vec![None; bands],
                coefficients,
            }
        };
        for ms in [None, Some(0), Some(24), Some(49)] {
            let frame = StereoLongFrame {
                global_gain: [200, 210],
                ms_start_band: ms,
                pns_start_band: None,
                intensity_start_band: None,
                tns: [None, None],
                channels: [make(3), make(-5)],
            };
            let bytes = encode_stereo_long_frame(&frame, &W44_LONG);
            let decoded = decode_stereo_long_frame(&bytes, &W44_LONG).expect("decode");
            assert_eq!(decoded, frame, "ms={ms:?}");
        }
    }

    #[test]
    fn mono_short_frame_round_trip() {
        let widths = [2usize, 1, 1, 1, 2, 1, 3, 3, 5, 6, 9, 12, 20, 62];
        let make = |value: i32| WindowData {
            band_active: widths.iter().map(|_| true).collect(),
            coefficients: widths.iter().map(|&w| vec![value; w]).collect(),
        };
        let frame = MonoShortFrame {
            global_gain: 200,
            scalefactors: (0..widths.len()).map(|b| (b % 5) as i32 - 2).collect(),
            windows: (0..SHORT_WINDOWS)
                .map(|j| make(if j % 2 == 0 { 3 } else { -2 }))
                .collect(),
        };
        let bytes = encode_mono_short_frame(&frame, &widths);
        let decoded = decode_mono_short_frame(&bytes, &widths).expect("decode");
        assert_eq!(decoded, frame);
    }
}
