//! Configuration and sync telemetry for Section 4D low-latency `AAudio` / `oboe` Opus playback.

use crate::error::ClientError;

/// Configuration for the Quest 3 low-latency audio output thread (`PerformanceMode::LowLatency`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AudioPlaybackConfig {
    /// Sample rate in Hz (matches Windows WASAPI host: 48,000 Hz).
    pub sample_rate_hz: u32,
    /// Output channel count (2 = stereo).
    pub channels: u16,
    /// Minimum jitter buffer depth before playback primes (default: 20 ms).
    pub min_jitter_buffer_ms: u32,
    /// Target steady-state jitter buffer depth (default: 30 ms, within 20–40 ms window).
    pub target_jitter_buffer_ms: u32,
    /// Maximum jitter buffer depth before trimming oldest frames (default: 40 ms).
    pub max_jitter_buffer_ms: u32,
    /// A/V lipsync deadband threshold in microseconds (default: ±25,000 µs = ±25 ms).
    pub drift_threshold_us: i64,
    /// Hard catch-up threshold in microseconds if Wi-Fi stalls severely (default: ±150 ms).
    pub hard_resync_threshold_us: i64,
    /// Maximum fractional resampling delta (e.g. `0.008` = ±0.8% pitch-transparent pull-in).
    pub max_rate_correction_delta: f64,
}

impl Default for AudioPlaybackConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: 48_000,
            channels: 2,
            min_jitter_buffer_ms: 20,
            target_jitter_buffer_ms: 30,
            max_jitter_buffer_ms: 40,
            drift_threshold_us: 25_000,
            hard_resync_threshold_us: 150_000,
            max_rate_correction_delta: 0.008,
        }
    }
}

impl AudioPlaybackConfig {
    pub fn validate(&self) -> Result<(), ClientError> {
        if self.sample_rate_hz != 48_000 {
            return Err(ClientError::Audio(format!(
                "unsupported audio sample rate {} Hz (expected 48000 Hz)",
                self.sample_rate_hz
            )));
        }
        if self.channels != 2 {
            return Err(ClientError::Audio(format!(
                "unsupported channel count {} (expected stereo = 2)",
                self.channels
            )));
        }
        if self.min_jitter_buffer_ms < 10
            || self.target_jitter_buffer_ms < self.min_jitter_buffer_ms
            || self.max_jitter_buffer_ms < self.target_jitter_buffer_ms
        {
            return Err(ClientError::Audio(format!(
                "invalid jitter buffer bounds: min={}ms target={}ms max={}ms",
                self.min_jitter_buffer_ms, self.target_jitter_buffer_ms, self.max_jitter_buffer_ms
            )));
        }
        Ok(())
    }

    pub fn ms_to_frames(&self, ms: u32) -> usize {
        ((self.sample_rate_hz as usize) * (ms as usize)) / 1_000
    }

    pub fn target_buffer_frames(&self) -> usize {
        self.ms_to_frames(self.target_jitter_buffer_ms)
    }

    pub fn max_buffer_frames(&self) -> usize {
        self.ms_to_frames(self.max_jitter_buffer_ms)
    }
}

/// Live audio playback & A/V lipsync telemetry.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct AudioSyncMetrics {
    pub packets_decoded: u64,
    pub plc_packets_synthesized: u64,
    pub underrun_callbacks: u64,
    pub overrun_frames_dropped: u64,
    pub hard_resync_events: u64,
    pub last_audio_pts_us: u64,
    pub last_video_pts_us: u64,
    /// `video_pts_us - audio_pts_us` in microseconds (+ = audio behind video, - = audio ahead).
    pub av_drift_us: i64,
    pub current_playback_rate: f64,
    pub buffered_ms: f32,
}
