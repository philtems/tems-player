//! `.taa` container, frame headers and the file-level codec.
//!
//! v0 scope: mono/stereo, 16-bit, 44.1/48 kHz, long and short blocks, no CRC,
//! no bit reservoir. The encoder prepends one priming frame of `N` zeros so
//! that the decoder can discard the first `N` output samples.

use std::f64::consts::FRAC_1_SQRT_2;
use std::io::{Read, Write};

use crate::alloc::{allocate_mono, allocate_stereo, BandSource, ShapeSmoothing};
use crate::anticollapse::{self, AntiCollapse};
use crate::entropy::{
    decode_mono_long_frame_light, decode_mono_long_frame_mode, decode_mono_short_frame_mode,
    decode_ps_long_frame, decode_stereo_long_frame_light, decode_stereo_long_frame_mode,
    decode_stereo_short_frame_mode, encode_mono_long_frame_light, encode_mono_long_frame_mode,
    encode_mono_short_frame_mode, encode_ps_long_frame, encode_stereo_long_frame_light,
    encode_stereo_long_frame_mode, encode_stereo_short_frame_mode, ChannelData, MonoLongFrame,
    MonoShortFrame, PsLongFrame, ShortChannel, StereoLongFrame, StereoShortFrame, WindowData,
    INTENSITY_SCALE_MAX, INTENSITY_SCALE_MIN,
};
use crate::error::{Error, Result};
use crate::fft::Complex;
use crate::fold::{self, Fold};
use crate::mdct::{
    imdct_into, long_window, mdct, mdct_into, short_offset, short_window, ImdctTables, MdctTables,
    WindowSequence,
};
use crate::profile;
use crate::ps;
use crate::psy::{PsyConfig, PsyFrame, PsyState, StereoPsy};
use crate::quantize::{dequantize, quantize_inv, step};
use crate::sbr;
use crate::spread::{self, Spread};
use crate::wav::{read_wav, write_wav, WavInfo};

/// Samples per channel in one frame.
pub const FRAME_SAMPLES: usize = 1024;

/// Size of the fixed stream header, in bytes.
pub const STREAM_HEADER_BYTES: u64 = 21;

/// Supported bitrates, indexed by `br_index`.
pub const BITRATES: [u32; 6] = [64_000, 96_000, 128_000, 192_000, 256_000, 384_000];

/// Supported sample rates, indexed by `fs_index`.
pub const SAMPLE_RATES: [u32; 2] = [44_100, 48_000];

/// A sane upper bound for a v0 stream (about 1.7 hours mono at 44.1 kHz).
const MAX_SAMPLES: u64 = 1 << 28;

const EDGES_44100: [usize; 50] = [
    0, 3, 5, 8, 10, 12, 15, 17, 20, 23, 25, 28, 31, 34, 37, 40, 44, 47, 51, 55, 60, 64, 69, 75, 80,
    87, 94, 101, 110, 119, 130, 141, 154, 168, 183, 200, 219, 238, 260, 283, 308, 336, 367, 403,
    445, 496, 562, 652, 788, 1024,
];

const EDGES_48000: [usize; 50] = [
    0, 3, 5, 7, 9, 12, 14, 16, 19, 21, 24, 26, 29, 32, 34, 37, 41, 44, 47, 51, 55, 60, 64, 69, 75,
    81, 87, 94, 102, 111, 121, 131, 143, 156, 171, 187, 204, 223, 243, 265, 288, 315, 344, 378,
    419, 469, 533, 624, 765, 1024,
];

const SHORT_EDGES_44100: [usize; 15] = [0, 2, 3, 4, 5, 7, 8, 11, 14, 19, 25, 34, 46, 66, 128];

const SHORT_EDGES_48000: [usize; 15] = [0, 1, 2, 4, 5, 6, 8, 10, 13, 18, 24, 32, 43, 63, 128];

/// Long-block band edges for a supported sample rate.
pub fn band_edges(sample_rate: u32) -> Result<&'static [usize]> {
    match sample_rate {
        44_100 => Ok(&EDGES_44100),
        48_000 => Ok(&EDGES_48000),
        _ => Err(Error::Unsupported("only 44.1 and 48 kHz are supported")),
    }
}

/// Short-block band edges for a supported sample rate.
pub fn short_band_edges(sample_rate: u32) -> Result<&'static [usize]> {
    match sample_rate {
        44_100 => Ok(&SHORT_EDGES_44100),
        48_000 => Ok(&SHORT_EDGES_48000),
        _ => Err(Error::Unsupported("only 44.1 and 48 kHz are supported")),
    }
}

/// Stream header (Annexe §15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamHeader {
    pub sample_rate: u32,
    pub channels: u8,
    pub bit_depth: u8,
    pub bitrate: u32,
    pub total_samples: u64,
    /// 0 = scalar, 1 = PVQ-lite, 2 = scalar + bit reservoir,
    /// 3 = lightweight scalar (long blocks only).
    pub profile: u8,
}

/// Lightweight profile identifier.
pub const PROFILE_LIGHT: u8 = 3;

/// Parametric-stereo profile identifier.
pub const PROFILE_PS: u8 = 4;

/// SBR profile identifier.
pub const PROFILE_SBR: u8 = 5;

/// Minimum bitrate accepted by the lightweight profile.
pub const LIGHT_MIN_BITRATE: u32 = 128_000;

/// Only bitrate accepted by the parametric-stereo profile.
pub const PS_BITRATE: u32 = 64_000;

/// Bitrates accepted by the SBR profile.
pub const SBR_BITRATES: [u32; 3] = [64_000, 96_000, 128_000];

fn fs_index(sample_rate: u32) -> Result<u8> {
    match sample_rate {
        44_100 => Ok(0),
        48_000 => Ok(1),
        _ => Err(Error::Unsupported("unsupported sample rate")),
    }
}

fn br_index(bitrate: u32) -> Result<u8> {
    BITRATES
        .iter()
        .position(|&b| b == bitrate)
        .map(|i| i as u8)
        .ok_or(Error::Unsupported("unsupported bitrate"))
}

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF).
fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Write the 21-byte stream header.
pub fn write_stream_header<W: Write>(writer: &mut W, header: &StreamHeader) -> Result<()> {
    let mut buf = Vec::with_capacity(21);
    buf.extend_from_slice(b"TAA1");
    buf.push(1); // version
    buf.push(header.profile);
    buf.push(fs_index(header.sample_rate)?);
    buf.push(header.channels);
    buf.push(header.bit_depth);
    buf.push(br_index(header.bitrate)?);
    buf.push(0); // reserved
    buf.extend_from_slice(&header.total_samples.to_le_bytes());
    let crc = crc16(&buf);
    buf.extend_from_slice(&crc.to_le_bytes());
    writer.write_all(&buf)?;
    Ok(())
}

/// Read and validate the 21-byte stream header.
pub fn read_stream_header<R: Read>(reader: &mut R) -> Result<StreamHeader> {
    let mut buf = [0u8; 21];
    reader.read_exact(&mut buf)?;
    if &buf[0..4] != b"TAA1" {
        return Err(Error::InvalidHeader("bad TAA magic"));
    }
    let stored = u16::from_le_bytes([buf[19], buf[20]]);
    if crc16(&buf[..19]) != stored {
        return Err(Error::InvalidHeader("bad stream header CRC"));
    }
    if buf[4] != 1 {
        return Err(Error::Unsupported("unsupported stream version"));
    }
    let profile = buf[5];
    if profile > PROFILE_SBR {
        return Err(Error::Unsupported("unsupported profile"));
    }
    let sample_rate = match buf[6] {
        0 => 44_100,
        1 => 48_000,
        _ => return Err(Error::Unsupported("unsupported sample rate index")),
    };
    let channels = buf[7];
    let bit_depth = buf[8];
    let bitrate = match buf[9] {
        i @ 0..=5 => BITRATES[i as usize],
        _ => return Err(Error::Unsupported("unsupported bitrate index")),
    };
    if profile == PROFILE_LIGHT && bitrate < LIGHT_MIN_BITRATE {
        return Err(Error::Unsupported(
            "lightweight profile requires 128 kb/s or higher",
        ));
    }
    if profile == PROFILE_PS {
        if bitrate != PS_BITRATE {
            return Err(Error::Unsupported(
                "parametric-stereo profile requires 64 kb/s",
            ));
        }
        if channels != 2 {
            return Err(Error::Unsupported(
                "parametric-stereo profile requires stereo",
            ));
        }
    }
    if profile == PROFILE_SBR && !SBR_BITRATES.contains(&bitrate) {
        return Err(Error::Unsupported(
            "SBR profile supports only 64, 96 and 128 kb/s",
        ));
    }
    let total_samples = u64::from_le_bytes(buf[11..19].try_into().unwrap());
    if total_samples > MAX_SAMPLES {
        return Err(Error::InvalidHeader("stream declares too many samples"));
    }
    Ok(StreamHeader {
        sample_rate,
        channels,
        bit_depth,
        bitrate,
        total_samples,
        profile,
    })
}

/// Frame header (Annexe §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub fs_index: u8,
    pub br_index: u8,
    pub channel_mode: u8,
    pub block_type: u8,
    pub padding: bool,
    /// Profile 2: presence of the one-byte reservoir extension.
    pub reservoir: bool,
    /// High two bits of `main_data_begin` (profile 2).
    pub reservoir_high: u8,
}

fn pack_frame_header(header: &FrameHeader) -> u32 {
    (0xFFFu32 << 20)
        | (1u32 << 17)
        | (u32::from(header.fs_index) << 12)
        | (u32::from(header.br_index) << 9)
        | (u32::from(header.channel_mode) << 7)
        | (u32::from(header.block_type) << 5)
        | (u32::from(header.padding) << 4)
        | (u32::from(header.reservoir) << 2)
        | u32::from(header.reservoir_high & 0x3)
}

fn unpack_frame_header(value: u32, profile: u8) -> Result<FrameHeader> {
    if (value >> 20) & 0xFFF != 0xFFF {
        return Err(Error::Corrupt("bad frame sync"));
    }
    if (value >> 17) & 0x7 != 1 {
        return Err(Error::Unsupported("unsupported frame version"));
    }
    if (value >> 15) & 0x3 != 0 {
        return Err(Error::Unsupported("unsupported profile"));
    }
    if (value >> 14) & 0x1 != 0 {
        return Err(Error::Unsupported("unsupported bit depth"));
    }
    if (value >> 3) & 0x1 != 0 {
        return Err(Error::Unsupported("frame CRC not implemented"));
    }
    let reservoir = (value >> 2) & 0x1 != 0;
    if reservoir && profile != 2 {
        return Err(Error::Unsupported("bit reservoir not implemented"));
    }
    if profile == 2 && !reservoir {
        return Err(Error::Corrupt("missing reservoir header"));
    }
    let reservoir_high = (value & 0x3) as u8;
    if profile != 2 && reservoir_high != 0 {
        return Err(Error::Unsupported("reserved frame header bits"));
    }
    Ok(FrameHeader {
        fs_index: ((value >> 12) & 0x3) as u8,
        br_index: ((value >> 9) & 0x7) as u8,
        channel_mode: ((value >> 7) & 0x3) as u8,
        block_type: ((value >> 5) & 0x3) as u8,
        padding: (value >> 4) & 1 != 0,
        reservoir,
        reservoir_high,
    })
}

/// Maximum cross-frame reservoir in bytes (10-bit `main_data_begin`).
const RESERVOIR_MAX: usize = 1023;

struct ReservoirFrame {
    header: FrameHeader,
    payload: Vec<u8>,
    capacity: usize,
    reservoir_in: u16,
}

/// Pack the encoded frames into the physical payload slots using the
/// continuous main-data stream described by each frame's `reservoir_in`.
fn write_reservoir_frames<W: Write>(writer: &mut W, frames: &[ReservoirFrame]) -> Result<()> {
    let total_capacity: usize = frames.iter().map(|frame| frame.capacity).sum();
    let mut physical = vec![0u8; total_capacity];
    let mut offset = 0usize;
    let mut written_end = 0usize;
    for frame in frames {
        let begin = usize::from(frame.reservoir_in);
        if begin > offset {
            return Err(Error::InvalidConfig("invalid reservoir state"));
        }
        let start = offset - begin;
        if start < written_end {
            return Err(Error::InvalidConfig("overlapping reservoir data"));
        }
        let end = start + frame.payload.len();
        if end > offset + frame.capacity {
            return Err(Error::InvalidConfig(
                "frame payload exceeds reservoir capacity",
            ));
        }
        physical[start..end].copy_from_slice(&frame.payload);
        written_end = end;
        offset += frame.capacity;
    }
    offset = 0;
    for frame in frames {
        let mut header = frame.header;
        header.reservoir = true;
        header.reservoir_high = ((u32::from(frame.reservoir_in) >> 8) & 0x3) as u8;
        writer.write_all(&pack_frame_header(&header).to_be_bytes())?;
        writer.write_all(&[frame.reservoir_in as u8])?;
        writer.write_all(&physical[offset..offset + frame.capacity])?;
        offset += frame.capacity;
    }
    Ok(())
}

fn block_type_index(seq: WindowSequence) -> u8 {
    match seq {
        WindowSequence::OnlyLong => 0,
        WindowSequence::LongStart => 1,
        WindowSequence::EightShort => 2,
        WindowSequence::LongStop => 3,
    }
}

fn block_type_sequence(index: u8) -> Result<WindowSequence> {
    match index {
        0 => Ok(WindowSequence::OnlyLong),
        1 => Ok(WindowSequence::LongStart),
        2 => Ok(WindowSequence::EightShort),
        3 => Ok(WindowSequence::LongStop),
        _ => Err(Error::Corrupt("invalid block type")),
    }
}

/// Nominal frame size in bytes, before the padding bit.
pub fn nominal_frame_bytes(bitrate: u32, sample_rate: u32) -> usize {
    (bitrate as usize * 128) / sample_rate as usize
}

/// Actual frame size in bytes, including the padding bit.
pub fn frame_bytes(bitrate: u32, sample_rate: u32, padding: bool) -> usize {
    nominal_frame_bytes(bitrate, sample_rate) + usize::from(padding)
}

/// Nominal frame size for the half-rate SBR profile (2048 output samples per
/// frame, before the padding bit).
pub fn sbr_nominal_frame_bytes(bitrate: u32, sample_rate: u32) -> usize {
    (bitrate as usize * 256) / sample_rate as usize
}

/// Actual SBR frame size in bytes, including the padding bit.
pub fn sbr_frame_bytes(bitrate: u32, sample_rate: u32, padding: bool) -> usize {
    sbr_nominal_frame_bytes(bitrate, sample_rate) + usize::from(padding)
}

struct PaddingAccumulator {
    sample_rate: u32,
    remainder: u32,
    accum: u32,
}

impl PaddingAccumulator {
    fn new(bitrate: u32, sample_rate: u32) -> Self {
        Self::with_factor(bitrate, sample_rate, 128)
    }

    fn with_factor(bitrate: u32, sample_rate: u32, factor: u32) -> Self {
        let remainder = (u64::from(bitrate) * u64::from(factor) % u64::from(sample_rate)) as u32;
        Self {
            sample_rate,
            remainder,
            accum: 0,
        }
    }

    fn next(&mut self) -> bool {
        self.accum += self.remainder;
        if self.accum >= self.sample_rate {
            self.accum -= self.sample_rate;
            true
        } else {
            false
        }
    }
}

/// Offline block-type plan: short blocks around detected attacks.
fn plan_block_types(primed: &[Vec<f64>], frames: usize) -> Vec<WindowSequence> {
    if frames < 2 {
        return vec![WindowSequence::OnlyLong; frames];
    }
    let n = FRAME_SAMPLES;
    let mut energy = vec![0.0f64; frames];
    for (i, slot) in energy.iter_mut().enumerate() {
        let base = i * n;
        let mut sum = 0.0;
        for channel in primed {
            for t in 0..n {
                let v = channel.get(base + t).copied().unwrap_or(0.0);
                sum += v * v;
            }
        }
        *slot = sum;
    }
    let attack: Vec<bool> = (0..frames)
        .map(|i| i > 0 && energy[i] > 4.0 * energy[i - 1] && energy[i] > 1.0e6)
        .collect();

    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 1;
    while i < frames {
        if attack[i] {
            let a = i;
            let mut b = i;
            while b + 1 < frames && attack[b + 1] {
                b += 1;
            }
            runs.push((a, b));
            i = b + 1;
        } else {
            i += 1;
        }
    }
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in runs {
        if let Some(last) = merged.last_mut() {
            if a <= last.1 + 2 {
                last.1 = b;
                continue;
            }
        }
        merged.push((a, b));
    }

    let mut plan = vec![WindowSequence::OnlyLong; frames];
    for (a, b) in merged {
        let a = a.max(1);
        let b = b.min(frames.saturating_sub(2));
        if a > b {
            continue;
        }
        plan[a - 1] = WindowSequence::LongStart;
        for slot in plan.iter_mut().take(b + 1).skip(a) {
            *slot = WindowSequence::EightShort;
        }
        plan[b + 1] = WindowSequence::LongStop;
    }

    // Cascade the allowed-sequence rules until stable.
    for _ in 0..3 {
        for i in 0..frames {
            let invalid = match plan[i] {
                WindowSequence::LongStart => {
                    i + 1 >= frames || plan[i + 1] != WindowSequence::EightShort
                }
                WindowSequence::EightShort => {
                    (i == 0
                        || !matches!(
                            plan[i - 1],
                            WindowSequence::LongStart | WindowSequence::EightShort
                        ))
                        || (i + 1 >= frames
                            || !matches!(
                                plan[i + 1],
                                WindowSequence::EightShort | WindowSequence::LongStop
                            ))
                }
                WindowSequence::LongStop => i == 0 || plan[i - 1] != WindowSequence::EightShort,
                WindowSequence::OnlyLong => false,
            };
            if invalid {
                plan[i] = WindowSequence::OnlyLong;
            }
        }
    }
    plan
}

