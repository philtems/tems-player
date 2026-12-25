//! SBR frame grid parsing and validation (`sub_4145A0` / `sub_414AC0`).

use crate::bitstream::BitBoolReader;
use crate::error::{Error, Result};

/// Parsed SBR time/frequency grid for one channel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SbrGrid {
    pub frame_class: u8,
    pub num_env: usize,
    pub num_noise: usize,
    /// Grid borders in time slots (0..9 nominal, with overlaps up to 12 / from -?).
    pub borders: Vec<u8>,
    /// One `bs_freq_res` flag per envelope (`false` = reduced, `true` = high).
    pub freq_res: Vec<bool>,
    /// Reference envelope pointer (`-1` = none).
    pub pointer: i32,
}

fn ceil_log2(value: usize) -> u8 {
    let mut bits = 0u8;
    while (1usize << bits) < value {
        bits += 1;
    }
    bits
}

fn read_bits_u8(reader: &mut BitBoolReader<'_>, count: u8) -> Option<u8> {
    reader.read_bits(count).map(|v| v as u8)
}

impl SbrGrid {
    /// Parse an SBR grid from `reader` for a 9-time-slot mp3PRO frame.
    pub fn parse(reader: &mut BitBoolReader<'_>) -> Result<Self> {
        let frame_class = read_bits_u8(reader, 2)
            .ok_or_else(|| Error::Mp3Pro("truncated SBR grid frame class".into()))?;
        let mut grid = Self {
            frame_class,
            ..Self::default()
        };
        match frame_class {
            0 => {
                let n = read_bits_u8(reader, 2)
                    .ok_or_else(|| Error::Mp3Pro("truncated FIXFIX n".into()))?;
                let num_env = 1usize << n;
                if num_env > 4 {
                    return Err(Error::Mp3Pro("FIXFIX num_env > 4".into()));
                }
                let freq_res_flag = reader
                    .read_bit()
                    .ok_or_else(|| Error::Mp3Pro("truncated FIXFIX freq_res".into()))?;
                let borders: &[u8] = match num_env {
                    1 => &[0, 9],
                    2 => &[0, 5, 9],
                    _ => &[0, 2, 5, 7, 9],
                };
                grid.num_env = num_env;
                grid.num_noise = if num_env == 1 { 1 } else { 2 };
                grid.borders = borders.to_vec();
                grid.freq_res = vec![freq_res_flag; num_env];
                grid.pointer = -1;
            }
            1 | 2 => {
                let a = read_bits_u8(reader, 3)
                    .ok_or_else(|| Error::Mp3Pro("truncated grid a".into()))?;
                let r = read_bits_u8(reader, 2)
                    .ok_or_else(|| Error::Mp3Pro("truncated grid r".into()))?;
                let num_env = usize::from(r) + 1;
                if num_env > 4 {
                    return Err(Error::Mp3Pro("grid num_env > 4".into()));
                }
                let width = ceil_log2(num_env + 1);
                grid.num_env = num_env;
                grid.num_noise = if num_env == 1 { 1 } else { 2 };
                grid.borders = vec![0; num_env + 1];
                grid.freq_res = vec![false; num_env];
                if frame_class == 1 {
                    // FIXVAR
                    grid.borders[0] = 0;
                    grid.borders[num_env] = 9u8.wrapping_add(a);
                    for i in (1..num_env).rev() {
                        let q = read_bits_u8(reader, 2)
                            .ok_or_else(|| Error::Mp3Pro("truncated FIXVAR border".into()))?;
                        let next = i32::from(grid.borders[i + 1])
                            - 2 * (1 + i32::from(q));
                        grid.borders[i] = next as u8;
                    }
                    let p = read_bits_u8(reader, width)
                        .ok_or_else(|| Error::Mp3Pro("truncated FIXVAR pointer".into()))?;
                    if usize::from(p) > num_env {
                        return Err(Error::Mp3Pro("FIXVAR pointer out of range".into()));
                    }
                    grid.pointer = if p != 0 {
                        num_env as i32 + 1 - i32::from(p)
                    } else {
                        -1
                    };
                } else {
                    // VARFIX
                    grid.borders[0] = a;
                    let mut cur = i32::from(a);
                    for i in 1..=num_env - 1 {
                        let q = read_bits_u8(reader, 2)
                            .ok_or_else(|| Error::Mp3Pro("truncated VARFIX border".into()))?;
                        cur += 2 * (1 + i32::from(q));
                        grid.borders[i] = cur as u8;
                    }
                    grid.borders[num_env] = 9;
                    let p = read_bits_u8(reader, width)
                        .ok_or_else(|| Error::Mp3Pro("truncated VARFIX pointer".into()))?;
                    if usize::from(p) > num_env {
                        return Err(Error::Mp3Pro("VARFIX pointer out of range".into()));
                    }
                    grid.pointer = if p >= 2 { i32::from(p) - 1 } else { -1 };
                }
                for flag in &mut grid.freq_res {
                    *flag = reader
                        .read_bit()
                        .ok_or_else(|| Error::Mp3Pro("truncated grid freq_res".into()))?;
                }
            }
            3 => {
                let a = read_bits_u8(reader, 3)
                    .ok_or_else(|| Error::Mp3Pro("truncated VARVAR a".into()))?;
                let b = read_bits_u8(reader, 3)
                    .ok_or_else(|| Error::Mp3Pro("truncated VARVAR b".into()))?;
                let nf = read_bits_u8(reader, 2)
                    .ok_or_else(|| Error::Mp3Pro("truncated VARVAR nf".into()))?;
                let nb = read_bits_u8(reader, 2)
                    .ok_or_else(|| Error::Mp3Pro("truncated VARVAR nb".into()))?;
                let num_env = usize::from(nf) + usize::from(nb) + 1;
                if num_env > 4 {
                    return Err(Error::Mp3Pro("VARVAR num_env > 4".into()));
                }
                grid.num_env = num_env;
                grid.num_noise = if num_env == 1 { 1 } else { 2 };
                grid.borders = vec![0; num_env + 1];
                grid.freq_res = vec![false; num_env];
                grid.borders[0] = a;
                let mut cur = i32::from(a);
                for i in 1..=usize::from(nf) {
                    let q = read_bits_u8(reader, 2)
                        .ok_or_else(|| Error::Mp3Pro("truncated VARVAR forward".into()))?;
                    cur += 2 * (1 + i32::from(q));
                    grid.borders[i] = cur as u8;
                }
                grid.borders[num_env] = 9u8.wrapping_add(b);
                let mut next = i32::from(grid.borders[num_env]);
                for i in (num_env - usize::from(nb)..num_env).rev() {
                    let q = read_bits_u8(reader, 2)
                        .ok_or_else(|| Error::Mp3Pro("truncated VARVAR backward".into()))?;
                    next -= 2 * (1 + i32::from(q));
                    grid.borders[i] = next as u8;
                }
                let width = ceil_log2(usize::from(nf) + usize::from(nb) + 2);
                let p = read_bits_u8(reader, width)
                    .ok_or_else(|| Error::Mp3Pro("truncated VARVAR pointer".into()))?;
                if usize::from(p) > num_env {
                    return Err(Error::Mp3Pro("VARVAR pointer out of range".into()));
                }
                grid.pointer = if p != 0 {
                    num_env as i32 + 1 - i32::from(p)
                } else {
                    -1
                };
                for flag in &mut grid.freq_res {
                    *flag = reader
                        .read_bit()
                        .ok_or_else(|| Error::Mp3Pro("truncated VARVAR freq_res".into()))?;
                }
            }
            _ => return Err(Error::Mp3Pro("invalid SBR grid frame class".into())),
        }
        grid.validate()?;
        Ok(grid)
    }

