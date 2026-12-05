//! 20–40 ms Stereo PCM Jitter Buffer & ±25 ms A/V Lipsync Drift-Correction Engine.
//!
//! Shares the host `QueryPerformanceCounter` microsecond clock between video frames rendered in
//! Section 4B (`AvClockAnchor`) and Opus audio packets decoded in Section 4D:
//! - Inside `±25 ms` drift: exact `1.0x` unity playback (zero resampling).
//! - Outside `±25 ms` drift: subtle fractional linear resampling (`1.0 ± 0.008`, pitch-transparent)
//!   smoothly pulls audio back in sync with the latest rendered video frame.
//! - Outside `±150 ms` drift (e.g. Wi-Fi stall): hard trim/pad snaps sync back immediately.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::audio::config::{AudioPlaybackConfig, AudioSyncMetrics};

/// Lock-free A/V clock anchor updated by the video decode path every time `AMediaCodec` renders
/// a decoded frame to an OpenXR swapchain surface (`AMediaCodec_releaseOutputBuffer(..., true)`).
#[derive(Default)]
pub struct AvClockAnchor {
    latest_video_pts_us: AtomicU64,
}

impl AvClockAnchor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the host QPC timestamp (`timestamp_us`) of the freshest rendered video frame.
    pub fn record_rendered_video_pts_us(&self, pts_us: u64) {
        if pts_us == 0 {
            return;
        }
        // Keep monotonic max so out-of-order monitor completions don't regress the sync clock.
        let mut current = self.latest_video_pts_us.load(Ordering::Acquire);
        while pts_us > current {
            match self.latest_video_pts_us.compare_exchange_weak(
                current,
                pts_us,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }

    /// Reads the latest rendered video frame host QPC timestamp (`0` if no video rendered yet).
    pub fn latest_video_pts_us(&self) -> u64 {
        self.latest_video_pts_us.load(Ordering::Acquire)
    }
}

/// Stereo `f32` jitter buffer (`20–40 ms` target window) with fractional drift-correction resampling.
pub struct AudioJitterBuffer {
    config: AudioPlaybackConfig,
    /// Queued stereo frames `(left, right)` at 48 kHz.
    frames: VecDeque<[f32; 2]>,
    /// Host QPC microsecond timestamp corresponding to `frames[0]`.
    head_pts_us: Option<u64>,
    /// True once buffer has accumulated `target_jitter_buffer_ms` (e.g., 30 ms) to absorb Wi-Fi jitter.
    primed: bool,
    /// Fractional read cursor inside `[frames[0], frames[1]]` for subtle drift-correction resampling.
    frac_pos: f64,
    /// Last rendered stereo sample (for click-free fade-out on underrun).
    last_sample: [f32; 2],
    metrics: AudioSyncMetrics,
}

impl AudioJitterBuffer {
    pub fn new(config: AudioPlaybackConfig) -> Self {
        let cap = config.ms_to_frames(200);
        Self {
            config,
            frames: VecDeque::with_capacity(cap),
            head_pts_us: None,
            primed: false,
            frac_pos: 0.0,
            last_sample: [0.0, 0.0],
            metrics: AudioSyncMetrics {
                current_playback_rate: 1.0,
                ..Default::default()
            },
        }
    }

    pub fn buffered_frames(&self) -> usize {
        self.frames.len()
    }

    pub fn buffered_ms(&self) -> f32 {
        (self.frames.len() as f32 * 1_000.0) / (self.config.sample_rate_hz as f32)
    }

    pub fn is_primed(&self) -> bool {
        self.primed
    }

    pub fn metrics(&self) -> AudioSyncMetrics {
        let mut m = self.metrics;
        m.buffered_ms = self.buffered_ms();
        m
    }

    /// Appends decoded stereo `f32` PCM (`interleaved_stereo.len() == frames * 2`) stamped with
    /// the packet's host QPC microsecond timestamp (`packet_pts_us`).
    pub fn push_pcm_stereo(&mut self, interleaved_stereo: &[f32], packet_pts_us: u64) {
        let incoming_frames = interleaved_stereo.len() / 2;
        if incoming_frames == 0 {
            return;
        }

        let us_per_frame_num = 1_000_000u64;
        let sr = self.config.sample_rate_hz as u64;

        if self.frames.is_empty() {
            self.head_pts_us = Some(packet_pts_us);
            self.frac_pos = 0.0;
        } else if let Some(head_ts) = self.head_pts_us {
            // Re-anchor smoothly if the incoming packet timestamp jumped (> 80 ms silence gap)
            let expected_tail_ts = head_ts + (self.frames.len() as u64 * us_per_frame_num) / sr;
            if packet_pts_us.abs_diff(expected_tail_ts) > 80_000 {
                let backdated =
                    packet_pts_us.saturating_sub((self.frames.len() as u64 * us_per_frame_num) / sr);
                self.head_pts_us = Some(backdated);
            }
        }

        for pair in interleaved_stereo.chunks_exact(2) {
            self.frames.push_back([pair[0], pair[1]]);
        }

        self.metrics.packets_decoded += 1;
        self.metrics.last_audio_pts_us = packet_pts_us;

        // Enforce hard jitter ceiling (max_jitter_buffer_ms + 20 ms headroom) to keep latency low
        let hard_cap = self.config.max_buffer_frames() + self.config.ms_to_frames(20);
        if self.frames.len() > hard_cap {
            let target = self.config.target_buffer_frames();
            let drop_count = self.frames.len().saturating_sub(target);
            self.drop_front_frames(drop_count);
            self.metrics.overrun_frames_dropped += drop_count as u64;
        }

        if !self.primed && self.frames.len() >= self.config.target_buffer_frames() {
            self.primed = true;
        }
    }

    /// Computes the drift-corrected playback ratio (`1.0` = unity) and raw A/V drift in microseconds.
    ///
    /// - When `|drift_us| <= ±25 ms`: returns `1.0` (exact unity playback).
    /// - When `|drift_us| > ±25 ms`: nudges playback speed slightly (`1.0 ± up to 0.8%`) so audio
    ///   converges smoothly onto the rendered video frame timestamp without audible pitch jumps.
    pub fn compute_playback_rate(&self, latest_video_pts_us: u64) -> (f64, i64) {
        let Some(audio_pts_us) = self.head_pts_us else {
            return (1.0, 0);
        };

        if latest_video_pts_us > 0 {
            let drift_us = (latest_video_pts_us as i64) - (audio_pts_us as i64);
            let abs_drift = drift_us.abs();
            if abs_drift <= self.config.drift_threshold_us {
                return (1.0, drift_us);
            }
            // Proportional pull-in scaled between drift_threshold_us (25 ms) and hard_resync_threshold_us (150 ms)
            let span = (self.config.hard_resync_threshold_us - self.config.drift_threshold_us)
                .max(1) as f64;
            let excess = (abs_drift - self.config.drift_threshold_us) as f64;
            let fraction = (excess / span).clamp(0.15, 1.0);
            let delta = fraction * self.config.max_rate_correction_delta;
            // Positive drift = audio is behind video -> play slightly faster (> 1.0)
            // Negative drift = audio is ahead of video -> play slightly slower (< 1.0)
            let rate = if drift_us > 0 {
                1.0 + delta
            } else {
                1.0 - delta
            };
            return (rate, drift_us);
        }

        // Audio-only mode (no video frames yet): gently keep buffer inside 20..40 ms window
        let min_f = self.config.ms_to_frames(self.config.min_jitter_buffer_ms);
        let max_f = self.config.max_buffer_frames();
        if self.frames.len() > max_f {
            (1.0 + self.config.max_rate_correction_delta * 0.5, 0)
        } else if self.frames.len() < min_f {
            (1.0 - self.config.max_rate_correction_delta * 0.5, 0)
        } else {
            (1.0, 0)
        }
    }

    /// Real-time audio pull invoked by the `oboe` `PerformanceMode::LowLatency` output callback.
    /// Writes `out_interleaved.len() / 2` stereo `f32` frames without heap allocations.
    pub fn pop_output_stereo(&mut self, out_interleaved: &mut [f32], latest_video_pts_us: u64) {
        let out_frames = out_interleaved.len() / 2;
        if out_frames == 0 {
            return;
        }

        if !self.primed || self.frames.len() < 2 {
            // Smooth fade-out to silence on underrun / initial jitter priming
            for i in 0..out_frames {
                let gain = if i < 32 { 1.0 - (i as f32 / 32.0) } else { 0.0 };
                out_interleaved[i * 2] = self.last_sample[0] * gain;
                out_interleaved[i * 2 + 1] = self.last_sample[1] * gain;
            }
            self.last_sample = [0.0, 0.0];
            if self.primed {
                self.primed = false;
                self.metrics.underrun_callbacks += 1;
            }
            return;
        }

        let (rate, drift_us) = self.compute_playback_rate(latest_video_pts_us);
        self.metrics.last_video_pts_us = latest_video_pts_us;
        self.metrics.av_drift_us = drift_us;
        self.metrics.current_playback_rate = rate;

        // Hard resync if drift exceeds ±150 ms after a severe Wi-Fi stall
        if latest_video_pts_us > 0 && drift_us.abs() > self.config.hard_resync_threshold_us {
            if drift_us > 0 {
                // Audio is far behind video: trim buffered audio down to min_jitter_buffer_ms
                let keep = self.config.ms_to_frames(self.config.min_jitter_buffer_ms);
                let drop_n = self.frames.len().saturating_sub(keep);
                if drop_n > 0 {
                    self.drop_front_frames(drop_n);
                    self.metrics.hard_resync_events += 1;
                }
            } else {
                // Audio is far ahead of video: insert one callback of gentle silence to let video catch up
                for s in out_interleaved.iter_mut() {
                    *s = 0.0;
                }
                self.last_sample = [0.0, 0.0];
                self.metrics.hard_resync_events += 1;
                return;
            }
        }

        let mut consumed_whole: usize = 0;

        for i in 0..out_frames {
            if self.frames.len() < 2 {
                // Mid-callback underrun: fade remaining samples cleanly
                let remaining = out_frames - i;
                for j in 0..remaining {
                    let g = (1.0 - (j as f32 / remaining.max(1) as f32)).max(0.0);
                    out_interleaved[(i + j) * 2] = self.last_sample[0] * g;
                    out_interleaved[(i + j) * 2 + 1] = self.last_sample[1] * g;
                }
                self.last_sample = [0.0, 0.0];
                self.primed = false;
                self.metrics.underrun_callbacks += 1;
                break;
            }

            let s0 = self.frames[0];
            let s1 = self.frames[1];
            let t = self.frac_pos as f32;
            let left = s0[0] + (s1[0] - s0[0]) * t;
            let right = s0[1] + (s1[1] - s0[1]) * t;

            out_interleaved[i * 2] = left;
            out_interleaved[i * 2 + 1] = right;
            self.last_sample = [left, right];

            self.frac_pos += rate;
            let advance = self.frac_pos.floor() as usize;
            if advance > 0 {
                let to_pop = advance.min(self.frames.len());
                for _ in 0..to_pop {
                    self.frames.pop_front();
                }
                consumed_whole += to_pop;
                self.frac_pos -= advance as f64;
            }
        }

        if consumed_whole > 0 {
            if let Some(head_ts) = self.head_pts_us {
                let delta_us =
                    (consumed_whole as u64 * 1_000_000) / (self.config.sample_rate_hz as u64);
                self.head_pts_us = Some(head_ts.saturating_add(delta_us));
            }
        }
    }

    /// Zero-copy stereo pair pull directly matching `oboe::AudioOutputCallback` (`[(f32, f32)]`).
    pub fn pop_output_pairs(&mut self, out_pairs: &mut [(f32, f32)], latest_video_pts_us: u64) {
        // Reuses the exact same drift-corrected resampler without heap allocation by pulling
        // in fixed 256-frame stack chunks (5.3 ms @ 48 kHz).
        let mut chunk_buf = [0.0f32; 512];
        let mut offset = 0;
        while offset < out_pairs.len() {
            let n = (out_pairs.len() - offset).min(256);
            self.pop_output_stereo(&mut chunk_buf[..n * 2], latest_video_pts_us);
            for i in 0..n {
                out_pairs[offset + i] = (chunk_buf[i * 2], chunk_buf[i * 2 + 1]);
            }
            offset += n;
        }
    }

    pub fn record_plc_packet(&mut self) {
        self.metrics.plc_packets_synthesized += 1;
    }

    fn drop_front_frames(&mut self, count: usize) {
        let actual = count.min(self.frames.len());
        for _ in 0..actual {
            self.frames.pop_front();
        }
        if actual > 0 {
            if let Some(head_ts) = self.head_pts_us {
                let delta_us = (actual as u64 * 1_000_000) / (self.config.sample_rate_hz as u64);
                self.head_pts_us = Some(head_ts.saturating_add(delta_us));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_stereo_10ms() -> Vec<f32> {
        let mut out = Vec::with_capacity(480 * 2);
        for n in 0..480 {
            let v = (2.0 * core::f32::consts::PI * 440.0 * n as f32 / 48_000.0).sin() * 0.5;
            out.push(v);
            out.push(v);
        }
        out
    }

    #[test]
    fn jitter_buffer_primes_at_30ms_and_applies_drift_correction_beyond_25ms() {
        let cfg = AudioPlaybackConfig::default(); // 20..40 ms, target 30 ms, ±25 ms threshold
        let mut jb = AudioJitterBuffer::new(cfg);
        let pkt = sine_stereo_10ms();

        // Push 20 ms -> still priming
        jb.push_pcm_stereo(&pkt, 1_000_000);
        jb.push_pcm_stereo(&pkt, 1_010_000);
        assert!(!jb.is_primed());

        // Push 3rd 10 ms packet -> hits 30 ms target -> primed!
        jb.push_pcm_stereo(&pkt, 1_020_000);
        assert!(jb.is_primed());
        assert!((jb.buffered_ms() - 30.0).abs() < 0.1);

        // Within ±25 ms (video at 1_015_000, audio head at 1_000_000 -> +15 ms drift) => exact 1.0x
        let (rate_in_band, drift_in_band) = jb.compute_playback_rate(1_015_000);
        assert_eq!(drift_in_band, 15_000);
        assert!((rate_in_band - 1.0).abs() < 1e-9);

        // Audio lagging by +45 ms (video at 1_045_000, audio at 1_000_000) => speeds up slightly (> 1.0)
        let (rate_fast, drift_fast) = jb.compute_playback_rate(1_045_000);
        assert_eq!(drift_fast, 45_000);
        assert!(rate_fast > 1.0 && rate_fast <= 1.008);

        // Audio ahead by -45 ms (video at 955_000, audio at 1_000_000) => slows down slightly (< 1.0)
        let (rate_slow, drift_slow) = jb.compute_playback_rate(955_000);
        assert_eq!(drift_slow, -45_000);
        assert!(rate_slow < 1.0 && rate_slow >= 0.992);

        // Pull 5 ms stereo output buffer (240 stereo frames)
        let mut out = vec![0.0f32; 240 * 2];
        jb.pop_output_stereo(&mut out, 1_015_000);
        assert!(out.iter().any(|&s| s.abs() > 0.01));
        assert!((jb.buffered_ms() - 25.0).abs() < 0.2);
    }

    #[test]
    fn av_clock_anchor_tracks_monotonic_video_pts() {
        let anchor = AvClockAnchor::new();
        assert_eq!(anchor.latest_video_pts_us(), 0);
        anchor.record_rendered_video_pts_us(500_000);
        anchor.record_rendered_video_pts_us(480_000); // older monitor shouldn't regress clock
        assert_eq!(anchor.latest_video_pts_us(), 500_000);
        anchor.record_rendered_video_pts_us(516_666);
        assert_eq!(anchor.latest_video_pts_us(), 516_666);
    }
}