fn build_mono_frame(
    spectrum: &[f64],
    edges: &[usize],
    widths: &[usize],
    pns_mask: &[bool],
    pns_threshold: &[f64],
    pns_start: Option<u8>,
    tns: Option<crate::tns::Tns>,
    global_gain: u8,
    scalefactors: &[i32],
) -> MonoLongFrame {
    profile::bump(&profile::ENCODE_CALLS);
    let bands = widths.len();
    let mut band_active = vec![false; bands];
    let mut coefficients = vec![Vec::new(); bands];
    let mut pns = vec![None; bands];
    let start = pns_start.map(usize::from).unwrap_or(usize::MAX);
    for b in 0..bands {
        let delta = step(global_gain, scalefactors[b]);
        let inv_delta = 1.0 / delta;
        let samples = &spectrum[edges[b]..edges[b + 1]];
        let candidate = b >= start && pns_mask.get(b).copied().unwrap_or(false);
        let mut band = Vec::with_capacity(widths[b]);
        let mut any = false;
        let mut nonzero = 0usize;
        let mut energy = 0.0f64;
        let mut noise = 0.0f64;
        for &x in samples {
            let q = quantize_inv(x, inv_delta);
            any |= q != 0;
            if q != 0 {
                nonzero += 1;
            }
            if candidate {
                energy += x * x;
                let y = dequantize(q, delta);
                noise += (x - y) * (x - y);
            }
            band.push(q);
        }
        if candidate && noise > pns_threshold[b] && nonzero * 4 <= widths[b] {
            if let Some(pe) = pns_energy_index(energy, delta) {
                pns[b] = Some(pe);
                continue;
            }
        }
        if any {
            band_active[b] = true;
            coefficients[b] = band;
        }
    }
    let pns_start_band = if pns.iter().any(Option::is_some) {
        pns_start
    } else {
        None
    };
    MonoLongFrame {
        global_gain,
        pns_start_band,
        tns,
        scalefactors: scalefactors.to_vec(),
        band_active,
        pns,
        coefficients,
    }
}

/// PNS energy index `pe` such that the band energy is
/// `Delta^2 * 2^(pe/4)`, or `None` when it does not fit the 6-bit index.
fn pns_energy_index(energy: f64, delta: f64) -> Option<i32> {
    if energy <= 0.0 || delta <= 0.0 {
        return None;
    }
    let ratio = energy / (delta * delta);
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let pe = (4.0 * ratio.log2()).round() as i32;
    (0..=63).contains(&pe).then_some(pe)
}

/// Bands whose spectrum is noise-like enough for perceptual noise
/// substitution. Long blocks only; the decision does not depend on the
/// quantizer step so that the allocation search stays well behaved.
fn pns_candidates(
    spectrum: &[f64],
    psy: &PsyFrame,
    edges: &[usize],
    sample_rate: u32,
    min_freq_hz: f64,
) -> Vec<bool> {
    let bands = edges.len() - 1;
    let bin_hz = f64::from(sample_rate) / (2.0 * FRAME_SAMPLES as f64);
    let mut out = vec![false; bands];
    for (b, slot) in out.iter_mut().enumerate() {
        let (a, z) = (edges[b], edges[b + 1]);
        let width = z - a;
        if width < 3 {
            continue;
        }
        let center = 0.5 * (a + z) as f64 * bin_hz;
        if center < min_freq_hz {
            continue;
        }
        let energy: f64 = spectrum[a..z].iter().map(|x| x * x).sum();
        if energy <= psy.threshold[b].max(1e-30) * 0.5 {
            continue;
        }
        let mut log_power = 0.0f64;
        for &x in &spectrum[a..z] {
            log_power += (x * x + 1e-30).ln();
        }
        let geometric = (log_power / width as f64).exp();
        let arithmetic = energy / width as f64;
        let flatness = geometric / arithmetic.max(1e-30);
        *slot = flatness >= 0.3;
    }
    out
}

fn first_candidate(mask: &[bool]) -> Option<u8> {
    mask.iter().position(|&x| x).map(|b| b as u8)
}

/// Per-band intensity scales for channel 1. Bands where channel 1 can be
/// reconstructed as `k * channel0` within its masking threshold get a scale;
/// the result is sparse, so only the bands that need it pay a flag.
fn intensity_plan(
    ch0: &[f64],
    ch1: &[f64],
    psy1: &PsyFrame,
    edges: &[usize],
    sample_rate: u32,
    min_freq_hz: f64,
) -> (Option<u8>, Vec<Option<i32>>) {
    let bands = edges.len() - 1;
    let bin_hz = f64::from(sample_rate) / (2.0 * FRAME_SAMPLES as f64);
    let mut scales = vec![None; bands];
    let mut start = None;
    for b in 0..bands {
        let (a, z) = (edges[b], edges[b + 1]);
        let center = 0.5 * (a + z) as f64 * bin_hz;
        if center < min_freq_hz {
            continue;
        }
        let mut e0 = 0.0f64;
        let mut e1 = 0.0f64;
        let mut dot = 0.0f64;
        for i in a..z {
            e0 += ch0[i] * ch0[i];
            e1 += ch1[i] * ch1[i];
            dot += ch0[i] * ch1[i];
        }
        if e0 <= 1e-30 || e1 <= psy1.threshold[b].max(1e-30) * 0.5 {
            continue;
        }
        let k = dot / e0;
        let is = (k * 4.0).round().clamp(
            f64::from(INTENSITY_SCALE_MIN),
            f64::from(INTENSITY_SCALE_MAX),
        ) as i32;
        if is == 0 {
            continue;
        }
        let kq = f64::from(is) / 4.0;
        let residual = (e1 - 2.0 * kq * dot + kq * kq * e0).max(0.0);
        if residual > psy1.threshold[b] {
            continue;
        }
        let correlation = dot / (e0 * e1).sqrt();
        if correlation < 0.5 {
            continue;
        }
        scales[b] = Some(is);
        if start.is_none() {
            start = Some(b as u8);
        }
    }
    (start, scales)
}

fn choose_mono_long_payload(
    spectrum: &[f64],
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    sample_rate: u32,
    pns_enabled: bool,
    tilt: i32,
    smoothing: ShapeSmoothing,
    tns: Option<crate::tns::Tns>,
    pvq: bool,
) -> Vec<u8> {
    let pns_mask = if pns_enabled {
        pns_candidates(spectrum, psy, edges, sample_rate, 3_000.0)
    } else {
        vec![false; widths.len()]
    };
    let pns_start = first_candidate(&pns_mask);
    allocate_mono(
        BandSource::Long { spectrum },
        psy,
        edges,
        widths,
        capacity,
        true,
        tilt,
        smoothing,
        |gain, sf| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_mono_long_frame_mode(
                    &build_mono_frame(
                        spectrum,
                        edges,
                        widths,
                        &pns_mask,
                        &psy.threshold,
                        pns_start,
                        tns,
                        gain,
                        sf,
                    ),
                    widths,
                    pvq,
                )
            })
        },
    )
    .payload
}

fn build_short_windows(
    spectra: &[Vec<f64>],
    edges: &[usize],
    widths: &[usize],
    global_gain: u8,
    scalefactors: &[i32],
) -> Vec<WindowData> {
    profile::bump(&profile::ENCODE_CALLS);
    let bands = widths.len();
    spectra
        .iter()
        .map(|spectrum| {
            let mut band_active = vec![false; bands];
            let mut coefficients = vec![Vec::new(); bands];
            for b in 0..bands {
                let delta = step(global_gain, scalefactors[b]);
                let inv_delta = 1.0 / delta;
                let mut band = Vec::with_capacity(widths[b]);
                let mut any = false;
                for &x in &spectrum[edges[b]..edges[b + 1]] {
                    let q = quantize_inv(x, inv_delta);
                    any |= q != 0;
                    band.push(q);
                }
                if any {
                    band_active[b] = true;
                    coefficients[b] = band;
                }
            }
            WindowData {
                band_active,
                coefficients,
            }
        })
        .collect()
}

fn build_mono_short_frame(
    spectra: &[Vec<f64>],
    edges: &[usize],
    widths: &[usize],
    global_gain: u8,
    scalefactors: &[i32],
) -> MonoShortFrame {
    MonoShortFrame {
        global_gain,
        scalefactors: scalefactors.to_vec(),
        windows: build_short_windows(spectra, edges, widths, global_gain, scalefactors),
    }
}

fn choose_mono_short_payload(
    spectra: &[Vec<f64>],
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    tilt: i32,
    smoothing: ShapeSmoothing,
    pvq: bool,
) -> Vec<u8> {
    allocate_mono(
        BandSource::Short { spectra },
        psy,
        edges,
        widths,
        capacity,
        true,
        tilt,
        smoothing,
        |gain, sf| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_mono_short_frame_mode(
                    &build_mono_short_frame(spectra, edges, widths, gain, sf),
                    widths,
                    pvq,
                )
            })
        },
    )
    .payload
}

fn build_stereo_channels(
    ch0: &[f64],
    ch1: &[f64],
    edges: &[usize],
    widths: &[usize],
    pns_masks: [&[bool]; 2],
    pns_thresholds: [&[f64]; 2],
    pns_start: Option<u8>,
    intensity_start: Option<u8>,
    intensity_scales: Option<&[Option<i32>]>,
    gains: [u8; 2],
    scalefactors: [&[i32]; 2],
) -> [ChannelData; 2] {
    profile::bump(&profile::ENCODE_CALLS);
    let bands = widths.len();
    let empty = || ChannelData {
        scalefactors: vec![0; bands],
        band_active: vec![false; bands],
        pns: vec![None; bands],
        intensity: vec![None; bands],
        coefficients: vec![Vec::new(); bands],
    };
    let mut channels = [empty(), empty()];
    let start = pns_start.map(usize::from).unwrap_or(usize::MAX);
    let int_start = intensity_start.map(usize::from).unwrap_or(usize::MAX);
    for (ch, spec) in [ch0, ch1].iter().enumerate() {
        for b in 0..bands {
            let intensity_here = ch == 1
                && b >= int_start
                && (channels[0].band_active[b] || channels[0].pns[b].is_some())
                && intensity_scales
                    .and_then(|scales| scales.get(b).copied().flatten())
                    .is_some();
            if intensity_here {
                channels[1].intensity[b] =
                    intensity_scales.and_then(|scales| scales.get(b).copied().flatten());
                continue;
            }
            let carrier = ch == 0
                && b >= int_start
                && intensity_scales
                    .and_then(|scales| scales.get(b).copied().flatten())
                    .is_some();
            let delta = step(gains[ch], scalefactors[ch][b]);
            let inv_delta = 1.0 / delta;
            let samples = &spec[edges[b]..edges[b + 1]];
            let candidate =
                !carrier && b >= start && pns_masks[ch].get(b).copied().unwrap_or(false);
            let mut band = Vec::with_capacity(widths[b]);
            let mut any = false;
            let mut nonzero = 0usize;
            let mut energy = 0.0f64;
            let mut noise = 0.0f64;
            for &x in samples {
                let q = quantize_inv(x, inv_delta);
                any |= q != 0;
                if q != 0 {
                    nonzero += 1;
                }
                if candidate {
                    energy += x * x;
                    let y = dequantize(q, delta);
                    noise += (x - y) * (x - y);
                }
                band.push(q);
            }
            if candidate && noise > pns_thresholds[ch][b] && nonzero * 4 <= widths[b] {
                if let Some(pe) = pns_energy_index(energy, delta) {
                    channels[ch].pns[b] = Some(pe);
                    continue;
                }
            }
            if any {
                channels[ch].band_active[b] = true;
                channels[ch].coefficients[b] = band;
            }
        }
        channels[ch].scalefactors.copy_from_slice(scalefactors[ch]);
    }
    channels
}

fn build_stereo_frame(
    ch0: &[f64],
    ch1: &[f64],
    ms_start_band: Option<u8>,
    pns_masks: [&[bool]; 2],
    pns_thresholds: [&[f64]; 2],
    pns_start: Option<u8>,
    intensity_start: Option<u8>,
    intensity_scales: Option<&[Option<i32>]>,
    tns: [Option<crate::tns::Tns>; 2],
    gains: [u8; 2],
    scalefactors: [&[i32]; 2],
    edges: &[usize],
    widths: &[usize],
) -> StereoLongFrame {
    let channels = build_stereo_channels(
        ch0,
        ch1,
        edges,
        widths,
        pns_masks,
        pns_thresholds,
        pns_start,
        intensity_start,
        intensity_scales,
        gains,
        scalefactors,
    );
    let intensity_start_band = if channels[1].intensity.iter().any(Option::is_some) {
        intensity_start
    } else {
        None
    };
    let pns_start_band = if channels.iter().any(|ch| ch.pns.iter().any(Option::is_some)) {
        pns_start
    } else {
        None
    };
    StereoLongFrame {
        global_gain: gains,
        ms_start_band,
        pns_start_band,
        intensity_start_band,
        tns,
        channels,
    }
}

fn build_stereo_short_channels(
    ch0: &[Vec<f64>],
    ch1: &[Vec<f64>],
    edges: &[usize],
    widths: &[usize],
    gains: [u8; 2],
    scalefactors: [&[i32]; 2],
) -> [ShortChannel; 2] {
    [
        ShortChannel {
            scalefactors: scalefactors[0].to_vec(),
            windows: build_short_windows(ch0, edges, widths, gains[0], scalefactors[0]),
        },
        ShortChannel {
            scalefactors: scalefactors[1].to_vec(),
            windows: build_short_windows(ch1, edges, widths, gains[1], scalefactors[1]),
        },
    ]
}

fn build_stereo_short_frame(
    ch0: &[Vec<f64>],
    ch1: &[Vec<f64>],
    ms_start_band: Option<u8>,
    gains: [u8; 2],
    scalefactors: [&[i32]; 2],
    edges: &[usize],
    widths: &[usize],
) -> StereoShortFrame {
    StereoShortFrame {
        global_gain: gains,
        ms_start_band,
        channels: build_stereo_short_channels(ch0, ch1, edges, widths, gains, scalefactors),
    }
}

fn mix_bands(
    l: &[f64],
    r: &[f64],
    m: &[f64],
    s: &[f64],
    edges: &[usize],
    ms_start_band: Option<u8>,
) -> (Vec<f64>, Vec<f64>) {
    match ms_start_band {
        None => (l.to_vec(), r.to_vec()),
        Some(k) => {
            let k = k as usize;
            let mut ch0 = l.to_vec();
            let mut ch1 = r.to_vec();
            for b in 0..edges.len() - 1 {
                if b < k {
                    let (a, z) = (edges[b], edges[b + 1]);
                    ch0[a..z].copy_from_slice(&m[a..z]);
                    ch1[a..z].copy_from_slice(&s[a..z]);
                }
            }
            (ch0, ch1)
        }
    }
}

fn mix_short_bands(
    l: &[Vec<f64>],
    r: &[Vec<f64>],
    m: &[Vec<f64>],
    s: &[Vec<f64>],
    edges: &[usize],
    ms_start_band: Option<u8>,
) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    match ms_start_band {
        None => (l.to_vec(), r.to_vec()),
        Some(k) => {
            let k = k as usize;
            let mut ch0 = l.to_vec();
            let mut ch1 = r.to_vec();
            for b in 0..edges.len() - 1 {
                if b < k {
                    let (a, z) = (edges[b], edges[b + 1]);
                    for w in 0..ch0.len() {
                        ch0[w][a..z].copy_from_slice(&m[w][a..z]);
                        ch1[w][a..z].copy_from_slice(&s[w][a..z]);
                    }
                }
            }
            (ch0, ch1)
        }
    }
}

