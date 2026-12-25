//! SBR frame payload parsing for mp3PRO mode 2 (mono and stereo payloads).

use crate::bitstream::BitBoolReader;
use crate::error::{Error, Result};
use crate::mp3pro::SbrHeader;
use crate::sbr::bands::SbrBandTables;
use crate::sbr::grid::SbrGrid;
use crate::sbr::huffman::{
    decode_symbol, env_delta_table, env_non_delta_table, noise_delta_table,
    noise_non_delta_table,
};

/// Persistent per-channel parser state (`sync` bit / mode code).
#[derive(Debug, Clone, Default)]
pub struct ChannelSyncState {
    pub sync: Option<bool>,
    pub mode_code: u8,
}

/// One harmonic/sinusoidal component (`sub_41B440`).
#[derive(Debug, Clone, Default)]
pub struct HarmonicComponent {
    pub band_index: usize,
    pub start: usize,
    pub end: usize,
    pub fade_flag: bool,
    pub groups: Vec<HarmonicGroup>,
}

/// One adjacent band group of a harmonic component.
#[derive(Debug, Clone, Default)]
pub struct HarmonicGroup {
    pub bits: u8,
    pub amp: u8,
    /// Signed samples indexed by QMF time step 0..18.
    pub samples: [i16; 18],
}

/// Decoded SBR data for one channel in one frame.
#[derive(Debug, Clone, Default)]
pub struct ChannelFrame {
    pub grid: SbrGrid,
    pub df_env: Vec<bool>,
    pub df_noise: Vec<bool>,
    pub invf: Vec<u8>,
    pub reserved180: u8,
    pub field184: Option<u8>,
    /// Raw envelope values per envelope (already `<< 1` for mode 2).
    pub env_values: Vec<Vec<f32>>,
    /// Raw noise-floor values per noise envelope (already `<< 1` for mode 2).
    pub noise_values: Vec<Vec<f32>>,
    pub harmonics: Vec<HarmonicComponent>,
    pub padding_bits: usize,
}

/// One parsed SBR packet (one channel for mono, two for stereo).
#[derive(Debug, Clone)]
pub struct ParsedFrame {
    pub channels: Vec<ChannelFrame>,
}

/// Header/table context needed while parsing frame data.
pub struct ParseCtx<'a> {
    pub header: &'a SbrHeader,
    pub bands: &'a SbrBandTables,
}

fn read_bits_u8(reader: &mut BitBoolReader<'_>, count: u8) -> Result<u8> {
    reader
        .read_bits(count)
        .map(|v| v as u8)
        .ok_or_else(|| Error::Mp3Pro("truncated SBR payload".into()))
}

fn read_df_flags(
    reader: &mut BitBoolReader<'_>,
    grid: &SbrGrid,
) -> Result<(Vec<bool>, Vec<bool>)> {
    let mut df_env = Vec::with_capacity(grid.num_env);
    for _ in 0..grid.num_env {
        df_env.push(
            reader
                .read_bit()
                .ok_or_else(|| Error::Mp3Pro("truncated bs_df_env".into()))?,
        );
    }
    let mut df_noise = Vec::with_capacity(grid.num_noise);
    for _ in 0..grid.num_noise {
        df_noise.push(
            reader
                .read_bit()
                .ok_or_else(|| Error::Mp3Pro("truncated bs_df_noise".into()))?,
        );
    }
    Ok((df_env, df_noise))
}

fn read_envelopes(
    reader: &mut BitBoolReader<'_>,
    ctx: &ParseCtx<'_>,
    frame: &mut ChannelFrame,
) -> Result<()> {
    let amp_res = ctx.header.amp_res;
    let abs_bits = if amp_res != 0 { 5u8 } else { 6u8 };
    let mut env_values = Vec::with_capacity(frame.grid.num_env);
    for env in 0..frame.grid.num_env {
        let bands = if frame.grid.freq_res[env] {
            ctx.bands.n_high
        } else {
            ctx.bands.n_reduced
        };
        let mut values = Vec::with_capacity(bands);
        if frame.df_env[env] {
            let table = env_delta_table(amp_res);
            for _ in 0..bands {
                let s = decode_symbol(reader, table)
                    .ok_or_else(|| Error::Mp3Pro("SBR envelope Huffman underflow".into()))?;
                values.push((s as f32) * 2.0);
            }
        } else {
            let abs = read_bits_u8(reader, abs_bits)?;
            values.push(f32::from(abs) * 2.0);
            let table = env_non_delta_table(amp_res);
            for _ in 1..bands {
                let s = decode_symbol(reader, table)
                    .ok_or_else(|| Error::Mp3Pro("SBR envelope Huffman underflow".into()))?;
                values.push((s as f32) * 2.0);
            }
        }
        env_values.push(values);
    }
    frame.env_values = env_values;
    Ok(())
}

