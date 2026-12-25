// SPDX-License-Identifier: GPL-3.0-only

//! PVQ codeword counts from `celt_cwrs.c`.
//!
//! `CELT_PVQ_U(n, k)` is a triangular table; `CELT_PVQ_V(n, k)` is the number
//! of PVQ codewords for `n` samples and `k` pulses. The C `decode_pulses`
//! only needs `V`; the actual vector reconstruction lives in the model layer.

use super::tables::{PVQ_U_DATA, PVQ_U_ROW};

/// `CELT_PVQ_U`: number of PVQ codewords with `k` pulses over `n` samples.
#[inline]
pub fn pvq_u(n: i32, k: i32) -> u32 {
    let (lo, hi) = if n < k { (n, k) } else { (k, n) };
    PVQ_U_DATA[PVQ_U_ROW[lo as usize] + hi as usize]
}

/// `CELT_PVQ_V`: number of codewords for `n` samples and `k` pulses.
#[inline]
pub fn pvq_v(n: i32, k: i32) -> u32 {
    pvq_u(n, k) + pvq_u(n, k + 1)
}

/// Total number of PVQ vectors (`CELT_PVQ_V`) for the decoder.
pub fn decode_pulses_total(n: i32, k: i32) -> u32 {
    pvq_v(n, k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values() {
        assert_eq!(pvq_u(0, 0), 1);
        assert_eq!(pvq_v(1, 0), 1);
        assert_eq!(pvq_v(1, 1), 2);
        assert_eq!(pvq_v(2, 0), 1);
        assert_eq!(pvq_v(2, 1), 4);
        // Values are monotonically increasing in k for a fixed n.
        let mut last = 0;
        for k in 0..8 {
            let v = pvq_v(8, k);
            assert!(v >= last);
            last = v;
        }
    }
}