fn short_ms(l: &[Vec<f64>], r: &[Vec<f64>]) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let m = l
        .iter()
        .zip(r)
        .map(|(a, b)| {
            a.iter()
                .zip(b)
                .map(|(&x, &y)| (x + y) * FRAC_1_SQRT_2)
                .collect()
        })
        .collect();
    let s = l
        .iter()
        .zip(r)
        .map(|(a, b)| {
            a.iter()
                .zip(b)
                .map(|(&x, &y)| (x - y) * FRAC_1_SQRT_2)
                .collect()
        })
        .collect();
    (m, s)
}

fn choose_stereo_long_payload(
    l: &[f64],
    r: &[f64],
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    psy: &StereoPsy,
    stereo_ms: bool,
    sample_rate: u32,
    pns_enabled: bool,
    intensity_enabled: bool,
    tilt: i32,
    smoothing: ShapeSmoothing,
    per_band: bool,
    tns: [Option<crate::tns::Tns>; 2],
    pvq: bool,
) -> Vec<u8> {
    let m: Vec<f64> = l
        .iter()
        .zip(r)
        .map(|(&a, &b)| (a + b) * FRAC_1_SQRT_2)
        .collect();
    let s: Vec<f64> = l
        .iter()
        .zip(r)
        .map(|(&a, &b)| (a - b) * FRAC_1_SQRT_2)
        .collect();
    let bands = widths.len();
    let modes: Vec<Option<u8>> = if stereo_ms {
        vec![None, Some(bands as u8)]
    } else {
        vec![None]
    };
    struct BestMode {
        offset: i32,
        index: usize,
        len: usize,
        shape: [Vec<i32>; 2],
        center: [i32; 2],
    }
    let mut best: Option<BestMode> = None;
    for (mode_index, &ms_start_band) in modes.iter().enumerate() {
        let (ch0, ch1) = mix_bands(l, r, &m, &s, edges, ms_start_band);
        let (psy0, psy1) = if ms_start_band.is_some() {
            (&psy.ms.0, &psy.ms.1)
        } else {
            (&psy.lr.0, &psy.lr.1)
        };
        let (pns0, pns1) = if pns_enabled {
            (
                pns_candidates(&ch0, psy0, edges, sample_rate, 3_000.0),
                pns_candidates(&ch1, psy1, edges, sample_rate, 3_000.0),
            )
        } else {
            (vec![false; widths.len()], vec![false; widths.len()])
        };
        let pns_start = [first_candidate(&pns0), first_candidate(&pns1)]
            .into_iter()
            .flatten()
            .min();
        let (int_start, int_scales) = if intensity_enabled {
            intensity_plan(&ch0, &ch1, psy1, edges, sample_rate, 3_000.0)
        } else {
            (None, vec![None; widths.len()])
        };
        let allocation = allocate_stereo(
            BandSource::Long { spectrum: &ch0 },
            BandSource::Long { spectrum: &ch1 },
            psy0,
            psy1,
            edges,
            widths,
            capacity,
            false,
            true,
            None,
            None,
            tilt,
            smoothing,
            per_band,
            |gains, sf0, sf1| {
                profile::timed(&profile::ENCODE_NS, || {
                    encode_stereo_long_frame_mode(
                        &build_stereo_frame(
                            &ch0,
                            &ch1,
                            ms_start_band,
                            [&pns0, &pns1],
                            [&psy0.threshold, &psy1.threshold],
                            pns_start,
                            int_start,
                            Some(&int_scales),
                            tns,
                            gains,
                            [sf0, sf1],
                            edges,
                            widths,
                        ),
                        widths,
                        pvq,
                    )
                })
            },
        );
        if allocation.payload.len() > capacity {
            continue;
        }
        let better = match &best {
            None => true,
            Some(best) => {
                allocation.offset < best.offset
                    || (allocation.offset == best.offset && allocation.payload.len() < best.len)
            }
        };
        if better {
            best = Some(BestMode {
                offset: allocation.offset,
                index: mode_index,
                len: allocation.payload.len(),
                shape: allocation.shape,
                center: allocation.center,
            });
        }
    }
    let chosen = best;
    let (mode_index, hint) = match &chosen {
        Some(best) => (best.index, Some(best.offset)),
        None => (0, None),
    };
    let shape_hint = chosen.as_ref().map(|best| {
        (
            best.shape[0].as_slice(),
            best.center[0],
            best.shape[1].as_slice(),
            best.center[1],
        )
    });
    match mode_index {
        0 => profile::bump(&profile::MODE0),
        1 => profile::bump(&profile::MODE1),
        _ => profile::bump(&profile::MODE2),
    }
    let ms_start_band = modes[mode_index];
    let (ch0, ch1) = mix_bands(l, r, &m, &s, edges, ms_start_band);
    let (psy0, psy1) = if ms_start_band.is_some() {
        (&psy.ms.0, &psy.ms.1)
    } else {
        (&psy.lr.0, &psy.lr.1)
    };
    let (pns0, pns1) = if pns_enabled {
        (
            pns_candidates(&ch0, psy0, edges, sample_rate, 3_000.0),
            pns_candidates(&ch1, psy1, edges, sample_rate, 3_000.0),
        )
    } else {
        (vec![false; widths.len()], vec![false; widths.len()])
    };
    let pns_start = [first_candidate(&pns0), first_candidate(&pns1)]
        .into_iter()
        .flatten()
        .min();
    let (int_start, int_scales) = if intensity_enabled {
        intensity_plan(&ch0, &ch1, psy1, edges, sample_rate, 3_000.0)
    } else {
        (None, vec![None; widths.len()])
    };
    allocate_stereo(
        BandSource::Long { spectrum: &ch0 },
        BandSource::Long { spectrum: &ch1 },
        psy0,
        psy1,
        edges,
        widths,
        capacity,
        true,
        false,
        hint,
        shape_hint,
        tilt,
        smoothing,
        per_band,
        |gains, sf0, sf1| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_stereo_long_frame_mode(
                    &build_stereo_frame(
                        &ch0,
                        &ch1,
                        ms_start_band,
                        [&pns0, &pns1],
                        [&psy0.threshold, &psy1.threshold],
                        pns_start,
                        int_start,
                        Some(&int_scales),
                        tns,
                        gains,
                        [sf0, sf1],
                        edges,
                        widths,
                    ),
                    widths,
                    pvq,
                )
            })
        },
    )
    .payload
}

fn choose_mono_long_payload_light(
    spectrum: &[f64],
    psy: &PsyFrame,
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    tilt: i32,
    smoothing: ShapeSmoothing,
    tns: Option<crate::tns::Tns>,
) -> Vec<u8> {
    let no_pns = vec![false; widths.len()];
    allocate_mono(
        BandSource::Long { spectrum },
        psy,
        edges,
        widths,
        capacity,
        false,
        tilt,
        smoothing,
        |gain, sf| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_mono_long_frame_light(
                    &build_mono_frame(spectrum, edges, widths, &no_pns, &[], None, tns, gain, sf),
                    widths,
                )
            })
        },
    )
    .payload
}

fn choose_stereo_long_payload_light(
    l: &[f64],
    r: &[f64],
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    psy: &StereoPsy,
    stereo_ms: bool,
    tilt: i32,
    smoothing: ShapeSmoothing,
    tns: [Option<crate::tns::Tns>; 2],
) -> Vec<u8> {
    let m: Vec<f64> = l
        .iter()
        .zip(r)
        .map(|(&a, &b)| (a + b) * FRAC_1_SQRT_2)
        .collect();
    let s: Vec<f64> = l
        .iter()
        .zip(r)
        .map(|(&a, &b)| (a - b) * FRAC_1_SQRT_2)
        .collect();
    let bands = widths.len();
    let modes: Vec<Option<u8>> = if stereo_ms {
        vec![None, Some(bands as u8)]
    } else {
        vec![None]
    };
    let no_pns_bands = vec![false; bands];
    let mut best: Option<(i32, usize, Vec<u8>)> = None;
    let mut fallback = Vec::new();
    for (mode_index, &ms_start_band) in modes.iter().enumerate() {
        let (ch0, ch1) = mix_bands(l, r, &m, &s, edges, ms_start_band);
        let (psy0, psy1) = if ms_start_band.is_some() {
            (&psy.ms.0, &psy.ms.1)
        } else {
            (&psy.lr.0, &psy.lr.1)
        };
        let allocation = allocate_stereo(
            BandSource::Long { spectrum: &ch0 },
            BandSource::Long { spectrum: &ch1 },
            psy0,
            psy1,
            edges,
            widths,
            capacity,
            false,
            false,
            None,
            None,
            tilt,
            smoothing,
            false,
            |gains, sf0, sf1| {
                profile::timed(&profile::ENCODE_NS, || {
                    encode_stereo_long_frame_light(
                        &build_stereo_frame(
                            &ch0,
                            &ch1,
                            ms_start_band,
                            [&no_pns_bands, &no_pns_bands],
                            [&[], &[]],
                            None,
                            None,
                            None,
                            tns,
                            gains,
                            [sf0, sf1],
                            edges,
                            widths,
                        ),
                        widths,
                    )
                })
            },
        );
        fallback = allocation.payload.clone();
        if allocation.payload.len() > capacity {
            continue;
        }
        let better = match &best {
            None => true,
            Some((offset, len, _)) => {
                allocation.offset < *offset
                    || (allocation.offset == *offset && allocation.payload.len() < *len)
            }
        };
        if better {
            match mode_index {
                0 => profile::bump(&profile::MODE0),
                _ => profile::bump(&profile::MODE1),
            }
            best = Some((
                allocation.offset,
                allocation.payload.len(),
                allocation.payload,
            ));
        }
    }
    best.map(|(_, _, payload)| payload).unwrap_or(fallback)
}

fn ps_viable(left: &[f64], right: &[f64]) -> bool {
    let mut el = 0.0f64;
    let mut er = 0.0f64;
    let mut cross = 0.0f64;
    for i in 0..FRAME_SAMPLES {
        el += left[i] * left[i];
        er += right[i] * right[i];
        cross += left[i] * right[i];
    }
    if el <= 1e-30 && er <= 1e-30 {
        return true;
    }
    let total = el + er;
    let mid_energy = 0.5 * (total + 2.0 * cross);
    mid_energy >= 0.15 * total && cross >= -0.1 * (el * er).max(1e-30).sqrt()
}

fn build_ps_frame(
    mid: &[f64],
    side_low: &[f64],
    edges: &[usize],
    widths: &[usize],
    crossover: usize,
    cues: &[ps::PsCue],
    tns: [Option<crate::tns::Tns>; 2],
    gains: [u8; 2],
    scalefactors: [&[i32]; 2],
) -> PsLongFrame {
    let no_pns = vec![false; widths.len()];
    let channels = build_stereo_channels(
        mid,
        side_low,
        edges,
        widths,
        [&no_pns, &no_pns],
        [&[], &[]],
        None,
        None,
        None,
        gains,
        scalefactors,
    );
    PsLongFrame {
        global_gain: gains,
        crossover_band: crossover as u8,
        cues: cues.to_vec(),
        tns,
        channels,
    }
}

fn choose_ps_long_payload(
    left: &[f64],
    right: &[f64],
    edges: &[usize],
    widths: &[usize],
    capacity: usize,
    psy: &StereoPsy,
    sample_rate: u32,
    tilt: i32,
    smoothing: ShapeSmoothing,
    per_band: bool,
    tns_enabled: bool,
) -> Option<Vec<u8>> {
    if !ps_viable(left, right) {
        return None;
    }
    let crossover = ps::crossover_band(edges, sample_rate);
    if crossover >= widths.len() {
        return None;
    }
    let cues = ps::analyze(left, right, edges, crossover);
    let mid: Vec<f64> = left
        .iter()
        .zip(right)
        .map(|(&l, &r)| (l + r) * FRAC_1_SQRT_2)
        .collect();
    let side_full: Vec<f64> = left
        .iter()
        .zip(right)
        .map(|(&l, &r)| (l - r) * FRAC_1_SQRT_2)
        .collect();
    let split_bin = edges[crossover];
    let mut side_low = side_full.clone();
    side_low[split_bin..].fill(0.0);

    let mut mid_coded = mid.clone();
    let mut tns = [None; 2];
    if tns_enabled {
        tns[0] = crate::tns::analyze(&mut mid_coded, edges);
        tns[1] = crate::tns::analyze(&mut side_low, edges);
    }
    let (psy_mid, psy_side) = (&psy.ms.0, &psy.ms.1);
    let allocation = allocate_stereo(
        BandSource::Long {
            spectrum: &mid_coded,
        },
        BandSource::Long {
            spectrum: &side_low,
        },
        psy_mid,
        psy_side,
        edges,
        widths,
        capacity,
        true,
        false,
        None,
        None,
        tilt,
        smoothing,
        per_band,
        |gains, sf0, sf1| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_ps_long_frame(
                    &build_ps_frame(
                        &mid_coded,
                        &side_low,
                        edges,
                        widths,
                        crossover,
                        &cues,
                        tns,
                        gains,
                        [sf0, sf1],
                    ),
                    widths,
                )
            })
        },
    );
    (allocation.payload.len() <= capacity).then_some(allocation.payload)
}

fn choose_stereo_short_payload(
    l_short: &[Vec<f64>],
    r_short: &[Vec<f64>],
    short_edges: &[usize],
    short_widths: &[usize],
    capacity: usize,
    psy: &StereoPsy,
    stereo_ms: bool,
    tilt: i32,
    smoothing: ShapeSmoothing,
    per_band: bool,
    pvq: bool,
) -> Vec<u8> {
    let (m_short, s_short) = short_ms(l_short, r_short);
    let bands = short_widths.len();
    let modes: Vec<Option<u8>> = if stereo_ms {
        vec![None, Some(bands as u8)]
    } else {
        vec![None]
    };
    struct BestMode {
        offset: i32,
        index: usize,
        len: usize,
        shape: [Vec<i32>; 2],
        center: [i32; 2],
    }
    let mut best: Option<BestMode> = None;
    for (mode_index, &ms_start_band) in modes.iter().enumerate() {
        let (ch0, ch1) = mix_short_bands(
            l_short,
            r_short,
            &m_short,
            &s_short,
            short_edges,
            ms_start_band,
        );
        let (psy0, psy1) = if ms_start_band.is_some() {
            (&psy.ms.0, &psy.ms.1)
        } else {
            (&psy.lr.0, &psy.lr.1)
        };
        let allocation = allocate_stereo(
            BandSource::Short { spectra: &ch0 },
            BandSource::Short { spectra: &ch1 },
            psy0,
            psy1,
            short_edges,
            short_widths,
            capacity,
            false,
            true,
            None,
            None,
            tilt,
            smoothing,
            per_band,
            |gains, sf0, sf1| {
                profile::timed(&profile::ENCODE_NS, || {
                    encode_stereo_short_frame_mode(
                        &build_stereo_short_frame(
                            &ch0,
                            &ch1,
                            ms_start_band,
                            gains,
                            [sf0, sf1],
                            short_edges,
                            short_widths,
                        ),
                        short_widths,
                        pvq,
                    )
                })
            },
        );
        if allocation.payload.len() > capacity {
            continue;
        }
        let better = match &best {
            None => true,
            Some(best) => {
                allocation.offset < best.offset
                    || (allocation.offset == best.offset && allocation.payload.len() < best.len)
            }
        };
        if better {
            best = Some(BestMode {
                offset: allocation.offset,
                index: mode_index,
                len: allocation.payload.len(),
                shape: allocation.shape,
                center: allocation.center,
            });
        }
    }
    let chosen = best;
    let (mode_index, hint) = match &chosen {
        Some(best) => (best.index, Some(best.offset)),
        None => (0, None),
    };
    let shape_hint = chosen.as_ref().map(|best| {
        (
            best.shape[0].as_slice(),
            best.center[0],
            best.shape[1].as_slice(),
            best.center[1],
        )
    });
    match mode_index {
        0 => profile::bump(&profile::MODE0),
        1 => profile::bump(&profile::MODE1),
        _ => profile::bump(&profile::MODE2),
    }
    let ms_start_band = modes[mode_index];
    let (ch0, ch1) = mix_short_bands(
        l_short,
        r_short,
        &m_short,
        &s_short,
        short_edges,
        ms_start_band,
    );
    let (psy0, psy1) = if ms_start_band.is_some() {
        (&psy.ms.0, &psy.ms.1)
    } else {
        (&psy.lr.0, &psy.lr.1)
    };
    allocate_stereo(
        BandSource::Short { spectra: &ch0 },
        BandSource::Short { spectra: &ch1 },
        psy0,
        psy1,
        short_edges,
        short_widths,
        capacity,
        true,
        false,
        hint,
        shape_hint,
        tilt,
        smoothing,
        per_band,
        |gains, sf0, sf1| {
            profile::timed(&profile::ENCODE_NS, || {
                encode_stereo_short_frame_mode(
                    &build_stereo_short_frame(
                        &ch0,
                        &ch1,
                        ms_start_band,
                        gains,
                        [sf0, sf1],
                        short_edges,
                        short_widths,
                    ),
                    short_widths,
                    pvq,
                )
            })
        },
    )
    .payload
}

