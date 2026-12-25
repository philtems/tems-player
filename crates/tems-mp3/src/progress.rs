//! Encoding status and progress reporting.
//!
//! Callers can either receive synchronous callbacks through
//! [`ProgressReporter`] or poll a thread-safe [`EncodeMonitor`] from another
//! thread while an encoding job runs.

use std::sync::{Arc, Mutex};

use crate::detect::AudioFlavor;

/// Current encoding phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodePhase {
    /// Validating options and preparing the encoder.
    Preparing,
    /// Encoding PCM samples into MP3 core frames.
    Encoding,
    /// mp3PRO post-processing: full-rate QMF analysis, SBR allocation and
    /// ancillary extension injection into each encoded MP3 frame.
    SbrProcessing,
    /// Flushing buffered samples, finalizing frames and writing output.
    Finalizing,
    /// Encoding completed successfully.
    Completed,
    /// Encoding failed.
    Failed,
}

/// Snapshot of encoding progress.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodeProgress {
    pub phase: EncodePhase,
    pub samples_done: u64,
    pub total_samples: Option<u64>,
    pub frames_done: u64,
    pub total_frames: Option<u64>,
    pub bytes_written: u64,
    /// Optional overall workflow percentage spanning all encoding phases
    /// (monotonic across core encoding, mp3PRO SBR post-processing and
    /// finalization). When set, [`Self::percent`] returns this value;
    /// otherwise the percentage is local to the current phase.
    pub overall_percent: Option<f32>,
}

impl EncodeProgress {
    /// Percentage in `0.0..=100.0` when a total is known.
    ///
    /// When [`Self::overall_percent`] is set (the encoder provides a
    /// monotonic multi-stage percentage for mp3PRO), that value is returned.
    /// Otherwise the percentage is relative to the current phase.
    #[must_use]
    pub fn percent(&self) -> Option<f32> {
        if let Some(p) = self.overall_percent {
            return Some(p.clamp(0.0, 100.0));
        }
        if self.phase == EncodePhase::Completed {
            return Some(100.0);
        }
        if self.phase == EncodePhase::SbrProcessing {
            if let (Some(total), done) = (self.total_frames, self.frames_done) {
                if total > 0 {
                    return Some((done as f32 / total as f32 * 100.0).clamp(0.0, 100.0));
                }
            }
        }
        if let (Some(total), done) = (self.total_samples, self.samples_done) {
            if total > 0 {
                return Some((done as f32 / total as f32 * 100.0).clamp(0.0, 100.0));
            }
        }
        if let (Some(total), done) = (self.total_frames, self.frames_done) {
            if total > 0 {
                return Some((done as f32 / total as f32 * 100.0).clamp(0.0, 100.0));
            }
        }
        None
    }
}

/// Summary returned when an encode completes.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodeSummary {
    pub format: AudioFlavor,
    pub output_sample_rate: u32,
    pub channels: u16,
    pub samples_in: u64,
    pub frames: u64,
    pub bytes_written: u64,
    pub duration_seconds: f64,
    pub average_bitrate_kbps: f32,
}

/// High-level encoding status suitable for UI/status polling.
#[derive(Debug, Clone, PartialEq)]
pub enum EncodeStatus {
    Idle,
    Running(EncodeProgress),
    Completed(EncodeSummary),
    Failed(String),
}

impl EncodeStatus {
    /// Returns the latest progress snapshot if running.
    #[must_use]
    pub fn progress(&self) -> Option<&EncodeProgress> {
        match self {
            Self::Running(p) => Some(p),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running(_))
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Completed(_) | Self::Failed(_))
    }
}

/// Callback trait for synchronous progress notifications.
pub trait ProgressReporter {
    fn report(&mut self, progress: &EncodeProgress);

    /// Called once when encoding succeeds. The default implementation
    /// reports a completed progress snapshot.
    fn completed(&mut self, summary: &EncodeSummary) {
        self.report(&EncodeProgress {
            phase: EncodePhase::Completed,
            samples_done: summary.samples_in,
            total_samples: Some(summary.samples_in),
            frames_done: summary.frames,
            total_frames: Some(summary.frames),
            bytes_written: summary.bytes_written,
            overall_percent: Some(100.0),
        });
    }

    /// Called once when encoding fails.
    fn failed(&mut self, _message: &str) {}
}

impl<F: FnMut(&EncodeProgress)> ProgressReporter for F {
    fn report(&mut self, progress: &EncodeProgress) {
        self(progress);
    }
}

/// Thread-safe monitor that stores the latest [`EncodeStatus`].
#[derive(Debug, Clone)]
pub struct EncodeMonitor {
    status: Arc<Mutex<EncodeStatus>>,
}

impl Default for EncodeMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl EncodeMonitor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new(EncodeStatus::Idle)),
        }
    }

    #[must_use]
    pub fn status(&self) -> EncodeStatus {
        self.status.lock().expect("encode monitor poisoned").clone()
    }

    #[must_use]
    pub fn progress(&self) -> Option<EncodeProgress> {
        self.status().progress().cloned()
    }

    #[must_use]
    pub fn summary(&self) -> Option<EncodeSummary> {
        match self.status() {
            EncodeStatus::Completed(s) => Some(s),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.status().is_finished()
    }
}

impl ProgressReporter for EncodeMonitor {
    fn report(&mut self, progress: &EncodeProgress) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = match progress.phase {
                EncodePhase::Failed => EncodeStatus::Idle,
                _ => EncodeStatus::Running(progress.clone()),
            };
        }
    }

    fn completed(&mut self, summary: &EncodeSummary) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = EncodeStatus::Completed(summary.clone());
        }
    }

    fn failed(&mut self, message: &str) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = EncodeStatus::Failed(message.to_owned());
        }
    }
}