    /// Validate the grid constraints from `sub_414AC0`.
    pub fn validate(&self) -> Result<()> {
        if self.num_env == 0 || self.num_env > 4 {
            return Err(Error::Mp3Pro("SBR grid num_env outside 1..=4".into()));
        }
        if self.num_noise == 0 || self.num_noise > 2 {
            return Err(Error::Mp3Pro("SBR grid num_noise > 2".into()));
        }
        if self.borders.len() != self.num_env + 1
            || self.freq_res.len() != self.num_env
        {
            return Err(Error::Mp3Pro("SBR grid array length mismatch".into()));
        }
        // The C code treats borders as signed bytes; a wrap above 127 is
        // impossible with the syntax (a <= 7) but negative values are.
        let first = self.borders[0];
        let last = self.borders[self.num_env];
        if first > 3 || !(9..=12).contains(&last) || first >= last {
            return Err(Error::Mp3Pro(format!(
                "SBR grid borders out of range: first={first}, last={last}"
            )));
        }
        for w in self.borders.windows(2) {
            if w[0] >= w[1] {
                return Err(Error::Mp3Pro(
                    "SBR grid borders are not strictly increasing".into(),
                ));
            }
        }
        if self.pointer < -1 || self.pointer > self.num_env as i32 {
            return Err(Error::Mp3Pro("SBR grid pointer out of range".into()));
        }
        if self.num_env == 1 && self.pointer > 1 {
            return Err(Error::Mp3Pro("SBR grid pointer out of range".into()));
        }
        Ok(())
    }
}
