//! Progress and statistics for long-running encode/decode operations.

/// Live statistics for an encoder.
///
/// An [`Encoder`](crate::Encoder) updates these counters after every frame.
/// Fetch a snapshot with [`Encoder::status`](crate::Encoder::status).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodeStatus {
    /// Sampling rate of the stream, in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u16,
    /// Number of frames encoded so far.
    pub frames_encoded: u64,
    /// Number of input samples (per channel) encoded so far, excluding
    /// zero-padding of the final frame.
    pub samples_encoded: u64,
    /// Total number of compressed payload bytes produced so far, excluding
    /// container overhead.
    pub bytes_encoded: u64,
    /// Number of compressed packets produced so far.
    pub packets_encoded: u64,
    /// Size of the most recent compressed packet, in bytes.
    pub last_packet_len: usize,
}

impl EncodeStatus {
    /// Creates a zeroed status for the given stream parameters.
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
            ..Self::default()
        }
    }

    /// Duration of the audio encoded so far, in seconds.
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples_encoded as f64 / self.sample_rate as f64
        }
    }

    /// Average compressed bitrate so far, in kbit/s, excluding container
    /// overhead.  Returns `0.0` before the first frame.
    pub fn average_bitrate_kbps(&self) -> f64 {
        let secs = self.duration_secs();
        if secs <= 0.0 {
            0.0
        } else {
            self.bytes_encoded as f64 * 8.0 / secs / 1000.0
        }
    }

    /// Average number of compressed bytes per frame.
    pub fn average_packet_len(&self) -> f64 {
        if self.frames_encoded == 0 {
            0.0
        } else {
            self.bytes_encoded as f64 / self.frames_encoded as f64
        }
    }
}

/// A progress snapshot for an encode operation.
///
/// When the total number of input samples is known (for example when encoding
/// an in-memory PCM buffer), [`fraction`](Self::fraction) returns a value
/// between 0 and 1.  For streaming encodes it returns `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncodeProgress {
    /// Current encoder counters.
    pub status: EncodeStatus,
    /// Total number of input samples (per channel) to encode, when known.
    pub total_samples: Option<u64>,
}

impl EncodeProgress {
    /// Builds a progress snapshot.
    pub fn new(status: EncodeStatus, total_samples: Option<u64>) -> Self {
        Self {
            status,
            total_samples,
        }
    }

    /// Encoded fraction of the stream, between 0.0 and 1.0, when the total
    /// length is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total_samples?;
        if total == 0 {
            Some(1.0)
        } else {
            Some((self.status.samples_encoded as f64 / total as f64).clamp(0.0, 1.0))
        }
    }

    /// Encoded percentage, between 0.0 and 100.0, when the total length is
    /// known.
    pub fn percent(&self) -> Option<f64> {
        self.fraction().map(|f| f * 100.0)
    }

    /// `true` once every input sample has been encoded.
    pub fn is_finished(&self) -> bool {
        match self.total_samples {
            Some(total) => self.status.samples_encoded >= total,
            None => false,
        }
    }
}

/// Live statistics for a decoder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecodeStatus {
    /// Sampling rate of the stream, in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u16,
    /// Number of frames decoded so far.
    pub frames_decoded: u64,
    /// Number of output samples (per channel) produced so far.
    pub samples_decoded: u64,
    /// Number of compressed payload bytes consumed so far.
    pub bytes_consumed: u64,
    /// Size of the most recent compressed packet, in bytes.
    pub last_packet_len: usize,
    /// Number of packets decoded through the packet-loss concealment path.
    pub lost_packets: u64,
}

impl DecodeStatus {
    /// Creates a zeroed status for the given stream parameters.
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
            ..Self::default()
        }
    }

    /// Duration of the audio decoded so far, in seconds.
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples_decoded as f64 / self.sample_rate as f64
        }
    }
}

/// A progress snapshot for a decode operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DecodeProgress {
    /// Current decoder counters.
    pub status: DecodeStatus,
    /// Total number of input samples (per channel), when known (for example
    /// when the Ogg granule position is available).
    pub total_samples: Option<u64>,
}

impl DecodeProgress {
    /// Builds a progress snapshot.
    pub fn new(status: DecodeStatus, total_samples: Option<u64>) -> Self {
        Self {
            status,
            total_samples,
        }
    }

    /// Decoded fraction of the stream, between 0.0 and 1.0, when the total
    /// length is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total_samples?;
        if total == 0 {
            Some(1.0)
        } else {
            Some((self.status.samples_decoded as f64 / total as f64).clamp(0.0, 1.0))
        }
    }

    /// Decoded percentage, between 0.0 and 100.0, when the total length is
    /// known.
    pub fn percent(&self) -> Option<f64> {
        self.fraction().map(|f| f * 100.0)
    }
}