#[derive(Clone, Copy)]
struct HoleFill {
    alpha: f64,
    cutoff_band: usize,
    max_run: usize,
    delta_cap: f64,
}

fn hole_fill_config() -> Option<HoleFill> {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<Option<HoleFill>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let text = std::env::var_os("TAA_HOLE_FILL")?;
        let text = text.to_string_lossy();
        let mut parts = text.split(',');
        let alpha = parts.next()?.parse::<f64>().ok()?;
        if alpha <= 0.0 {
            return None;
        }
        let cutoff_band = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(24usize);
        let max_run = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(8usize);
        let delta_cap = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.25f64);
        Some(HoleFill {
            alpha,
            cutoff_band,
            max_run,
            delta_cap,
        })
    })
}

fn spread_override() -> Option<Option<Spread>> {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<Option<Option<Spread>>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let text = std::env::var_os("TAA_SPREAD")?;
        let text = text.to_string_lossy();
        let text = text.trim();
        if text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("none") {
            return Some(None);
        }
        Some(Spread::parse(text))
    })
}

fn spread_config(bitrate: u32) -> Option<Spread> {
    match spread_override() {
        Some(config) => config,
        None => spread::default_for_bitrate(bitrate),
    }
}

fn fold_override() -> Option<Option<Fold>> {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<Option<Option<Fold>>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let text = std::env::var_os("TAA_FOLD")?;
        let text = text.to_string_lossy();
        let text = text.trim();
        if text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("none") {
            return Some(None);
        }
        Some(Fold::parse(text))
    })
}

fn fold_config(bitrate: u32) -> Option<Fold> {
    match fold_override() {
        Some(config) => config,
        None => fold::default_for_bitrate(bitrate),
    }
}

fn anti_collapse_override() -> Option<Option<AntiCollapse>> {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<Option<Option<AntiCollapse>>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let text = std::env::var_os("TAA_ANTI_COLLAPSE")?;
        let text = text.to_string_lossy();
        let text = text.trim();
        if text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("none") {
            return Some(None);
        }
        Some(AntiCollapse::parse(text))
    })
}

fn anti_collapse_config(bitrate: u32) -> Option<AntiCollapse> {
    match anti_collapse_override() {
        Some(config) => config,
        None => anticollapse::default_for_bitrate(bitrate),
    }
}

fn env_disabled(name: &str) -> bool {
    match std::env::var_os(name) {
        Some(text) => {
            let text = text.to_string_lossy();
            let text = text.trim();
            text.eq_ignore_ascii_case("off")
                || text.eq_ignore_ascii_case("none")
                || text == "0"
                || text.eq_ignore_ascii_case("false")
        }
        None => false,
    }
}

/// Gates for the experimental short-frame extension of folding/spreading.
/// Defaults to enabled; `TAA_SHORT_POST=off` disables both and the
/// component-specific variables allow A/B measurement.
fn short_post_enabled(bitrate: u32) -> bool {
    match std::env::var_os("TAA_SHORT_POST") {
        Some(text) => {
            let text = text.to_string_lossy();
            let text = text.trim();
            text.eq_ignore_ascii_case("on")
                || text == "1"
                || text.eq_ignore_ascii_case("true")
                || text.eq_ignore_ascii_case("yes")
        }
        None => matches!(bitrate, 64_000 | 96_000),
    }
}

fn short_fold_enabled(bitrate: u32) -> bool {
    short_post_enabled(bitrate) && !env_disabled("TAA_SHORT_FOLD")
}

fn short_spread_enabled(bitrate: u32) -> bool {
    short_post_enabled(bitrate) && !env_disabled("TAA_SHORT_SPREAD")
}

#[inline]
fn xorshift(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

/// Fill only the zero runs between two non-zero coefficients. The level is a
/// fraction of the weaker neighbour, capped by a fraction of the quantizer
/// step, so the added noise stays below the local signal and the quantization
/// noise.
fn fill_holes(spectrum: &mut [f64], coefficients: &[i32], delta: f64, seed: u32, config: HoleFill) {
    let mut previous: Option<usize> = None;
    let mut state = seed;
    for i in 0..coefficients.len() {
        if coefficients[i] == 0 {
            continue;
        }
        if let Some(prev) = previous {
            let run = i - prev - 1;
            if run > 0 && run <= config.max_run {
                let left = spectrum[prev].abs();
                let right = spectrum[i].abs();
                let level = (left.min(right) * config.alpha).min(delta * config.delta_cap);
                if level > 0.0 {
                    let amplitude = 3.0f64.sqrt() * level;
                    for slot in &mut spectrum[prev + 1..i] {
                        let unit = (xorshift(&mut state) >> 8) as f64 / f64::from(1u32 << 24);
                        *slot = (unit * 2.0 - 1.0) * amplitude;
                    }
                }
            }
        }
        previous = Some(i);
    }
}

fn pns_seed(frame_index: usize, channel: usize, band: usize) -> u32 {
    let seed = (frame_index as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add((channel as u32).wrapping_mul(0x85EB_CA6B))
        .wrapping_add((band as u32).wrapping_mul(0xC2B2_AE35));
    seed | 1
}

fn pns_fill(band: &mut [f64], energy: f64, seed: u32) {
    let width = band.len();
    if width == 0 || energy <= 0.0 {
        return;
    }
    let mut state = seed;
    let amplitude = (3.0 * energy / width as f64).sqrt();
    for slot in band {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let unit = (state >> 8) as f64 / f64::from(1u32 << 24);
        *slot = (unit * 2.0 - 1.0) * amplitude;
    }
}

fn dequantize_mono(
    frame: &MonoLongFrame,
    edges: &[usize],
    widths: &[usize],
    frame_index: usize,
    sample_rate: u32,
    bitrate: u32,
) -> Vec<f64> {
    let mut spectrum = vec![0.0f64; FRAME_SAMPLES];
    for b in 0..widths.len() {
        if let Some(pe) = frame.pns[b] {
            let delta = step(frame.global_gain, frame.scalefactors[b]);
            let energy = delta * delta * 2f64.powf(f64::from(pe) / 4.0);
            pns_fill(
                &mut spectrum[edges[b]..edges[b + 1]],
                energy,
                pns_seed(frame_index, 0, b),
            );
        } else if frame.band_active[b] {
            let delta = step(frame.global_gain, frame.scalefactors[b]);
            for (k, &q) in frame.coefficients[b].iter().enumerate() {
                spectrum[edges[b] + k] = dequantize(q, delta);
            }
            if let Some(config) = hole_fill_config() {
                if b >= config.cutoff_band {
                    fill_holes(
                        &mut spectrum[edges[b]..edges[b + 1]],
                        &frame.coefficients[b],
                        delta,
                        pns_seed(frame_index, 0, b),
                        config,
                    );
                }
            }
        }
    }
    if let Some(config) = fold_config(bitrate) {
        fold::fold_spectrum(
            &mut spectrum,
            edges,
            &frame.band_active,
            &frame.pns,
            frame.global_gain,
            &frame.scalefactors,
            sample_rate,
            pns_seed(frame_index, 0, 0),
            config,
        );
    }
    if let Some(config) = spread_config(bitrate) {
        spread::spread_spectrum_with_q(
            &mut spectrum,
            &frame.coefficients,
            edges,
            sample_rate,
            config,
        );
    }
    if let Some(tns) = &frame.tns {
        crate::tns::apply_synthesis(&mut spectrum, edges, tns);
    }
    spectrum
}

fn dequantize_stereo(
    frame: &StereoLongFrame,
    edges: &[usize],
    widths: &[usize],
    frame_index: usize,
    sample_rate: u32,
    bitrate: u32,
) -> (Vec<f64>, Vec<f64>) {
    let mut specs = [vec![0.0f64; FRAME_SAMPLES], vec![0.0f64; FRAME_SAMPLES]];
    for ch in 0..2 {
        for b in 0..widths.len() {
            if let Some(pe) = frame.channels[ch].pns[b] {
                let delta = step(frame.global_gain[ch], frame.channels[ch].scalefactors[b]);
                let energy = delta * delta * 2f64.powf(f64::from(pe) / 4.0);
                pns_fill(
                    &mut specs[ch][edges[b]..edges[b + 1]],
                    energy,
                    pns_seed(frame_index, ch, b),
                );
            } else if frame.channels[ch].band_active[b] {
                let delta = step(frame.global_gain[ch], frame.channels[ch].scalefactors[b]);
                for (k, &q) in frame.channels[ch].coefficients[b].iter().enumerate() {
                    specs[ch][edges[b] + k] = dequantize(q, delta);
                }
                if let Some(config) = hole_fill_config() {
                    if b >= config.cutoff_band {
                        fill_holes(
                            &mut specs[ch][edges[b]..edges[b + 1]],
                            &frame.channels[ch].coefficients[b],
                            delta,
                            pns_seed(frame_index, ch, b),
                            config,
                        );
                    }
                }
            }
        }
    }
    if let Some(config) = fold_config(bitrate) {
        for ch in 0..2 {
            fold::fold_spectrum(
                &mut specs[ch],
                edges,
                &frame.channels[ch].band_active,
                &frame.channels[ch].pns,
                frame.global_gain[ch],
                &frame.channels[ch].scalefactors,
                sample_rate,
                pns_seed(frame_index, ch, 0),
                config,
            );
        }
    }
    if let Some(config) = spread_config(bitrate) {
        for ch in 0..2 {
            spread::spread_spectrum_with_q(
                &mut specs[ch],
                &frame.channels[ch].coefficients,
                edges,
                sample_rate,
                config,
            );
        }
    }
    for b in 0..widths.len() {
        if let Some(is) = frame.channels[1].intensity[b] {
            let scale = f64::from(is) / 4.0;
            for i in edges[b]..edges[b + 1] {
                specs[1][i] = specs[0][i] * scale;
            }
        }
    }
    let mut left = vec![0.0f64; FRAME_SAMPLES];
    let mut right = vec![0.0f64; FRAME_SAMPLES];
    match frame.ms_start_band {
        None => {
            left.copy_from_slice(&specs[0]);
            right.copy_from_slice(&specs[1]);
        }
        Some(k) => {
            for b in 0..widths.len() {
                if (b as u8) < k {
                    for i in edges[b]..edges[b + 1] {
                        left[i] = (specs[0][i] + specs[1][i]) * FRAC_1_SQRT_2;
                        right[i] = (specs[0][i] - specs[1][i]) * FRAC_1_SQRT_2;
                    }
                } else {
                    let (a, z) = (edges[b], edges[b + 1]);
                    left[a..z].copy_from_slice(&specs[0][a..z]);
                    right[a..z].copy_from_slice(&specs[1][a..z]);
                }
            }
        }
    }
    if let Some(tns) = &frame.tns[0] {
        crate::tns::apply_synthesis(&mut left, edges, tns);
    }
    if let Some(tns) = &frame.tns[1] {
        crate::tns::apply_synthesis(&mut right, edges, tns);
    }
    (left, right)
}

fn dequantize_ps_long(
    frame: &PsLongFrame,
    edges: &[usize],
    widths: &[usize],
) -> (Vec<f64>, Vec<f64>) {
    let mut spectra = [vec![0.0f64; FRAME_SAMPLES], vec![0.0f64; FRAME_SAMPLES]];
    for ch in 0..2 {
        for b in 0..widths.len() {
            if frame.channels[ch].band_active[b] {
                let delta = step(frame.global_gain[ch], frame.channels[ch].scalefactors[b]);
                for (k, &q) in frame.channels[ch].coefficients[b].iter().enumerate() {
                    spectra[ch][edges[b] + k] = dequantize(q, delta);
                }
            }
        }
        if let Some(tns) = &frame.tns[ch] {
            crate::tns::apply_synthesis(&mut spectra[ch], edges, tns);
        }
    }
    let crossover = usize::from(frame.crossover_band).min(widths.len());
    let mut left = vec![0.0f64; FRAME_SAMPLES];
    let mut right = vec![0.0f64; FRAME_SAMPLES];
    for b in 0..crossover {
        let (a, z) = (edges[b], edges[b + 1]);
        for i in a..z {
            left[i] = (spectra[0][i] + spectra[1][i]) * FRAC_1_SQRT_2;
            right[i] = (spectra[0][i] - spectra[1][i]) * FRAC_1_SQRT_2;
        }
    }
    ps::synthesize(
        &spectra[0],
        edges,
        crossover,
        &frame.cues,
        &mut left,
        &mut right,
    );
    (left, right)
}

fn dequantize_mono_light(frame: &MonoLongFrame, edges: &[usize], widths: &[usize]) -> Vec<f64> {
    let mut spectrum = vec![0.0f64; FRAME_SAMPLES];
    for b in 0..widths.len() {
        if frame.band_active[b] {
            let delta = step(frame.global_gain, frame.scalefactors[b]);
            for (k, &q) in frame.coefficients[b].iter().enumerate() {
                spectrum[edges[b] + k] = dequantize(q, delta);
            }
        }
    }
    if let Some(tns) = &frame.tns {
        crate::tns::apply_synthesis(&mut spectrum, edges, tns);
    }
    spectrum
}

fn dequantize_stereo_light(
    frame: &StereoLongFrame,
    edges: &[usize],
    widths: &[usize],
) -> (Vec<f64>, Vec<f64>) {
    let mut specs = [vec![0.0f64; FRAME_SAMPLES], vec![0.0f64; FRAME_SAMPLES]];
    for ch in 0..2 {
        for b in 0..widths.len() {
            if frame.channels[ch].band_active[b] {
                let delta = step(frame.global_gain[ch], frame.channels[ch].scalefactors[b]);
                for (k, &q) in frame.channels[ch].coefficients[b].iter().enumerate() {
                    specs[ch][edges[b] + k] = dequantize(q, delta);
                }
            }
        }
    }
    let mut left = vec![0.0f64; FRAME_SAMPLES];
    let mut right = vec![0.0f64; FRAME_SAMPLES];
    match frame.ms_start_band {
        None => {
            left.copy_from_slice(&specs[0]);
            right.copy_from_slice(&specs[1]);
        }
        Some(k) => {
            for b in 0..widths.len() {
                if (b as u8) < k {
                    for i in edges[b]..edges[b + 1] {
                        left[i] = (specs[0][i] + specs[1][i]) * FRAC_1_SQRT_2;
                        right[i] = (specs[0][i] - specs[1][i]) * FRAC_1_SQRT_2;
                    }
                } else {
                    let (a, z) = (edges[b], edges[b + 1]);
                    left[a..z].copy_from_slice(&specs[0][a..z]);
                    right[a..z].copy_from_slice(&specs[1][a..z]);
                }
            }
        }
    }
    if let Some(tns) = &frame.tns[0] {
        crate::tns::apply_synthesis(&mut left, edges, tns);
    }
    if let Some(tns) = &frame.tns[1] {
        crate::tns::apply_synthesis(&mut right, edges, tns);
    }
    (left, right)
}

fn dequantize_mono_short(
    frame: &MonoShortFrame,
    edges: &[usize],
    widths: &[usize],
    sample_rate: u32,
    bitrate: u32,
    frame_index: usize,
) -> Vec<Vec<f64>> {
    let n = edges[widths.len()];
    let mut spectra: Vec<Vec<f64>> = frame
        .windows
        .iter()
        .map(|window| {
            let mut spectrum = vec![0.0f64; n];
            for b in 0..widths.len() {
                if window.band_active[b] {
                    let delta = step(frame.global_gain, frame.scalefactors[b]);
                    for (k, &q) in window.coefficients[b].iter().enumerate() {
                        spectrum[edges[b] + k] = dequantize(q, delta);
                    }
                }
            }
            spectrum
        })
        .collect();
    if let Some(config) = anti_collapse_config(bitrate) {
        anticollapse::anti_collapse(
            &mut spectra,
            &frame.windows,
            &frame.scalefactors,
            frame.global_gain,
            edges,
            sample_rate,
            pns_seed(frame_index, 0, 0),
            config,
        );
    }
    if short_post_enabled(bitrate) {
        let bands = widths.len();
        let mut any_active = vec![false; bands];
        for window in &frame.windows {
            for (b, &active) in window.band_active.iter().enumerate() {
                any_active[b] |= active;
            }
        }
        let no_pns = vec![None; bands];
        if short_fold_enabled(bitrate) {
            if let Some(config) = fold_config(bitrate) {
                for (w, _) in frame.windows.iter().enumerate() {
                    fold::fold_spectrum(
                        &mut spectra[w],
                        edges,
                        &any_active,
                        &no_pns,
                        frame.global_gain,
                        &frame.scalefactors,
                        sample_rate,
                        pns_seed(frame_index, 0, w),
                        config,
                    );
                }
            }
        }
        if short_spread_enabled(bitrate) {
            if let Some(config) = spread_config(bitrate) {
                for (w, window) in frame.windows.iter().enumerate() {
                    spread::spread_spectrum_with_q(
                        &mut spectra[w],
                        &window.coefficients,
                        edges,
                        sample_rate,
                        config,
                    );
                }
            }
        }
    }
    spectra
}

fn dequantize_stereo_short(
    frame: &StereoShortFrame,
    edges: &[usize],
    widths: &[usize],
    sample_rate: u32,
    bitrate: u32,
    frame_index: usize,
) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let n = edges[widths.len()];
    let window_count = frame.channels[0].windows.len();
    let mut channel_specs: [Vec<Vec<f64>>; 2] = [
        Vec::with_capacity(window_count),
        Vec::with_capacity(window_count),
    ];
    for ch in 0..2 {
        for w in 0..window_count {
            let window = &frame.channels[ch].windows[w];
            let mut spectrum = vec![0.0f64; n];
            for b in 0..widths.len() {
                if window.band_active[b] {
                    let delta = step(frame.global_gain[ch], frame.channels[ch].scalefactors[b]);
                    for (k, &q) in window.coefficients[b].iter().enumerate() {
                        spectrum[edges[b] + k] = dequantize(q, delta);
                    }
                }
            }
            channel_specs[ch].push(spectrum);
        }
    }
    if let Some(config) = anti_collapse_config(bitrate) {
        for ch in 0..2 {
            anticollapse::anti_collapse(
                &mut channel_specs[ch],
                &frame.channels[ch].windows,
                &frame.channels[ch].scalefactors,
                frame.global_gain[ch],
                edges,
                sample_rate,
                pns_seed(frame_index, ch, 0),
                config,
            );
        }
    }
    if short_post_enabled(bitrate) {
        let bands = widths.len();
        let no_pns = vec![None; bands];
        for ch in 0..2 {
            let windows = &frame.channels[ch].windows;
            let mut any_active = vec![false; bands];
            for window in windows {
                for (b, &active) in window.band_active.iter().enumerate() {
                    any_active[b] |= active;
                }
            }
            if short_fold_enabled(bitrate) {
                if let Some(config) = fold_config(bitrate) {
                    for (w, _) in windows.iter().enumerate() {
                        fold::fold_spectrum(
                            &mut channel_specs[ch][w],
                            edges,
                            &any_active,
                            &no_pns,
                            frame.global_gain[ch],
                            &frame.channels[ch].scalefactors,
                            sample_rate,
                            pns_seed(frame_index, ch, w),
                            config,
                        );
                    }
                }
            }
            if short_spread_enabled(bitrate) {
                if let Some(config) = spread_config(bitrate) {
                    for (w, window) in windows.iter().enumerate() {
                        spread::spread_spectrum_with_q(
                            &mut channel_specs[ch][w],
                            &window.coefficients,
                            edges,
                            sample_rate,
                            config,
                        );
                    }
                }
            }
        }
    }
    let mut left = Vec::with_capacity(window_count);
    let mut right = Vec::with_capacity(window_count);
    for w in 0..window_count {
        let specs = [&channel_specs[0][w], &channel_specs[1][w]];
        let mut l = vec![0.0f64; n];
        let mut r = vec![0.0f64; n];
        match frame.ms_start_band {
            None => {
                l.copy_from_slice(specs[0]);
                r.copy_from_slice(specs[1]);
            }
            Some(k) => {
                for b in 0..widths.len() {
                    if (b as u8) < k {
                        for i in edges[b]..edges[b + 1] {
                            l[i] = (specs[0][i] + specs[1][i]) * FRAC_1_SQRT_2;
                            r[i] = (specs[0][i] - specs[1][i]) * FRAC_1_SQRT_2;
                        }
                    } else {
                        let (a, z) = (edges[b], edges[b + 1]);
                        l[a..z].copy_from_slice(&specs[0][a..z]);
                        r[a..z].copy_from_slice(&specs[1][a..z]);
                    }
                }
            }
        }
        left.push(l);
        right.push(r);
    }
    (left, right)
}

/// Encode a 16-bit mono or stereo WAV stream to a `.taa` stream.
/// Progress information for an in-flight encode.
#[derive(Debug, Clone, Copy)]
pub struct EncodeStatus {
    /// Total number of samples per channel declared in the stream header.
    pub total_samples: u64,
    /// Samples per channel represented by the frames written so far.
    pub samples_encoded: u64,
    /// Frames written so far.
    pub frames_encoded: u64,
    /// Total number of frames that will be written.
    pub total_frames: u64,
    /// Size of the stream header, in bytes.
    pub header_bytes: u64,
    /// Size of the frames written so far, in bytes (frame headers included).
    pub bitstream_bytes: u64,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u8,
    /// Target CBR bitrate in bit/s.
    pub bitrate: u32,
}

impl EncodeStatus {
    /// Total bytes written so far.
    pub fn bytes_written(&self) -> u64 {
        self.header_bytes + self.bitstream_bytes
    }

    /// Encoding progress in `0.0..=1.0`.
    pub fn progress(&self) -> f64 {
        if self.total_samples == 0 {
            1.0
        } else {
            (self.samples_encoded as f64 / self.total_samples as f64).clamp(0.0, 1.0)
        }
    }

    /// Encoding progress in percent.
    pub fn percent(&self) -> f64 {
        self.progress() * 100.0
    }

    /// Whether all declared samples have been encoded.
    pub fn is_complete(&self) -> bool {
        self.samples_encoded >= self.total_samples
    }

    /// Duration of the samples encoded so far, in seconds.
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples_encoded as f64 / f64::from(self.sample_rate)
        }
    }

    /// Average bitrate of the bytes written so far, in kbit/s.
    pub fn bitrate_kbps(&self) -> f64 {
        let seconds = self.duration_seconds();
        if seconds <= 0.0 {
            0.0
        } else {
            self.bytes_written() as f64 * 8.0 / seconds / 1000.0
        }
    }

    /// Ratio between the PCM encoded so far and the bytes written.
    pub fn compression_ratio(&self) -> f64 {
        let pcm = self
            .samples_encoded
            .saturating_mul(u64::from(self.channels))
            * 2;
        let written = self.bytes_written();
        if written == 0 {
            0.0
        } else {
            pcm as f64 / written as f64
        }
    }
}