fn read_noise_floors(
    reader: &mut BitBoolReader<'_>,
    ctx: &ParseCtx<'_>,
    frame: &mut ChannelFrame,
) -> Result<()> {
    let bands = ctx.bands.n_noise_bands;
    let mut rows = Vec::with_capacity(frame.grid.num_noise);
    for n in 0..frame.grid.num_noise {
        let mut values = Vec::with_capacity(bands);
        if frame.df_noise[n] {
            let table = noise_delta_table();
            for _ in 0..bands {
                let s = decode_symbol(reader, table)
                    .ok_or_else(|| Error::Mp3Pro("SBR noise Huffman underflow".into()))?;
                values.push((s as f32) * 2.0);
            }
        } else {
            let abs = read_bits_u8(reader, 5)?;
            values.push(f32::from(abs) * 2.0);
            let table = noise_non_delta_table();
            for _ in 1..bands {
                let s = decode_symbol(reader, table)
                    .ok_or_else(|| Error::Mp3Pro("SBR noise Huffman underflow".into()))?;
                values.push((s as f32) * 2.0);
            }
        }
        rows.push(values);
    }
    frame.noise_values = rows;
    Ok(())
}

fn read_harmonics(reader: &mut BitBoolReader<'_>) -> Result<Vec<HarmonicComponent>> {
    let flag = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated SBR harmonic flag".into()))?;
    if !flag {
        return Ok(Vec::new());
    }
    let count = usize::from(read_bits_u8(reader, 2)?) + 1;
    let mut components = Vec::with_capacity(count);
    for _ in 0..count {
        let band_index = usize::from(read_bits_u8(reader, 6)?);
        let n_groups = usize::from(read_bits_u8(reader, 2)?) + 1;
        let flags = read_bits_u8(reader, 2)?;
        if flags == 0 {
            return Err(Error::Mp3Pro(
                "SBR harmonic component has zero flags (packet rejected)".into(),
            ));
        }
        let start = if flags & 2 != 0 { 0 } else { 9 };
        let end = if flags & 1 != 0 { 18 } else { 9 };
        let fade_flag = reader
            .read_bit()
            .ok_or_else(|| Error::Mp3Pro("truncated harmonic fade flag".into()))?;
        let mut groups = Vec::with_capacity(n_groups);
        for _ in 0..n_groups {
            let bits = read_bits_u8(reader, 1)? + 4;
            let amp = read_bits_u8(reader, 5)?;
            let mut samples = [0i16; 18];
            for t in start..end.min(18) {
                let mag = read_bits_u8(reader, bits - 1)?;
                let val = if mag != 0 {
                    let sign = reader
                        .read_bit()
                        .ok_or_else(|| Error::Mp3Pro("truncated harmonic sign".into()))?;
                    if sign { -(i16::from(mag)) } else { i16::from(mag) }
                } else {
                    0
                };
                samples[t] = val;
            }
            groups.push(HarmonicGroup { bits, amp, samples });
        }
        components.push(HarmonicComponent {
            band_index,
            start,
            end,
            fade_flag,
            groups,
        });
    }
    Ok(components)
}

fn skip_extension_bits(reader: &mut BitBoolReader<'_>) -> Result<usize> {
    let flag = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated SBR extension flag".into()))?;
    if !flag {
        return Ok(0);
    }
    let mut n = usize::from(read_bits_u8(reader, 4)?);
    if n == 15 {
        n += usize::from(read_bits_u8(reader, 8)?);
    }
    let bits = n * 8;
    reader
        .skip_bits(bits)
        .ok_or_else(|| Error::Mp3Pro("truncated SBR extension data".into()))?;
    Ok(bits)
}

fn read_sync_and_mode(
    reader: &mut BitBoolReader<'_>,
    sync: &mut ChannelSyncState,
) -> Result<()> {
    let bit = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated SBR sync bit".into()))?;
    if let Some(prev) = sync.sync {
        if prev != bit {
            return Err(Error::Mp3Pro("SBR sync bit mismatch".into()));
        }
    }
    sync.sync = Some(bit);
    let mode_bit = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated SBR mode bit".into()))?;
    if sync.mode_code == 0 {
        sync.mode_code = if mode_bit { 3 } else { 1 };
    }
    Ok(())
}

fn read_invf_reserved(
    reader: &mut BitBoolReader<'_>,
    ctx: &ParseCtx<'_>,
    frame: &mut ChannelFrame,
) -> Result<()> {
    let invf = read_bits_u8(reader, 2)?;
    frame.invf = vec![invf];
    frame.reserved180 = read_bits_u8(reader, 2)?;
    frame.field184 = if ctx.header.hdr_field1 != 0 {
        Some(read_bits_u8(reader, 3)?)
    } else {
        None
    };
    Ok(())
}

