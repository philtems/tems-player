// SPDX-License-Identifier: GPL-3.0-only

//! Stream-size and header driven tiers (`vb_tier`, `vb_btier`, `vb_ftier`).

use crate::audio::Tune;

const CM_BITS: u32 = 18;
const VB_SMALL0: u64 = 16_384;
const VB_SMALL1: u64 = 65_536;
const VB_SMALL2: u64 = 262_144;
const VB_FRAMES0: u128 = 96 << 10;
const VB_FRAMES1: u128 = 1 << 19;
const VB_FRAMES2: u128 = 1 << 20;
const VB_FRAMESN: u64 = 1 << 24;

const ZS: [u8; 3] = [2, 2, 0];
const IS: [u8; 3] = [1, 1, 0];
const CS: [u8; 3] = [1, 0, 0];
const HS: [u8; 3] = [4, 2, 0];

/// Tuning state for one archive link.
#[derive(Debug, Clone, Copy)]
pub struct Tier {
    /// Context-mixer history bits.
    pub cm_bits: u32,
    /// Interleave shift.
    pub ish: u32,
    /// Classification shift.
    pub csh: u32,
    /// Zero-context shift.
    pub zsh: u32,
}

impl Tier {
    /// Compute the size-driven base tier for effort level 3.
    pub fn new(olen: u64) -> Self {
        let t = if olen == 0 || olen >= VB_SMALL2 {
            -1
        } else if olen < VB_SMALL0 {
            0
        } else if olen < VB_SMALL1 {
            1
        } else {
            2
        };
        Self::from_tier(t, true)
    }

    fn from_tier(t: i32, hist: bool) -> Self {
        let k = |arr: &[u8; 3]| -> u32 {
            if t >= 0 {
                u32::from(arr[t as usize])
            } else {
                0
            }
        };
        let hsh = if hist { k(&HS) } else { 0 };
        Self {
            cm_bits: CM_BITS - hsh,
            ish: k(&IS),
            csh: k(&CS),
            zsh: k(&ZS),
        }
    }

    /// Apply the identification-header tier (`vb_ftier`); history is off.
    pub fn header(&mut self, olen: u64, rate: u32, nominal: i32, bs1: u32) {
        if olen == 0 || nominal <= 0 {
            return;
        }
        if olen >= VB_FRAMESN {
            let t = Self::from_tier(-1, false);
            self.ish = t.ish;
            self.csh = t.csh;
            self.zsh = t.zsh;
            return;
        }
        let f = (olen as u128 * 16_384 / u128::from(bs1)) * u128::from(rate.min(1 << 24))
            / nominal as u128;
        let t = if f < VB_FRAMES0 {
            0
        } else if f < VB_FRAMES1 {
            1
        } else if f < VB_FRAMES2 {
            2
        } else {
            -1
        };
        let t = Self::from_tier(t, false);
        self.ish = t.ish;
        self.csh = t.csh;
        self.zsh = t.zsh;
    }

    /// Convert to the audio codec tuning record for effort level 3.
    pub fn tune(self) -> Tune {
        Tune {
            level: 3,
            cm_bits: self.cm_bits,
            ish: self.ish,
            csh: self.csh,
            zsh: self.zsh,
        }
    }
}