/// Progress information for an in-flight decode.
#[derive(Debug, Clone, Copy)]
pub struct DecodeStatus {
    /// Total number of samples per channel announced by the stream.
    pub total_samples: u64,
    /// Signal samples per channel produced so far (priming discarded).
    pub samples_decoded: u64,
    /// Frames decoded so far.
    pub frames_decoded: u64,
    /// Total number of frames in the stream.
    pub total_frames: u64,
    /// Size of the stream header, in bytes.
    pub header_bytes: u64,
    /// Size of the frames read so far, in bytes (frame headers included).
    pub bitstream_bytes: u64,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u8,
    /// Stream bitrate in bit/s.
    pub bitrate: u32,
}

impl DecodeStatus {
    /// Total bytes read so far.
    pub fn bytes_read(&self) -> u64 {
        self.header_bytes + self.bitstream_bytes
    }

    /// Decoding progress in `0.0..=1.0`.
    pub fn progress(&self) -> f64 {
        if self.total_samples == 0 {
            1.0
        } else {
            (self.samples_decoded as f64 / self.total_samples as f64).clamp(0.0, 1.0)
        }
    }

    /// Decoding progress in percent.
    pub fn percent(&self) -> f64 {
        self.progress() * 100.0
    }

    /// Whether all announced samples have been decoded.
    pub fn is_complete(&self) -> bool {
        self.samples_decoded >= self.total_samples
    }

    /// Duration of the samples decoded so far, in seconds.
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples_decoded as f64 / f64::from(self.sample_rate)
        }
    }

    /// Average bitrate of the bytes read so far, in kbit/s.
    pub fn bitrate_kbps(&self) -> f64 {
        let seconds = self.duration_seconds();
        if seconds <= 0.0 {
            0.0
        } else {
            self.bytes_read() as f64 * 8.0 / seconds / 1000.0
        }
    }

    /// Ratio between the PCM decoded so far and the bytes read.
    pub fn compression_ratio(&self) -> f64 {
        let pcm = self
            .samples_decoded
            .saturating_mul(u64::from(self.channels))
            * 2;
        let read = self.bytes_read();
        if read == 0 {
            0.0
        } else {
            pcm as f64 / read as f64
        }
    }
}

/// Default spectral tilt per bitrate, tuned by listening.
const fn default_tilt(bitrate: u32) -> i32 {
    match bitrate {
        64_000 | 96_000 | 128_000 => 8,
        _ => 0,
    }
}

/// Default scalefactor-shape smoothing per bitrate, tuned by listening.
const fn default_smoothing(bitrate: u32) -> ShapeSmoothing {
    match bitrate {
        64_000 | 96_000 => ShapeSmoothing::Median7Round2,
        128_000 => ShapeSmoothing::Median7,
        _ => ShapeSmoothing::None,
    }
}

/// Tunable encoder settings.
///
/// The defaults are the recommended configuration: 128 kb/s CBR, transient
/// detection, L/R + full-band M/S stereo trials, intensity stereo, a spectral
/// tilt of 8 quarter-steps and median-7 scalefactor smoothing. PNS is
/// available but off by default.
///
/// ```rust
/// use taa::container::EncodeConfig;
///
/// let config = EncodeConfig::new(192_000)
///     .with_block_switching(false)
///     .with_stereo_ms(false);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeConfig {
    /// Target CBR bitrate in bit/s. One of 64, 96, 128, 192, 256 or 384 kb/s.
    pub bitrate: u32,
    /// Detect transients and encode short blocks around attacks.
    pub block_switching: bool,
    /// Also try M/S stereo (full band) in addition to L/R.
    pub stereo_ms: bool,
    /// Use perceptual noise substitution at low bitrates.
    pub pns: bool,
    /// Use intensity stereo at low bitrates.
    pub intensity_stereo: bool,
    /// Spectral tilt in quarter-step units: positive values coarsen the high
    /// bands and free bits for the low and mid bands.
    pub spectral_tilt: i32,
    /// Smoothing of the scalefactor shape before the offset search.
    pub shape_smoothing: ShapeSmoothing,
    /// Per-band donor/recipient reallocation after the global offset search.
    pub per_band: bool,
    /// Temporal noise shaping on long blocks.
    pub tns: bool,
    /// Hybrid PVQ coefficient coding (profile 1).
    pub pvq: bool,
    /// Bit reservoir across frames (profile 2, scalar coding).
    pub reservoir: bool,
    /// Lightweight profile 3: long blocks only, full-band M/S, scalar coding,
    /// optional TNS, no PNS/intensity/post-processing. Requires >= 128 kb/s.
    pub lightweight: bool,
    /// Parametric-stereo profile 4 (stereo, 64 kb/s only).
    pub parametric_stereo: bool,
    /// SBR profile 5 (64/96/128 kb/s, half-rate core + QMF SBR).
    pub sbr: bool,
}

impl Default for EncodeConfig {
    fn default() -> Self {
        Self {
            bitrate: 128_000,
            block_switching: true,
            stereo_ms: true,
            pns: false,
            intensity_stereo: true,
            spectral_tilt: 8,
            shape_smoothing: ShapeSmoothing::Median7,
            per_band: true,
            tns: true,
            pvq: false,
            reservoir: false,
            lightweight: false,
            parametric_stereo: false,
            sbr: false,
        }
    }
}

impl EncodeConfig {
    /// Build a configuration with the given bitrate and default tools.
    pub const fn new(bitrate: u32) -> Self {
        Self {
            bitrate,
            block_switching: true,
            stereo_ms: true,
            pns: false,
            intensity_stereo: true,
            spectral_tilt: default_tilt(bitrate),
            shape_smoothing: default_smoothing(bitrate),
            per_band: true,
            tns: true,
            pvq: false,
            reservoir: false,
            lightweight: false,
            parametric_stereo: false,
            sbr: false,
        }
    }

    /// Enable or disable transient detection and short blocks.
    pub const fn with_block_switching(mut self, enabled: bool) -> Self {
        self.block_switching = enabled;
        self
    }

    /// Enable or disable the M/S stereo trial.
    pub const fn with_stereo_ms(mut self, enabled: bool) -> Self {
        self.stereo_ms = enabled;
        self
    }

    /// Enable or disable perceptual noise substitution.
    pub const fn with_pns(mut self, enabled: bool) -> Self {
        self.pns = enabled;
        self
    }

    /// Enable or disable intensity stereo.
    pub const fn with_intensity_stereo(mut self, enabled: bool) -> Self {
        self.intensity_stereo = enabled;
        self
    }

    /// Set the spectral tilt in quarter-step units.
    pub const fn with_spectral_tilt(mut self, tilt: i32) -> Self {
        self.spectral_tilt = tilt;
        self
    }

    /// Set the scalefactor-shape smoothing.
    pub const fn with_shape_smoothing(mut self, smoothing: ShapeSmoothing) -> Self {
        self.shape_smoothing = smoothing;
        self
    }

    /// Enable or disable per-band reallocation.
    pub const fn with_per_band(mut self, enabled: bool) -> Self {
        self.per_band = enabled;
        self
    }

    /// Enable or disable temporal noise shaping.
    pub const fn with_tns(mut self, enabled: bool) -> Self {
        self.tns = enabled;
        self
    }

    /// Enable or disable hybrid PVQ coefficient coding.
    pub const fn with_pvq(mut self, enabled: bool) -> Self {
        self.pvq = enabled;
        self
    }

    /// Enable or disable the cross-frame bit reservoir (profile 2).
    pub const fn with_reservoir(mut self, enabled: bool) -> Self {
        self.reservoir = enabled;
        self
    }

    /// Enable or disable the lightweight profile 3.
    pub const fn with_lightweight(mut self, enabled: bool) -> Self {
        self.lightweight = enabled;
        self
    }

    /// Enable or disable the parametric-stereo profile 4.
    pub const fn with_parametric_stereo(mut self, enabled: bool) -> Self {
        self.parametric_stereo = enabled;
        self
    }

    /// Enable or disable the SBR profile 5.
    pub const fn with_sbr(mut self, enabled: bool) -> Self {
        self.sbr = enabled;
        self
    }

    fn validate(&self) -> Result<()> {
        br_index(self.bitrate)?;
        if self.reservoir && self.pvq {
            return Err(Error::InvalidConfig(
                "bit reservoir cannot be combined with PVQ-lite",
            ));
        }
        if self.lightweight {
            if self.bitrate < LIGHT_MIN_BITRATE {
                return Err(Error::InvalidConfig(
                    "lightweight profile requires 128 kb/s or higher",
                ));
            }
            if self.pvq || self.reservoir {
                return Err(Error::InvalidConfig(
                    "lightweight profile cannot be combined with PVQ or bit reservoir",
                ));
            }
        }
        if self.parametric_stereo {
            if self.bitrate != PS_BITRATE {
                return Err(Error::InvalidConfig(
                    "parametric-stereo profile requires 64 kb/s",
                ));
            }
            if self.pvq || self.reservoir || self.lightweight || self.sbr {
                return Err(Error::InvalidConfig(
                    "parametric-stereo profile cannot be combined with PVQ, bit reservoir, lightweight or SBR",
                ));
            }
        }
        if self.sbr {
            if !SBR_BITRATES.contains(&self.bitrate) {
                return Err(Error::InvalidConfig(
                    "SBR profile supports only 64, 96 and 128 kb/s",
                ));
            }
            if self.pvq || self.reservoir || self.lightweight || self.parametric_stereo {
                return Err(Error::InvalidConfig(
                    "SBR profile cannot be combined with PVQ, bit reservoir, lightweight or parametric stereo",
                ));
            }
        }
        Ok(())
    }
}

impl From<u32> for EncodeConfig {
    /// Treat a bare bitrate as `EncodeConfig::new(bitrate)`.
    fn from(bitrate: u32) -> Self {
        Self::new(bitrate)
    }
}

/// Input format for raw PCM encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    /// Sample rate in Hz. Only 44 100 and 48 000 are supported.
    pub sample_rate: u32,
    /// Number of channels: 1 (mono) or 2 (stereo, interleaved).
    pub channels: u8,
}

impl PcmFormat {
    /// Build a PCM format descriptor.
    pub const fn new(sample_rate: u32, channels: u8) -> Self {
        Self {
            sample_rate,
            channels,
        }
    }
}

/// Format and length of decoded raw PCM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmInfo {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u8,
    /// Number of samples per channel actually produced.
    pub samples_per_channel: u64,
}

impl PcmInfo {
    /// Total number of interleaved `i16` values produced.
    pub fn total_samples(&self) -> u64 {
        self.samples_per_channel
            .saturating_mul(u64::from(self.channels))
    }

    /// Duration of the decoded signal, in seconds.
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples_per_channel as f64 / f64::from(self.sample_rate)
        }
    }
}