/// Parse the data stream for a mono mp3PRO extension (`sub_4139F0`).
pub fn parse_mono(
    reader: &mut BitBoolReader<'_>,
    ctx: &ParseCtx<'_>,
    sync: &mut ChannelSyncState,
) -> Result<ChannelFrame> {
    read_sync_and_mode(reader, sync)?;
    let mut frame = ChannelFrame::default();
    frame.grid = SbrGrid::parse(reader)?;
    let (df_env, df_noise) = read_df_flags(reader, &frame.grid)?;
    frame.df_env = df_env;
    frame.df_noise = df_noise;
    read_invf_reserved(reader, ctx, &mut frame)?;
    read_envelopes(reader, ctx, &mut frame)?;
    read_noise_floors(reader, ctx, &mut frame)?;
    frame.harmonics = read_harmonics(reader)?;
    frame.padding_bits = skip_extension_bits(reader)?;
    Ok(frame)
}

/// Parse the data stream for a stereo mp3PRO extension (`sub_413C20`).
pub fn parse_stereo(
    reader: &mut BitBoolReader<'_>,
    ctx: &ParseCtx<'_>,
    sync0: &mut ChannelSyncState,
    sync1: &mut ChannelSyncState,
) -> Result<Vec<ChannelFrame>> {
    let sync_bit = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated stereo SBR sync bit".into()))?;
    for sync in [&mut *sync0, &mut *sync1] {
        if let Some(prev) = sync.sync {
            if prev != sync_bit {
                return Err(Error::Mp3Pro("stereo SBR sync bit mismatch".into()));
            }
        }
        sync.sync = Some(sync_bit);
    }
    let coupled = reader
        .read_bit()
        .ok_or_else(|| Error::Mp3Pro("truncated stereo coupling bit".into()))?;

    let mut ch0 = ChannelFrame::default();
    let mut ch1 = ChannelFrame::default();
    if coupled {
        ch0.grid = SbrGrid::parse(reader)?;
        ch1.grid = ch0.grid.clone();
        let (df0, dn0) = read_df_flags(reader, &ch0.grid)?;
        let (df1, dn1) = read_df_flags(reader, &ch1.grid)?;
        ch0.df_env = df0;
        ch0.df_noise = dn0;
        ch1.df_env = df1;
        ch1.df_noise = dn1;
        let inv = read_bits_u8(reader, 2)?;
        ch0.invf = vec![inv];
        ch1.invf = vec![inv];
        let reserved = read_bits_u8(reader, 2)?;
        ch0.reserved180 = reserved;
        ch1.reserved180 = reserved;
        if ctx.header.hdr_field1 != 0 {
            let f = read_bits_u8(reader, 3)?;
            ch0.field184 = Some(f);
            ch1.field184 = Some(f);
        }
        // Coupled mode keeps channel-0 envelope + noise together.
        read_envelopes(reader, ctx, &mut ch0)?;
        read_noise_floors(reader, ctx, &mut ch0)?;
        read_envelopes(reader, ctx, &mut ch1)?;
        read_noise_floors(reader, ctx, &mut ch1)?;
        ch0.harmonics = read_harmonics(reader)?;
        ch1.harmonics = read_harmonics(reader)?;
        ch0.padding_bits = skip_extension_bits(reader)?;
        ch1.padding_bits = ch0.padding_bits;
    } else {
        ch0.grid = SbrGrid::parse(reader)?;
        ch1.grid = SbrGrid::parse(reader)?;
        let (df0, dn0) = read_df_flags(reader, &ch0.grid)?;
        let (df1, dn1) = read_df_flags(reader, &ch1.grid)?;
        ch0.df_env = df0;
        ch0.df_noise = dn0;
        ch1.df_env = df1;
        ch1.df_noise = dn1;
        let inv0 = read_bits_u8(reader, 2)?;
        let inv1 = read_bits_u8(reader, 2)?;
        ch0.invf = vec![inv0];
        ch1.invf = vec![inv1];
        ch0.reserved180 = read_bits_u8(reader, 2)?;
        ch1.reserved180 = read_bits_u8(reader, 2)?;
        if ctx.header.hdr_field1 != 0 {
            ch0.field184 = Some(read_bits_u8(reader, 3)?);
            ch1.field184 = Some(read_bits_u8(reader, 3)?);
        }
        read_envelopes(reader, ctx, &mut ch0)?;
        read_envelopes(reader, ctx, &mut ch1)?;
        read_noise_floors(reader, ctx, &mut ch0)?;
        read_noise_floors(reader, ctx, &mut ch1)?;
        ch0.harmonics = read_harmonics(reader)?;
        ch1.harmonics = read_harmonics(reader)?;
        ch0.padding_bits = skip_extension_bits(reader)?;
        ch1.padding_bits = skip_extension_bits(reader)?;
    }
    Ok(vec![ch0, ch1])
}
