//! Lattice predictor and the modified Levinson-Durbin recursion.

use crate::consts::{shift_down, tap_quant, LATTICE_FACTOR, LATTICE_SHIFT, MAX_TAP, SAMPLE_FACTOR};

/// Lattice predictor state.
///
/// `k` contains the dequantized reflection coefficients, `state` the last
/// `order` input values.
#[derive(Debug, Clone)]
pub struct Lattice {
    pub order: usize,
    pub k: Vec<i32>,
    pub state: Vec<i32>,
}

impl Lattice {
    pub fn new(order: usize) -> Self {
        debug_assert!(order <= MAX_TAP);
        Self {
            order,
            k: vec![0; order],
            state: vec![0; order],
        }
    }

    /// Apply the per-tap quantization factors to the coefficients.
    pub fn dequantize(&mut self) {
        for (i, value) in self.k.iter_mut().enumerate() {
            *value = value.wrapping_mul(tap_quant(i));
        }
    }

    /// Reconstruct the internal state from the last `order` input values.
    pub fn init_state(&mut self) {
        if self.order < 2 {
            return;
        }
        for i in (0..self.order - 1).rev() {
            let mut x = self.state[i];
            for j in 0..(self.order - i - 1) {
                let p = i + 1 + j;
                let new_x = x.wrapping_add(shift_down(
                    self.k[j].wrapping_mul(self.state[p]),
                    LATTICE_SHIFT,
                ));
                self.state[p] = self.state[p]
                    .wrapping_add(shift_down(self.k[j].wrapping_mul(x), LATTICE_SHIFT));
                x = new_x;
            }
        }
    }

    /// Feed one prediction error into the lattice and return the sample.
    pub fn advance_by_error(&mut self, error: i32) -> i32 {
        let order = self.order;
        let mut x = error;
        x = x.wrapping_sub(shift_down(
            self.k[order - 1].wrapping_mul(self.state[order - 1]),
            LATTICE_SHIFT,
        ));

        for i in (0..order - 1).rev() {
            x = x.wrapping_sub(shift_down(
                self.k[i].wrapping_mul(self.state[i]),
                LATTICE_SHIFT,
            ));
            self.state[i + 1] =
                self.state[i].wrapping_add(shift_down(self.k[i].wrapping_mul(x), LATTICE_SHIFT));
        }

        // Do not drift too far, to avoid overflows.
        let limit = SAMPLE_FACTOR << 16;
        if x > limit {
            x = limit;
        } else if x < -limit {
            x = -limit;
        }

        self.state[0] = x;
        x
    }
}

/// Heavily modified Levinson-Durbin algorithm from Bonk.
///
/// It computes the reflection coefficients and whitens `x` in place as it
/// goes. `channels` is the interleaving stride and `k_out` receives the
/// quantized coefficients that are stored in the stream.
pub fn modified_levinson_durbin(
    x: &mut [i32],
    channels: usize,
    k_out: &mut [i32],
) -> crate::Result<()> {
    if channels == 0 {
        return Err(crate::Error::InvalidConfig("channels must be non-zero"));
    }
    let mut state = x.to_vec();
    let len = x.len();

    for (i, out) in k_out.iter_mut().enumerate() {
        let step = (i + 1) * channels;
        if step >= len {
            *out = 0;
            continue;
        }
        let count = len - step;

        let mut xx = 0.0f64;
        let mut xy = 0.0f64;
        for j in 0..count {
            let x_value = x[step + j] as f64;
            let state_value = state[j] as f64;
            xx += state_value * state_value;
            xy += x_value * state_value;
        }

        let tq = tap_quant(i);
        let max_k = LATTICE_FACTOR / tq;
        let k = if xx == 0.0 {
            0
        } else {
            let value = (-xy / xx * f64::from(LATTICE_FACTOR) / f64::from(tq) + 0.5).floor();
            (value as i32).clamp(-max_k, max_k)
        };

        *out = k;
        let scaled_k = k.wrapping_mul(tq);

        for j in 0..count {
            let x_value = x[step + j];
            let state_value = state[j];
            x[step + j] = x_value.wrapping_add(shift_down(
                scaled_k.wrapping_mul(state_value),
                LATTICE_SHIFT,
            ));
            state[j] =
                state_value.wrapping_add(shift_down(scaled_k.wrapping_mul(x_value), LATTICE_SHIFT));
        }
    }

    Ok(())
}
