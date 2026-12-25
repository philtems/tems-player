#![forbid(unsafe_code)]
/// High level state of an encoding operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeState {
    Pending,
    Running,
    Completed,
    Failed,
}

/// Stage reached while producing an OptimFROG stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeStage {
    Pending,
    Preparing,
    Encoding,
    Finalizing,
    Completed,
    Failed,
}

/// Snapshot of encoder status and progress.
///
/// A status is passed to progress callbacks while encoding and can also be
/// obtained from [`crate::Encoder::status`] at any time.
#[derive(Clone, Debug)]
pub struct EncodeStatus {
    pub state: EncodeState,
    pub stage: EncodeStage,
    pub processed_points: u64,
    pub total_points: u64,
    pub processed_samples: u64,
    pub total_samples: u64,
    /// Completion in the range `0.0..=100.0`.
    pub percent: f64,
    /// Fraction in the range `0.0..=1.0`.
    pub fraction: f64,
    pub bytes_written: u64,
}

impl EncodeStatus {
    pub(crate) fn new(total_points: u64, channels: u32) -> Self {
        Self {
            state: EncodeState::Pending,
            stage: EncodeStage::Pending,
            processed_points: 0,
            total_points,
            processed_samples: 0,
            total_samples: total_points.saturating_mul(channels as u64),
            percent: 0.0,
            fraction: 0.0,
            bytes_written: 0,
        }
    }

    pub(crate) fn update(&mut self, processed_points: u64) {
        self.processed_points = processed_points.min(self.total_points);
        self.processed_samples = self
            .processed_points
            .saturating_mul(if self.total_points == 0 {
                0
            } else {
                self.total_samples / self.total_points
            });
        self.fraction = if self.total_points == 0 {
            1.0
        } else {
            (self.processed_points as f64 / self.total_points as f64).clamp(0.0, 1.0)
        };
        self.percent = self.fraction * 100.0;
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, EncodeState::Completed | EncodeState::Failed)
    }

    pub fn is_complete(&self) -> bool {
        self.state == EncodeState::Completed
    }

    pub fn is_running(&self) -> bool {
        self.state == EncodeState::Running
    }
}

/// Alias kept for callers that prefer the term "progress".
pub type EncodeProgress = EncodeStatus;