/// Encode a 16-bit mono or stereo WAV stream to a `.taa` stream.
pub fn encode_wav<R: Read, W: Write>(
    reader: R,
    writer: W,
    config: impl Into<EncodeConfig>,
) -> Result<()> {
    encode_wav_with_progress(reader, writer, config, |_| {})
}

/// Encode a WAV stream and report progress after every frame.
pub fn encode_wav_with_progress<R: Read, W: Write, F>(
    reader: R,
    writer: W,
    config: impl Into<EncodeConfig>,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(&EncodeStatus),
{
    encode_wav_inner(reader, writer, config.into(), &mut on_progress)
}

/// Encode raw interleaved 16-bit PCM to a `.taa` stream.
///
/// `samples` is interleaved by channel (`L, R, L, R, ...`) and must contain a
/// whole number of frames. This is the entry point for players and encoders
/// that already hold decoded PCM and do not use WAV.
pub fn encode_pcm<W: Write>(
    samples: &[i16],
    format: PcmFormat,
    config: impl Into<EncodeConfig>,
    writer: W,
) -> Result<()> {
    encode_pcm_with_progress(samples, format, config, writer, |_| {})
}

/// Encode raw interleaved 16-bit PCM and report progress after every frame.
pub fn encode_pcm_with_progress<W: Write, F>(
    samples: &[i16],
    format: PcmFormat,
    config: impl Into<EncodeConfig>,
    writer: W,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(&EncodeStatus),
{
    encode_samples(samples, format, config.into(), writer, &mut on_progress)
}

fn encode_wav_inner<R: Read, W: Write>(
    reader: R,
    writer: W,
    config: EncodeConfig,
    on_progress: &mut dyn FnMut(&EncodeStatus),
) -> Result<()> {
    let (info, samples) = read_wav(reader)?;
    if info.bits_per_sample != 16 {
        return Err(Error::Unsupported("only 16-bit WAV input is supported"));
    }
    let format = PcmFormat {
        sample_rate: info.sample_rate,
        channels: info.channels as u8,
    };
    encode_samples(&samples, format, config, writer, on_progress)
}

fn encode_samples_sbr<W: Write>(
    samples: &[i16],
    format: PcmFormat,
    config: EncodeConfig,
    writer: W,
    on_progress: &mut dyn FnMut(&EncodeStatus),
) -> Result<()> {
    let bitrate = config.bitrate;
    let channels = usize::from(format.channels);
    let output_rate = format.sample_rate;
    let core_rate = output_rate / 2;
    let edges = band_edges(output_rate)?;
    let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let short_edges = short_band_edges(output_rate)?;
    let short_widths: Vec<usize> = short_edges.windows(2).map(|w| w[1] - w[0]).collect();
    let per_channel = samples.len() / channels;
    let core_samples: Vec<Vec<f64>> = (0..channels)
        .map(|ch| {
            let full: Vec<f64> = (0..per_channel)
                .map(|i| f64::from(samples[i * channels + ch]))
                .collect();
            sbr::downsample_2x(&full, 0.235)
        })
        .collect();
    let header = StreamHeader {
        sample_rate: output_rate,
        channels: channels as u8,
        bit_depth: 16,
        bitrate,
        total_samples: per_channel as u64,
        profile: PROFILE_SBR,
    };
    let mut writer = writer;
    write_stream_header(&mut writer, &header)?;

    let psy_config = PsyConfig::new_with_short(core_rate, edges, short_edges);
    let mut psy_state = PsyState::new(&psy_config);
    crate::entropy::range::stats::enable(false);
    profile::reset();
    let frames =
        ((SBR_TRIM_OFFSET + per_channel + 2 * FRAME_SAMPLES - 1) / (2 * FRAME_SAMPLES)).max(1);
    let mut padding = PaddingAccumulator::with_factor(bitrate, output_rate, 256);
    let total_samples = per_channel as u64;
    let total_frames = frames as u64;
    let header_bytes = STREAM_HEADER_BYTES;
    let mut bitstream_bytes = 0u64;
    on_progress(&EncodeStatus {
        total_samples,
        samples_encoded: 0,
        frames_encoded: 0,
        total_frames,
        header_bytes,
        bitstream_bytes: 0,
        sample_rate: output_rate,
        channels: channels as u8,
        bitrate,
    });

    let primed_core: Vec<Vec<f64>> = core_samples
        .iter()
        .map(|channel| {
            let mut v = vec![0.0f64; FRAME_SAMPLES];
            v.extend_from_slice(channel);
            v
        })
        .collect();
    let block_plan = if config.block_switching {
        plan_block_types(&primed_core, frames)
    } else {
        vec![WindowSequence::OnlyLong; frames]
    };
    let long_win = long_window(WindowSequence::OnlyLong, FRAME_SAMPLES);
    let long_windows = [
        long_win.clone(),
        long_window(WindowSequence::LongStart, FRAME_SAMPLES),
        long_window(WindowSequence::LongStop, FRAME_SAMPLES),
    ];
    let short_win = short_window(FRAME_SAMPLES);
    let short_ns = FRAME_SAMPLES / 8;
    let short_off = short_offset(FRAME_SAMPLES);
    let long_mdct = MdctTables::new(FRAME_SAMPLES);
    let short_mdct = MdctTables::new(short_ns);
    let mut mdct_buf = vec![Complex::ZERO; 2 * FRAME_SAMPLES];
    let mut mdct_out = vec![0.0f64; FRAME_SAMPLES];
    let mut short_mdct_buf = vec![Complex::ZERO; 2 * short_ns];
    let mut short_mdct_out = vec![0.0f64; short_ns];
    let mut sbr_encoder = sbr::SbrEncoder::new(channels);
    let sbr_bytes = sbr::frame_bytes(channels);

    for (frame, &sequence) in block_plan.iter().enumerate() {
        let base = frame * FRAME_SAMPLES;
        profile::bump(&profile::FRAMES);
        let raw: Vec<Vec<f64>> = primed_core
            .iter()
            .map(|channel| {
                (0..2 * FRAME_SAMPLES)
                    .map(|j| channel.get(base + j).copied().unwrap_or(0.0))
                    .collect()
            })
            .collect();
        let core_frames: Vec<Vec<f64>> = primed_core
            .iter()
            .map(|channel| {
                (0..FRAME_SAMPLES)
                    .map(|j| channel.get(base + j).copied().unwrap_or(0.0))
                    .collect()
            })
            .collect();
        let full_frames: Vec<Vec<f64>> = (0..channels)
            .map(|ch| {
                (0..2 * FRAME_SAMPLES)
                    .map(|j| {
                        let idx = 2 * (base as isize - FRAME_SAMPLES as isize) + j as isize;
                        if idx >= 0 && (idx as usize) < per_channel {
                            f64::from(samples[idx as usize * channels + ch])
                        } else {
                            0.0
                        }
                    })
                    .collect()
            })
            .collect();
        let cues = sbr_encoder.analyze_frame(&core_frames, &full_frames);
        let sbr_payload = sbr::encode_cues(&cues);

        let pad = padding.next();
        let size = sbr_frame_bytes(bitrate, output_rate, pad);
        let total_capacity = size
            .checked_sub(4)
            .ok_or(Error::InvalidConfig("frame too small for SBR"))?;
        let core_capacity = total_capacity
            .checked_sub(sbr_bytes)
            .ok_or(Error::InvalidConfig("frame too small for SBR side info"))?;

        let core_payload = if sequence == WindowSequence::EightShort {
            let long_spectra: Vec<Vec<f64>> = raw
                .iter()
                .map(|channel| {
                    let mut buf = vec![0.0f64; 2 * FRAME_SAMPLES];
                    for (j, slot) in buf.iter_mut().enumerate() {
                        *slot = channel[j] * long_win[j];
                    }
                    mdct(&buf)
                })
                .collect();
            let short_spectra: Vec<Vec<Vec<f64>>> = raw
                .iter()
                .map(|channel| {
                    (0..8)
                        .map(|w| {
                            let start = short_off + w * short_ns;
                            let mut buf = vec![0.0f64; 2 * short_ns];
                            for (i, slot) in buf.iter_mut().enumerate() {
                                *slot = channel[start + i] * short_win[i];
                            }
                            mdct_into(&buf, &short_mdct, &mut short_mdct_buf, &mut short_mdct_out);
                            short_mdct_out.clone()
                        })
                        .collect()
                })
                .collect();
            if channels == 1 {
                let psy = psy_state.analyze_frame_mono(
                    &psy_config,
                    &long_spectra[0],
                    Some(&short_spectra[0]),
                    sequence,
                );
                choose_mono_short_payload(
                    &short_spectra[0],
                    &psy,
                    short_edges,
                    &short_widths,
                    core_capacity,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    false,
                )
            } else {
                let psy = psy_state.analyze_frame_stereo(
                    &psy_config,
                    &long_spectra[0],
                    &long_spectra[1],
                    Some((&short_spectra[0], &short_spectra[1])),
                    sequence,
                );
                choose_stereo_short_payload(
                    &short_spectra[0],
                    &short_spectra[1],
                    short_edges,
                    &short_widths,
                    core_capacity,
                    &psy,
                    config.stereo_ms,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    config.per_band,
                    false,
                )
            }
        } else {
            let win = match sequence {
                WindowSequence::OnlyLong => &long_windows[0],
                WindowSequence::LongStart => &long_windows[1],
                WindowSequence::LongStop => &long_windows[2],
                WindowSequence::EightShort => unreachable!(),
            };
            let mut spectra: Vec<Vec<f64>> = raw
                .iter()
                .map(|channel| {
                    let mut buf = vec![0.0f64; 2 * FRAME_SAMPLES];
                    for (j, slot) in buf.iter_mut().enumerate() {
                        *slot = channel[j] * win[j];
                    }
                    mdct_into(&buf, &long_mdct, &mut mdct_buf, &mut mdct_out);
                    mdct_out.clone()
                })
                .collect();
            let mut tns = [None; 2];
            if config.tns {
                for (ch, spectrum) in spectra.iter_mut().enumerate().take(channels) {
                    tns[ch] = crate::tns::analyze(spectrum, edges);
                }
            }
            if channels == 1 {
                let psy = psy_state.analyze_frame_mono(
                    &psy_config,
                    &spectra[0],
                    None,
                    sequence,
                );
                choose_mono_long_payload(
                    &spectra[0],
                    &psy,
                    edges,
                    &widths,
                    core_capacity,
                    core_rate,
                    false,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    tns[0],
                    false,
                )
            } else {
                let psy = psy_state.analyze_frame_stereo(
                    &psy_config,
                    &spectra[0],
                    &spectra[1],
                    None,
                    sequence,
                );
                choose_stereo_long_payload(
                    &spectra[0],
                    &spectra[1],
                    edges,
                    &widths,
                    core_capacity,
                    &psy,
                    config.stereo_ms,
                    core_rate,
                    false,
                    false,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    config.per_band,
                    tns,
                    false,
                )
            }
        };
        let mut payload = sbr_payload;
        payload.extend_from_slice(&core_payload);
        if payload.len() > total_capacity {
            return Err(Error::InvalidConfig("frame payload does not fit"));
        }
        let frame_header = FrameHeader {
            fs_index: fs_index(output_rate)?,
            br_index: br_index(bitrate)?,
            channel_mode: (channels - 1) as u8,
            block_type: block_type_index(sequence),
            padding: pad,
            reservoir: false,
            reservoir_high: 0,
        };
        writer.write_all(&pack_frame_header(&frame_header).to_be_bytes())?;
        writer.write_all(&payload)?;
        writer.write_all(&vec![0u8; total_capacity - payload.len()])?;
        bitstream_bytes += size as u64;
        let samples_encoded = (((frame + 1) * 2 * FRAME_SAMPLES) as u64).min(total_samples);
        on_progress(&EncodeStatus {
            total_samples,
            samples_encoded,
            frames_encoded: (frame + 1) as u64,
            total_frames,
            header_bytes,
            bitstream_bytes,
            sample_rate: output_rate,
            channels: channels as u8,
            bitrate,
        });
    }
    profile::dump();
    writer.flush()?;
    Ok(())
}

fn encode_samples<W: Write>(
    samples: &[i16],
    format: PcmFormat,
    config: EncodeConfig,
    writer: W,
    on_progress: &mut dyn FnMut(&EncodeStatus),
) -> Result<()> {
    config.validate()?;
    let bitrate = config.bitrate;
    let channels = usize::from(format.channels);
    if !(1..=2).contains(&channels) {
        return Err(Error::Unsupported("only mono and stereo are supported"));
    }
    if config.parametric_stereo && channels != 2 {
        return Err(Error::InvalidConfig(
            "parametric-stereo profile requires stereo input",
        ));
    }
    if samples.len() % channels != 0 {
        return Err(Error::InvalidConfig(
            "the PCM buffer length is not a multiple of the channel count",
        ));
    }
    if config.sbr {
        return encode_samples_sbr(samples, format, config, writer, on_progress);
    }
    let sample_rate = format.sample_rate;
    let edges = band_edges(sample_rate)?;
    let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let short_edges = short_band_edges(sample_rate)?;
    let short_widths: Vec<usize> = short_edges.windows(2).map(|w| w[1] - w[0]).collect();
    let per_channel = samples.len() / channels;
    if per_channel as u64 > MAX_SAMPLES {
        return Err(Error::InvalidConfig("input is too long"));
    }

    let header = StreamHeader {
        sample_rate,
        channels: channels as u8,
        bit_depth: 16,
        bitrate,
        total_samples: per_channel as u64,
        profile: if config.parametric_stereo {
            PROFILE_PS
        } else if config.lightweight {
            PROFILE_LIGHT
        } else if config.reservoir {
            2
        } else if config.pvq {
            1
        } else {
            0
        },
    };
    let mut writer = writer;
    write_stream_header(&mut writer, &header)?;

    let psy_config = PsyConfig::new_with_short(sample_rate, edges, short_edges);
    let mut psy_state = PsyState::new(&psy_config);
    let stats_enabled = std::env::var_os("TAA_STATS").is_some();
    crate::entropy::range::stats::enable(stats_enabled);
    profile::reset();
    let frames =
        ((per_channel as u64 + 2 * FRAME_SAMPLES as u64 - 1) / FRAME_SAMPLES as u64) as usize;
    let mut padding = PaddingAccumulator::new(bitrate, sample_rate);
    let reservoir_mode = config.reservoir;
    let mut reservoir = 0usize;
    let mut reservoir_frames: Vec<ReservoirFrame> = Vec::new();
    let header_bytes = STREAM_HEADER_BYTES;
    let total_samples = per_channel as u64;
    let total_frames = frames as u64;
    let mut bitstream_bytes = 0u64;
    on_progress(&EncodeStatus {
        total_samples,
        samples_encoded: 0,
        frames_encoded: 0,
        total_frames,
        header_bytes,
        bitstream_bytes: 0,
        sample_rate,
        channels: channels as u8,
        bitrate,
    });

    let primed: Vec<Vec<f64>> = (0..channels)
        .map(|c| {
            let mut v = vec![0.0f64; FRAME_SAMPLES];
            v.extend((0..per_channel).map(|i| f64::from(samples[i * channels + c])));
            v
        })
        .collect();
    let block_plan = if config.lightweight {
        vec![WindowSequence::OnlyLong; frames]
    } else if config.block_switching {
        plan_block_types(&primed, frames)
    } else {
        vec![WindowSequence::OnlyLong; frames]
    };
    let long_win = long_window(WindowSequence::OnlyLong, FRAME_SAMPLES);
    let long_windows = [
        long_win.clone(),
        long_window(WindowSequence::LongStart, FRAME_SAMPLES),
        long_window(WindowSequence::LongStop, FRAME_SAMPLES),
    ];
    let short_win = short_window(FRAME_SAMPLES);
    let ps_mode = config.parametric_stereo;
    let pns_enabled = !config.lightweight && !ps_mode && config.pns && bitrate <= 96_000;
    let intensity_enabled =
        !config.lightweight && !ps_mode && config.intensity_stereo && bitrate <= 96_000;
    let lightweight = config.lightweight;
    let short_ns = FRAME_SAMPLES / 8;
    let short_off = short_offset(FRAME_SAMPLES);
    let long_mdct = MdctTables::new(FRAME_SAMPLES);
    let short_mdct = MdctTables::new(short_ns);
    let mut mdct_buf = vec![Complex::ZERO; 2 * FRAME_SAMPLES];
    let mut mdct_out = vec![0.0f64; FRAME_SAMPLES];
    let mut short_mdct_buf = vec![Complex::ZERO; 2 * short_ns];
    let mut short_mdct_out = vec![0.0f64; short_ns];

    for (frame, &sequence) in block_plan.iter().enumerate() {
        let base = frame * FRAME_SAMPLES;
        profile::bump(&profile::FRAMES);
        let raw: Vec<Vec<f64>> = primed
            .iter()
            .map(|channel| {
                (0..2 * FRAME_SAMPLES)
                    .map(|j| channel.get(base + j).copied().unwrap_or(0.0))
                    .collect()
            })
            .collect();

        let pad = padding.next();
        let size = frame_bytes(bitrate, sample_rate, pad);
        let base_capacity = if reservoir_mode { size - 5 } else { size - 4 };
        let borrow = if reservoir_mode && sequence != WindowSequence::OnlyLong {
            reservoir
        } else {
            0
        };
        let capacity = base_capacity + borrow;
        let body_capacity = if ps_mode {
            capacity.saturating_sub(1)
        } else {
            capacity
        };
        let t_payload = profile::timer();
        let payload = if sequence == WindowSequence::EightShort {
            let long_spectra: Vec<Vec<f64>> = raw
                .iter()
                .map(|channel| {
                    let mut buf = vec![0.0f64; 2 * FRAME_SAMPLES];
                    for (j, slot) in buf.iter_mut().enumerate() {
                        *slot = channel[j] * long_win[j];
                    }
                    mdct(&buf)
                })
                .collect();
            let short_spectra: Vec<Vec<Vec<f64>>> = raw
                .iter()
                .map(|channel| {
                    (0..8)
                        .map(|w| {
                            let start = short_off + w * short_ns;
                            let mut buf = vec![0.0f64; 2 * short_ns];
                            for (i, slot) in buf.iter_mut().enumerate() {
                                *slot = channel[start + i] * short_win[i];
                            }
                            let t = profile::timer();
                            mdct_into(&buf, &short_mdct, &mut short_mdct_buf, &mut short_mdct_out);
                            profile::stop(&profile::MDCT_NS, t);
                            short_mdct_out.clone()
                        })
                        .collect()
                })
                .collect();
            let short_payload = if channels == 1 {
                let psy = profile::timed(&profile::PSY_NS, || {
                    psy_state.analyze_frame_mono(
                        &psy_config,
                        &long_spectra[0],
                        Some(&short_spectra[0]),
                        sequence,
                    )
                });
                choose_mono_short_payload(
                    &short_spectra[0],
                    &psy,
                    short_edges,
                    &short_widths,
                    body_capacity,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    config.pvq,
                )
            } else {
                let psy = profile::timed(&profile::PSY_NS, || {
                    psy_state.analyze_frame_stereo(
                        &psy_config,
                        &long_spectra[0],
                        &long_spectra[1],
                        Some((&short_spectra[0], &short_spectra[1])),
                        sequence,
                    )
                });
                choose_stereo_short_payload(
                    &short_spectra[0],
                    &short_spectra[1],
                    short_edges,
                    &short_widths,
                    body_capacity,
                    &psy,
                    config.stereo_ms,
                    config.spectral_tilt,
                    config.shape_smoothing,
                    config.per_band,
                    config.pvq,
                )
            };
            if ps_mode {
                let mut prefixed = Vec::with_capacity(short_payload.len() + 1);
                prefixed.push(0);
                prefixed.extend_from_slice(&short_payload);
                prefixed
            } else {
                short_payload
            }
        } else {
            let win = match sequence {
                WindowSequence::OnlyLong => &long_windows[0],
                WindowSequence::LongStart => &long_windows[1],
                WindowSequence::LongStop => &long_windows[2],
                WindowSequence::EightShort => unreachable!(),
            };
            let mut spectra: Vec<Vec<f64>> = raw
                .iter()
                .map(|channel| {
                    let mut buf = vec![0.0f64; 2 * FRAME_SAMPLES];
                    for (j, slot) in buf.iter_mut().enumerate() {
                        *slot = channel[j] * win[j];
                    }
                    let t = profile::timer();
                    mdct_into(&buf, &long_mdct, &mut mdct_buf, &mut mdct_out);
                    profile::stop(&profile::MDCT_NS, t);
                    mdct_out.clone()
                })
                .collect();
            let mut tns = [None; 2];
            if config.tns && !ps_mode {
                for (ch, spectrum) in spectra.iter_mut().enumerate().take(channels) {
                    tns[ch] = crate::tns::analyze(spectrum, edges);
                }
            }
            if channels == 1 {
                let psy = psy_state.analyze_frame_mono(
                    &psy_config,
                    &spectra[0],
                    None,
                    sequence,
                );
                if lightweight {
                    choose_mono_long_payload_light(
                        &spectra[0],
                        &psy,
                        edges,
                        &widths,
                        body_capacity,
                        config.spectral_tilt,
                        config.shape_smoothing,
                        tns[0],
                    )
                } else {
                    choose_mono_long_payload(
                        &spectra[0],
                        &psy,
                        edges,
                        &widths,
                        body_capacity,
                        sample_rate,
                        pns_enabled,
                        config.spectral_tilt,
                        config.shape_smoothing,
                        tns[0],
                        config.pvq,
                    )
                }
            } else {
                let psy = profile::timed(&profile::PSY_NS, || {
                    psy_state.analyze_frame_stereo(
                        &psy_config,
                        &spectra[0],
                        &spectra[1],
                        None,
                        sequence,
                    )
                });
                if lightweight {
                    choose_stereo_long_payload_light(
                        &spectra[0],
                        &spectra[1],
                        edges,
                        &widths,
                        body_capacity,
                        &psy,
                        config.stereo_ms,
                        config.spectral_tilt,
                        config.shape_smoothing,
                        tns,
                    )
                } else if ps_mode {
                    let ps_payload = choose_ps_long_payload(
                        &spectra[0],
                        &spectra[1],
                        edges,
                        &widths,
                        body_capacity,
                        &psy,
                        sample_rate,
                        config.spectral_tilt,
                        config.shape_smoothing,
                        config.per_band,
                        config.tns,
                    );
                    if let Some(body) = ps_payload {
                        let mut prefixed = Vec::with_capacity(body.len() + 1);
                        prefixed.push(1);
                        prefixed.extend_from_slice(&body);
                        prefixed
                    } else {
                        if config.tns {
                            for (ch, spectrum) in spectra.iter_mut().enumerate().take(channels) {
                                tns[ch] = crate::tns::analyze(spectrum, edges);
                            }
                        }
                        let body = choose_stereo_long_payload(
                            &spectra[0],
                            &spectra[1],
                            edges,
                            &widths,
                            body_capacity,
                            &psy,
                            config.stereo_ms,
                            sample_rate,
                            false,
                            false,
                            config.spectral_tilt,
                            config.shape_smoothing,
                            config.per_band,
                            tns,
                            false,
                        );
                        let mut prefixed = Vec::with_capacity(body.len() + 1);
                        prefixed.push(0);
                        prefixed.extend_from_slice(&body);
                        prefixed
                    }
                } else {
                    choose_stereo_long_payload(
                        &spectra[0],
                        &spectra[1],
                        edges,
                        &widths,
                        body_capacity,
                        &psy,
                        config.stereo_ms,
                        sample_rate,
                        pns_enabled,
                        intensity_enabled,
                        config.spectral_tilt,
                        config.shape_smoothing,
                        config.per_band,
                        tns,
                        config.pvq,
                    )
                }
            }
        };
        profile::stop(&profile::PAYLOAD_NS, t_payload);
        if payload.len() > capacity {
            return Err(Error::InvalidConfig("frame payload does not fit"));
        }
        if stats_enabled {
            let s = crate::entropy::range::stats::snapshot();
            eprintln!(
                "stats {frame} bytes={} cap={capacity} gain={:.1} stereo={:.1} sf={:.1} pns={:.1} int={:.1} act={:.1} zero={:.1} exp={:.1} mant={:.1} sign={:.1} tns={:.1} pvq={:.1} pvq_used={}/{} total={:.1}",
                payload.len(),
                s.gain,
                s.stereo,
                s.scalefactor,
                s.pns,
                s.intensity,
                s.active,
                s.zero,
                s.exponent,
                s.mantissa,
                s.sign,
                s.tns,
                s.pvq,
                s.pvq_used,
                s.pvq_bands,
                s.total()
            );
            eprintln!(
                "mag {:?} zero={} nonzero={}",
                s.magnitudes, s.zero_count, s.nonzero_count
            );
        }

        let frame_header = FrameHeader {
            fs_index: fs_index(sample_rate)?,
            br_index: br_index(bitrate)?,
            channel_mode: (channels - 1) as u8,
            block_type: block_type_index(sequence),
            padding: pad,
            reservoir: false,
            reservoir_high: 0,
        };
        if reservoir_mode {
            if payload.len() > base_capacity + reservoir {
                return Err(Error::InvalidConfig("frame payload does not fit reservoir"));
            }
            let reservoir_in = reservoir as u16;
            reservoir = (base_capacity + reservoir - payload.len()).min(RESERVOIR_MAX);
            reservoir_frames.push(ReservoirFrame {
                header: frame_header,
                payload,
                capacity: base_capacity,
                reservoir_in,
            });
        } else {
            writer.write_all(&pack_frame_header(&frame_header).to_be_bytes())?;
            writer.write_all(&payload)?;
            writer.write_all(&vec![0u8; capacity - payload.len()])?;
        }

        bitstream_bytes += size as u64;
        let samples_encoded = (((frame + 1) * FRAME_SAMPLES) as u64).min(total_samples);
        on_progress(&EncodeStatus {
            total_samples,
            samples_encoded,
            frames_encoded: (frame + 1) as u64,
            total_frames,
            header_bytes,
            bitstream_bytes,
            sample_rate,
            channels: channels as u8,
            bitrate,
        });
    }

    if reservoir_mode {
        write_reservoir_frames(&mut writer, &reservoir_frames)?;
    }
    profile::dump();
    crate::entropy::range::stats::enable(false);
    writer.flush()?;
    Ok(())
}

/// Decode a `.taa` stream to a 16-bit mono or stereo WAV stream.
pub fn decode_wav<R: Read, W: Write>(reader: R, writer: W) -> Result<()> {
    decode_wav_with_progress(reader, writer, |_| {})
}

/// Decode a `.taa` stream and report progress after every frame.
pub fn decode_wav_with_progress<R: Read, W: Write, F>(
    reader: R,
    writer: W,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(&DecodeStatus),
{
    decode_wav_inner(reader, writer, &mut on_progress)
}

/// Decode a `.taa` stream to raw interleaved 16-bit little-endian PCM.
///
/// Returns the decoded format and length. This is the entry point for players
/// that feed PCM to an audio device or to another encoder.
pub fn decode_pcm<R: Read, W: Write>(reader: R, writer: W) -> Result<PcmInfo> {
    decode_pcm_with_progress(reader, writer, |_| {})
}

/// Decode a `.taa` stream to raw PCM and report progress after every frame.
pub fn decode_pcm_with_progress<R: Read, W: Write, F>(
    reader: R,
    writer: W,
    mut on_progress: F,
) -> Result<PcmInfo>
where
    F: FnMut(&DecodeStatus),
{
    decode_pcm_writer(reader, writer, &mut on_progress)
}

fn decode_wav_inner<R: Read, W: Write>(
    reader: R,
    writer: W,
    on_progress: &mut dyn FnMut(&DecodeStatus),
) -> Result<()> {
    let mut pcm: Vec<i16> = Vec::new();
    let info = decode_core(
        reader,
        &mut |chunk| {
            pcm.extend_from_slice(chunk);
            Ok(())
        },
        on_progress,
    )?;
    let wav = WavInfo {
        channels: u16::from(info.channels),
        sample_rate: info.sample_rate,
        bits_per_sample: 16,
        total_samples: pcm.len() as u64,
    };
    write_wav(writer, &wav, &pcm)
}

fn decode_pcm_writer<R: Read, W: Write>(
    reader: R,
    writer: W,
    on_progress: &mut dyn FnMut(&DecodeStatus),
) -> Result<PcmInfo> {
    let mut writer = writer;
    let mut bytes: Vec<u8> = Vec::new();
    let info = decode_core(
        reader,
        &mut |chunk| {
            bytes.clear();
            for &sample in chunk {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            writer.write_all(&bytes)?;
            Ok(())
        },
        on_progress,
    )?;
    writer.flush()?;
    Ok(info)
}

const SBR_TRIM_OFFSET: usize = 2626;

fn decode_core_sbr<R: Read>(
    reader: R,
    header: StreamHeader,
    on_samples: &mut dyn FnMut(&[i16]) -> Result<()>,
    on_progress: &mut dyn FnMut(&DecodeStatus),
) -> Result<PcmInfo> {
    let mut reader = reader;
    profile::reset();
    let channels = usize::from(header.channels);
    let output_rate = header.sample_rate;
    let core_rate = output_rate / 2;
    let edges = band_edges(output_rate)?;
    let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let short_edges = short_band_edges(output_rate)?;
    let short_widths: Vec<usize> = short_edges.windows(2).map(|w| w[1] - w[0]).collect();
    let total_samples = header.total_samples as usize;
    let frames =
        ((SBR_TRIM_OFFSET + total_samples + 2 * FRAME_SAMPLES - 1) / (2 * FRAME_SAMPLES)).max(1);
    let short_win = short_window(FRAME_SAMPLES);
    let short_ns = FRAME_SAMPLES / 8;
    let short_off = short_offset(FRAME_SAMPLES);
    let long_windows = [
        long_window(WindowSequence::OnlyLong, FRAME_SAMPLES),
        long_window(WindowSequence::LongStart, FRAME_SAMPLES),
        long_window(WindowSequence::LongStop, FRAME_SAMPLES),
    ];
    let long_tables = ImdctTables::new(FRAME_SAMPLES);
    let short_tables = ImdctTables::new(short_ns);
    let mut long_buf = vec![Complex::ZERO; 2 * FRAME_SAMPLES];
    let mut long_out = vec![0.0f64; 2 * FRAME_SAMPLES];
    let mut short_buf = vec![Complex::ZERO; 2 * short_ns];
    let mut short_out = vec![0.0f64; 2 * short_ns];
    let mut overlap: Vec<Vec<f64>> = vec![vec![0.0f64; 2 * FRAME_SAMPLES]; channels];
    let mut sbr_decoder = sbr::SbrDecoder::new(channels);
    let sbr_bytes = sbr::frame_bytes(channels);
    let mut chunk: Vec<i16> = Vec::with_capacity(2 * FRAME_SAMPLES * channels);
    let mut emitted = 0u64;
    let mut discard = SBR_TRIM_OFFSET as isize;
    let header_bytes = STREAM_HEADER_BYTES;
    let total_frames = frames as u64;
    let mut bitstream_bytes = 0u64;
    on_progress(&DecodeStatus {
        total_samples: header.total_samples,
        samples_decoded: 0,
        frames_decoded: 0,
        total_frames,
        header_bytes,
        bitstream_bytes: 0,
        sample_rate: output_rate,
        channels: channels as u8,
        bitrate: header.bitrate,
    });

    for frame in 0..frames {
        let mut frame_header_bytes = [0u8; 4];
        reader.read_exact(&mut frame_header_bytes)?;
        let frame_header =
            unpack_frame_header(u32::from_be_bytes(frame_header_bytes), header.profile)?;
        if frame_header.fs_index != fs_index(output_rate)?
            || frame_header.br_index != br_index(header.bitrate)?
        {
            return Err(Error::Corrupt("frame header does not match stream header"));
        }
        if frame_header.channel_mode != (channels - 1) as u8 {
            return Err(Error::Corrupt(
                "frame channel mode does not match the stream",
            ));
        }
        let sequence = block_type_sequence(frame_header.block_type)?;
        let size = sbr_frame_bytes(header.bitrate, output_rate, frame_header.padding);
        let payload_size = size - 4;
        let mut frame_payload = vec![0u8; payload_size];
        reader.read_exact(&mut frame_payload)?;
        if payload_size < sbr_bytes {
            return Err(Error::Corrupt("SBR frame payload too short"));
        }
        let cues = sbr::decode_cues(&frame_payload[..sbr_bytes], channels)
            .ok_or(Error::Corrupt("invalid SBR side information"))?;
        let payload = &frame_payload[sbr_bytes..];

        profile::bump(&profile::DECODE_FRAMES);
        let channel_spectra: Vec<Vec<Vec<f64>>> = if channels == 1 {
            if sequence == WindowSequence::EightShort {
                let t = profile::timer();
                let decoded = decode_mono_short_frame_mode(payload, &short_widths, false)?;
                profile::stop(&profile::DECODE_RANGE_NS, t);
                let t = profile::timer();
                let spectrum = dequantize_mono_short(
                    &decoded,
                    short_edges,
                    &short_widths,
                    core_rate,
                    128_000,
                    frame,
                );
                profile::stop(&profile::DECODE_DEQUANT_NS, t);
                vec![spectrum]
            } else {
                let t = profile::timer();
                let decoded = decode_mono_long_frame_mode(payload, &widths, false)?;
                profile::stop(&profile::DECODE_RANGE_NS, t);
                let t = profile::timer();
                let spectrum = dequantize_mono(&decoded, edges, &widths, frame, core_rate, 128_000);
                profile::stop(&profile::DECODE_DEQUANT_NS, t);
                vec![vec![spectrum]]
            }
        } else if sequence == WindowSequence::EightShort {
            let t = profile::timer();
            let decoded = decode_stereo_short_frame_mode(payload, &short_widths, false)?;
            profile::stop(&profile::DECODE_RANGE_NS, t);
            let t = profile::timer();
            let (left, right) = dequantize_stereo_short(
                &decoded,
                short_edges,
                &short_widths,
                core_rate,
                128_000,
                frame,
            );
            profile::stop(&profile::DECODE_DEQUANT_NS, t);
            vec![left, right]
        } else {
            let t = profile::timer();
            let decoded = decode_stereo_long_frame_mode(payload, &widths, false)?;
            profile::stop(&profile::DECODE_RANGE_NS, t);
            let t = profile::timer();
            let (left, right) =
                dequantize_stereo(&decoded, edges, &widths, frame, core_rate, 128_000);
            profile::stop(&profile::DECODE_DEQUANT_NS, t);
            vec![vec![left], vec![right]]
        };

        for ch in 0..channels {
            if sequence == WindowSequence::EightShort {
                for (w, spectrum) in channel_spectra[ch].iter().enumerate() {
                    if spectrum.iter().all(|&x| x == 0.0) {
                        continue;
                    }
                    imdct_into(spectrum, &short_tables, &mut short_buf, &mut short_out);
                    let start = short_off + w * short_ns;
                    for i in 0..2 * short_ns {
                        overlap[ch][start + i] += short_out[i] * short_win[i];
                    }
                }
            } else {
                let window = match sequence {
                    WindowSequence::OnlyLong => &long_windows[0],
                    WindowSequence::LongStart => &long_windows[1],
                    WindowSequence::LongStop => &long_windows[2],
                    WindowSequence::EightShort => unreachable!(),
                };
                if !channel_spectra[ch][0].iter().all(|&x| x == 0.0) {
                    imdct_into(
                        &channel_spectra[ch][0],
                        &long_tables,
                        &mut long_buf,
                        &mut long_out,
                    );
                    for i in 0..2 * FRAME_SAMPLES {
                        overlap[ch][i] += long_out[i] * window[i];
                    }
                }
            }
        }

        let core_chunk: Vec<Vec<f64>> = overlap
            .iter()
            .map(|channel| channel[..FRAME_SAMPLES].to_vec())
            .collect();
        let sbr_out = sbr_decoder.decode_frame(&core_chunk, &cues);
        let frame_len = sbr_out.first().map(Vec::len).unwrap_or(0);
        let start_idx = if discard >= frame_len as isize {
            discard -= frame_len as isize;
            frame_len
        } else if discard > 0 {
            let start = discard as usize;
            discard = 0;
            start
        } else {
            0
        };
        if emitted < header.total_samples && start_idx < frame_len {
            let remaining = (header.total_samples - emitted) as usize;
            let count = remaining.min(frame_len - start_idx);
            chunk.clear();
            for i in start_idx..start_idx + count {
                for channel in &sbr_out {
                    chunk.push(channel[i].clamp(-32768.0, 32767.0).round() as i16);
                }
            }
            on_samples(&chunk)?;
            emitted += count as u64;
        }

        for channel in &mut overlap {
            channel.copy_within(FRAME_SAMPLES..2 * FRAME_SAMPLES, 0);
            channel[FRAME_SAMPLES..].fill(0.0);
        }
        bitstream_bytes += size as u64;
        on_progress(&DecodeStatus {
            total_samples: header.total_samples,
            samples_decoded: emitted,
            frames_decoded: (frame + 1) as u64,
            total_frames,
            header_bytes,
            bitstream_bytes,
            sample_rate: output_rate,
            channels: channels as u8,
            bitrate: header.bitrate,
        });
    }
    if emitted != header.total_samples {
        return Err(Error::Corrupt(
            "stream ended before the announced sample count",
        ));
    }
    profile::dump_decode();
    Ok(PcmInfo {
        sample_rate: output_rate,
        channels: header.channels,
        samples_per_channel: emitted,
    })
}

fn decode_core<R: Read>(
    reader: R,
    on_samples: &mut dyn FnMut(&[i16]) -> Result<()>,
    on_progress: &mut dyn FnMut(&DecodeStatus),
) -> Result<PcmInfo> {
    let mut reader = reader;
    profile::reset();
    let header = read_stream_header(&mut reader)?;
    let channels = usize::from(header.channels);
    if !(1..=2).contains(&channels) {
        return Err(Error::Unsupported("only mono and stereo are supported"));
    }
    if header.bit_depth != 16 {
        return Err(Error::Unsupported("only 16-bit output is supported"));
    }
    if header.profile == PROFILE_SBR {
        return decode_core_sbr(reader, header, on_samples, on_progress);
    }
    let sample_rate = header.sample_rate;
    let edges = band_edges(sample_rate)?;
    let widths: Vec<usize> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let short_edges = short_band_edges(sample_rate)?;
    let short_widths: Vec<usize> = short_edges.windows(2).map(|w| w[1] - w[0]).collect();
    let total_samples = header.total_samples as usize;
    let frames =
        ((header.total_samples + 2 * FRAME_SAMPLES as u64 - 1) / FRAME_SAMPLES as u64) as usize;

    let short_win = short_window(FRAME_SAMPLES);
    let short_ns = FRAME_SAMPLES / 8;
    let short_off = short_offset(FRAME_SAMPLES);
    let long_windows = [
        long_window(WindowSequence::OnlyLong, FRAME_SAMPLES),
        long_window(WindowSequence::LongStart, FRAME_SAMPLES),
        long_window(WindowSequence::LongStop, FRAME_SAMPLES),
    ];
    let pvq = header.profile == 1;
    let reservoir_mode = header.profile == 2;
    let ps_mode = header.profile == PROFILE_PS;
    let mut main_data_buffer: Vec<u8> = Vec::new();
    let long_tables = ImdctTables::new(FRAME_SAMPLES);
    let short_tables = ImdctTables::new(short_ns);
    let mut long_buf = vec![Complex::ZERO; 2 * FRAME_SAMPLES];
    let mut long_out = vec![0.0f64; 2 * FRAME_SAMPLES];
    let mut short_buf = vec![Complex::ZERO; 2 * short_ns];
    let mut short_out = vec![0.0f64; 2 * short_ns];
    let mut overlap: Vec<Vec<f64>> = vec![vec![0.0f64; 2 * FRAME_SAMPLES]; channels];
    let mut chunk: Vec<i16> = Vec::with_capacity(FRAME_SAMPLES * channels);
    let mut emitted = 0u64;
    let header_bytes = STREAM_HEADER_BYTES;
    let total_frames = frames as u64;
    let mut bitstream_bytes = 0u64;
    on_progress(&DecodeStatus {
        total_samples: header.total_samples,
        samples_decoded: 0,
        frames_decoded: 0,
        total_frames,
        header_bytes,
        bitstream_bytes: 0,
        sample_rate,
        channels: channels as u8,
        bitrate: header.bitrate,
    });

    for frame in 0..frames {
        let mut frame_header_bytes = [0u8; 4];
        reader.read_exact(&mut frame_header_bytes)?;
        let frame_header =
            unpack_frame_header(u32::from_be_bytes(frame_header_bytes), header.profile)?;
        if frame_header.fs_index != fs_index(sample_rate)?
            || frame_header.br_index != br_index(header.bitrate)?
        {
            return Err(Error::Corrupt("frame header does not match stream header"));
        }
        if frame_header.channel_mode != (channels - 1) as u8 {
            return Err(Error::Corrupt(
                "frame channel mode does not match the stream",
            ));
        }
        let sequence = block_type_sequence(frame_header.block_type)?;
        let lightweight = header.profile == PROFILE_LIGHT;
        if lightweight && sequence != WindowSequence::OnlyLong {
            return Err(Error::Corrupt(
                "lightweight profile only supports long blocks",
            ));
        }

        let size = frame_bytes(header.bitrate, sample_rate, frame_header.padding);
        let reservoir_ext = if reservoir_mode {
            if !frame_header.reservoir {
                return Err(Error::Corrupt("missing reservoir header"));
            }
            let mut ext = [0u8; 1];
            reader.read_exact(&mut ext)?;
            Some(ext[0])
        } else {
            None
        };
        let payload_size = size - 4 - usize::from(reservoir_mode);
        let mut frame_payload = vec![0u8; payload_size];
        reader.read_exact(&mut frame_payload)?;
        let mut main_data_start = 0usize;
        if reservoir_mode {
            let begin = (usize::from(frame_header.reservoir_high) << 8)
                | usize::from(reservoir_ext.unwrap_or(0));
            let prev_len = main_data_buffer.len();
            main_data_buffer.extend_from_slice(&frame_payload);
            if begin > prev_len {
                return Err(Error::Corrupt("reservoir underrun"));
            }
            main_data_start = prev_len - begin;
        }
        let payload: &[u8] = if reservoir_mode {
            &main_data_buffer[main_data_start..]
        } else {
            &frame_payload
        };

        profile::bump(&profile::DECODE_FRAMES);
        let channel_spectra: Vec<Vec<Vec<f64>>> = if channels == 1 {
            if lightweight {
                let t = profile::timer();
                let decoded = decode_mono_long_frame_light(payload, &widths)?;
                profile::stop(&profile::DECODE_RANGE_NS, t);
                let t = profile::timer();
                let spectrum = dequantize_mono_light(&decoded, edges, &widths);
                profile::stop(&profile::DECODE_DEQUANT_NS, t);
                vec![vec![spectrum]]
            } else if sequence == WindowSequence::EightShort {
                let t = profile::timer();
                let decoded = decode_mono_short_frame_mode(payload, &short_widths, pvq)?;
                profile::stop(&profile::DECODE_RANGE_NS, t);
                let t = profile::timer();
                let spectrum = dequantize_mono_short(
                    &decoded,
                    short_edges,
                    &short_widths,
                    sample_rate,
                    header.bitrate,
                    frame,
                );
                profile::stop(&profile::DECODE_DEQUANT_NS, t);
                vec![spectrum]
            } else {
                let t = profile::timer();
                let decoded = decode_mono_long_frame_mode(payload, &widths, pvq)?;
                profile::stop(&profile::DECODE_RANGE_NS, t);
                let t = profile::timer();
                let spectrum =
                    dequantize_mono(&decoded, edges, &widths, frame, sample_rate, header.bitrate);
                profile::stop(&profile::DECODE_DEQUANT_NS, t);
                vec![vec![spectrum]]
            }
        } else if lightweight {
            let t = profile::timer();
            let decoded = decode_stereo_long_frame_light(payload, &widths)?;
            profile::stop(&profile::DECODE_RANGE_NS, t);
            let t = profile::timer();
            let (left, right) = dequantize_stereo_light(&decoded, edges, &widths);
            profile::stop(&profile::DECODE_DEQUANT_NS, t);
            vec![vec![left], vec![right]]
        } else if ps_mode {
            let mode = *payload
                .first()
                .ok_or(Error::Corrupt("empty parametric-stereo frame"))?;
            let body = &payload[1..];
            match mode {
                0 if sequence == WindowSequence::EightShort => {
                    let t = profile::timer();
                    let decoded = decode_stereo_short_frame_mode(body, &short_widths, false)?;
                    profile::stop(&profile::DECODE_RANGE_NS, t);
                    let t = profile::timer();
                    let (left, right) = dequantize_stereo_short(
                        &decoded,
                        short_edges,
                        &short_widths,
                        sample_rate,
                        header.bitrate,
                        frame,
                    );
                    profile::stop(&profile::DECODE_DEQUANT_NS, t);
                    vec![left, right]
                }
                0 => {
                    let t = profile::timer();
                    let decoded = decode_stereo_long_frame_mode(body, &widths, false)?;
                    profile::stop(&profile::DECODE_RANGE_NS, t);
                    let t = profile::timer();
                    let (left, right) = dequantize_stereo(
                        &decoded,
                        edges,
                        &widths,
                        frame,
                        sample_rate,
                        header.bitrate,
                    );
                    profile::stop(&profile::DECODE_DEQUANT_NS, t);
                    vec![vec![left], vec![right]]
                }
                1 => {
                    if sequence == WindowSequence::EightShort {
                        return Err(Error::Corrupt(
                            "parametric-stereo mode is not allowed on short blocks",
                        ));
                    }
                    let t = profile::timer();
                    let decoded = decode_ps_long_frame(body, &widths)?;
                    profile::stop(&profile::DECODE_RANGE_NS, t);
                    let t = profile::timer();
                    let (left, right) = dequantize_ps_long(&decoded, edges, &widths);
                    profile::stop(&profile::DECODE_DEQUANT_NS, t);
                    vec![vec![left], vec![right]]
                }
                _ => return Err(Error::Corrupt("invalid parametric-stereo frame mode")),
            }
        } else if sequence == WindowSequence::EightShort {
            let t = profile::timer();
            let decoded = decode_stereo_short_frame_mode(payload, &short_widths, pvq)?;
            profile::stop(&profile::DECODE_RANGE_NS, t);
            let t = profile::timer();
            let (left, right) = dequantize_stereo_short(
                &decoded,
                short_edges,
                &short_widths,
                sample_rate,
                header.bitrate,
                frame,
            );
            profile::stop(&profile::DECODE_DEQUANT_NS, t);
            vec![left, right]
        } else {
            let t = profile::timer();
            let decoded = decode_stereo_long_frame_mode(payload, &widths, pvq)?;
            profile::stop(&profile::DECODE_RANGE_NS, t);
            let t = profile::timer();
            let (left, right) =
                dequantize_stereo(&decoded, edges, &widths, frame, sample_rate, header.bitrate);
            profile::stop(&profile::DECODE_DEQUANT_NS, t);
            vec![vec![left], vec![right]]
        };
        if reservoir_mode && main_data_buffer.len() > RESERVOIR_MAX {
            let excess = main_data_buffer.len() - RESERVOIR_MAX;
            main_data_buffer.drain(..excess);
        }

        for ch in 0..channels {
            if sequence == WindowSequence::EightShort {
                for (w, spectrum) in channel_spectra[ch].iter().enumerate() {
                    if spectrum.iter().all(|&x| x == 0.0) {
                        continue;
                    }
                    let t = profile::timer();
                    imdct_into(spectrum, &short_tables, &mut short_buf, &mut short_out);
                    profile::stop(&profile::DECODE_IMDCT_NS, t);
                    let start = short_off + w * short_ns;
                    let t = profile::timer();
                    for i in 0..2 * short_ns {
                        overlap[ch][start + i] += short_out[i] * short_win[i];
                    }
                    profile::stop(&profile::DECODE_OVERLAP_NS, t);
                }
            } else {
                let window = match sequence {
                    WindowSequence::OnlyLong => &long_windows[0],
                    WindowSequence::LongStart => &long_windows[1],
                    WindowSequence::LongStop => &long_windows[2],
                    WindowSequence::EightShort => unreachable!(),
                };
                if channel_spectra[ch][0].iter().all(|&x| x == 0.0) {
                    continue;
                }
                let t = profile::timer();
                imdct_into(
                    &channel_spectra[ch][0],
                    &long_tables,
                    &mut long_buf,
                    &mut long_out,
                );
                profile::stop(&profile::DECODE_IMDCT_NS, t);
                let t = profile::timer();
                for i in 0..2 * FRAME_SAMPLES {
                    overlap[ch][i] += long_out[i] * window[i];
                }
                profile::stop(&profile::DECODE_OVERLAP_NS, t);
            }
        }

        let block_start = frame * FRAME_SAMPLES;
        let signal_start = FRAME_SAMPLES;
        let signal_end = signal_start + total_samples;
        let from = block_start.max(signal_start);
        let to = ((frame + 1) * FRAME_SAMPLES).min(signal_end);
        if to > from {
            let t = profile::timer();
            chunk.clear();
            for i in (from - block_start)..(to - block_start) {
                for channel in &overlap {
                    chunk.push(channel[i].clamp(-32768.0, 32767.0).round() as i16);
                }
            }
            on_samples(&chunk)?;
            profile::stop(&profile::DECODE_OUTPUT_NS, t);
            emitted += (to - from) as u64;
        }

        for channel in &mut overlap {
            channel.copy_within(FRAME_SAMPLES..2 * FRAME_SAMPLES, 0);
            channel[FRAME_SAMPLES..].fill(0.0);
        }

        bitstream_bytes += size as u64;
        on_progress(&DecodeStatus {
            total_samples: header.total_samples,
            samples_decoded: emitted,
            frames_decoded: (frame + 1) as u64,
            total_frames,
            header_bytes,
            bitstream_bytes,
            sample_rate,
            channels: channels as u8,
            bitrate: header.bitrate,
        });
    }

    if emitted != header.total_samples {
        return Err(Error::Corrupt(
            "stream ended before the announced sample count",
        ));
    }
    profile::dump_decode();
    Ok(PcmInfo {
        sample_rate,
        channels: header.channels,
        samples_per_channel: emitted,
    })
}
