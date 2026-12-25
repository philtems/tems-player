//! Encoder status and progress reporting.
//!
//! The encoder exposes an immutable [`EncodeStatus`] snapshot through
//! [`crate::Encoder::status`] and pushes the same snapshot to a callback after
//! every encoded packet through [`crate::Encoder::encode_with_progress`].

/// Current phase of an encoding run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncodePhase {
    /// No packet has been produced yet.
    Buffering,
    /// Packets are being produced.
    Encoding,
    /// The caller declared the stream finished.
    Finished,
}

/// Snapshot of an encoder's counters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncodeStatus {
    /// Current phase.
    pub phase: EncodePhase,
    /// Number of codec frames written, summed over all packets.
    pub frames_done: u64,
    /// Input samples per channel consumed so far.
    pub samples_done: u64,
    /// Samples per channel in the most recent encode call.
    pub frame_size: usize,
    /// Channel count.
    pub channels: u16,
    /// Encoded bytes produced so far.
    pub bytes_done: u64,
    /// Size of the most recent packet, in bytes.
    pub last_packet_bytes: usize,
    /// Expected input length in samples per channel, if the caller declared
    /// it with [`crate::Encoder::set_total_samples`].
    pub total_samples: Option<u64>,
}

impl EncodeStatus {
    /// Overall progress in `[0, 1]`, or `None` when the total input length is
    /// unknown.
    #[must_use]
    pub fn fraction(&self) -> Option<f32> {
        match self.total_samples {
            Some(0) => Some(1.0),
            Some(total) => Some((self.samples_done as f32 / total as f32).clamp(0.0, 1.0)),
            None => None,
        }
    }

    /// Overall progress in percent, or `None` when the total input length is
    /// unknown.
    #[must_use]
    pub fn percent(&self) -> Option<f32> {
        self.fraction().map(|f| f * 100.0)
    }

    /// `true` once the encoder has been marked finished.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        matches!(self.phase, EncodePhase::Finished)
    }
}
