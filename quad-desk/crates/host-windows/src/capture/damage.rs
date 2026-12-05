//! Idle & Damage Throttling controller for per-monitor DXGI Desktop Duplication.
//!
//! - Active media monitors (e.g. YouTube / scrolling video): encode at a locked 60 FPS
//!   whenever `TotalMetadataBufferSize` / dirty rects / desktop frames update.
//! - Static monitors (code / docs): skip encoding completely when no dirty rects exist,
//!   emitting only a lightweight periodic keepalive or cursor-only update.

use quad_desk_protocol::MonitorActivityState;

#[derive(Copy, Clone, Debug)]
pub struct DamageSample {
    pub has_desktop_frame: bool,
    pub total_metadata_bytes: u32,
    pub dirty_rect_count: usize,
    pub move_rect_count: usize,
    pub pointer_updated: bool,
    pub force_keyframe: bool,
    pub now_us: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Push the VRAM `ID3D11Texture2D` directly to NVENC/AMF/QuickSync.
    EncodeFrame {
        activity: MonitorActivityState,
        dirty_rects: usize,
        force_idr: bool,
    },
    /// Only the hardware mouse cursor moved/changed; emit cursor sprite without encoding video.
    CursorOnly,
    /// Desktop pixels are completely static; skip video encoding (0% ASIC load).
    SkipStatic,
    /// Desktop has been static past `keepalive_interval_us`; emit lightweight keepalive packet.
    SendKeepalive,
}

pub struct DamageThrottleController {
    frame_interval_us: u64,
    keepalive_interval_us: u64,
    static_cooldown_ticks: u32,
    last_encode_us: Option<u64>,
    last_keepalive_us: u64,
    consecutive_idle_ticks: u32,
    activity: MonitorActivityState,
}

impl DamageThrottleController {
    pub fn new(target_fps: u32, keepalive_interval_ms: u64) -> Self {
        let fps = target_fps.clamp(1, 120) as u64;
        Self {
            frame_interval_us: 1_000_000 / fps,
            keepalive_interval_us: keepalive_interval_ms.max(250) * 1_000,
            static_cooldown_ticks: 10,
            last_encode_us: None,
            last_keepalive_us: 0,
            consecutive_idle_ticks: 0,
            activity: MonitorActivityState::StaticIdle,
        }
    }

    pub fn activity(&self) -> MonitorActivityState {
        self.activity
    }

    pub fn recommended_acquire_timeout_ms(&self) -> u32 {
        match self.activity {
            // Tight poll while playing 60 FPS video/media
            MonitorActivityState::ActiveMedia => 16,
            // Deeper sleep when monitor is static (code/docs) to keep CPU near 0%
            MonitorActivityState::StaticIdle => 100,
            MonitorActivityState::RecoveringAccessLost => 50,
        }
    }

    pub fn evaluate(&mut self, sample: DamageSample) -> CaptureDecision {
        let has_pixel_damage = sample.has_desktop_frame
            && (sample.total_metadata_bytes > 0
                || sample.dirty_rect_count > 0
                || sample.move_rect_count > 0
                || self.last_encode_us.is_none());

        if sample.force_keyframe {
            self.last_encode_us = Some(sample.now_us);
            self.last_keepalive_us = sample.now_us;
            self.consecutive_idle_ticks = 0;
            self.activity = MonitorActivityState::ActiveMedia;
            return CaptureDecision::EncodeFrame {
                activity: self.activity,
                dirty_rects: sample.dirty_rect_count,
                force_idr: true,
            };
        }

        if has_pixel_damage {
            self.consecutive_idle_ticks = 0;
            self.activity = MonitorActivityState::ActiveMedia;

            // Pace active media smoothly to locked 60 FPS (allow tiny 1.5ms jitter tolerance)
            if let Some(last) = self.last_encode_us {
                let elapsed = sample.now_us.saturating_sub(last);
                let pacing_floor = self.frame_interval_us.saturating_sub(1_500);
                if elapsed < pacing_floor {
                    return if sample.pointer_updated {
                        CaptureDecision::CursorOnly
                    } else {
                        CaptureDecision::SkipStatic
                    };
                }
            }

            self.last_encode_us = Some(sample.now_us);
            self.last_keepalive_us = sample.now_us;
            return CaptureDecision::EncodeFrame {
                activity: self.activity,
                dirty_rects: sample.dirty_rect_count,
                force_idr: false,
            };
        }

        // No pixel damage occurred on this frame
        self.consecutive_idle_ticks = self.consecutive_idle_ticks.saturating_add(1);
        if self.consecutive_idle_ticks >= self.static_cooldown_ticks {
            self.activity = MonitorActivityState::StaticIdle;
        }

        if sample.pointer_updated {
            return CaptureDecision::CursorOnly;
        }

        if sample.now_us.saturating_sub(self.last_keepalive_us) >= self.keepalive_interval_us {
            self.last_keepalive_us = sample.now_us;
            return CaptureDecision::SendKeepalive;
        }

        CaptureDecision::SkipStatic
    }

    pub fn notify_access_lost(&mut self) {
        self.activity = MonitorActivityState::RecoveringAccessLost;
    }

    pub fn notify_recovered(&mut self) {
        // Force the next acquired frame after ACCESS_LOST recovery to be encoded immediately
        self.last_encode_us = None;
        self.consecutive_idle_ticks = 0;
        self.activity = MonitorActivityState::ActiveMedia;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_active_media_at_locked_60fps_and_skips_static_monitors() {
        let mut ctrl = DamageThrottleController::new(60, 1000);

        // First damaged frame encodes immediately
        let d0 = ctrl.evaluate(DamageSample {
            has_desktop_frame: true,
            total_metadata_bytes: 64,
            dirty_rect_count: 2,
            move_rect_count: 0,
            pointer_updated: false,
            force_keyframe: false,
            now_us: 100_000,
        });
        assert!(matches!(d0, CaptureDecision::EncodeFrame { force_idr: false, .. }));
        assert_eq!(ctrl.activity(), MonitorActivityState::ActiveMedia);

        // Frame arriving 4 ms later is throttled to preserve 60 FPS cadence
        let d_fast = ctrl.evaluate(DamageSample {
            has_desktop_frame: true,
            total_metadata_bytes: 32,
            dirty_rect_count: 1,
            move_rect_count: 0,
            pointer_updated: false,
            force_keyframe: false,
            now_us: 104_000,
        });
        assert_eq!(d_fast, CaptureDecision::SkipStatic);

        // Frame arriving 16.6 ms later encodes smoothly
        let d_60fps = ctrl.evaluate(DamageSample {
            has_desktop_frame: true,
            total_metadata_bytes: 32,
            dirty_rect_count: 1,
            move_rect_count: 0,
            pointer_updated: false,
            force_keyframe: false,
            now_us: 116_700,
        });
        assert!(matches!(d_60fps, CaptureDecision::EncodeFrame { .. }));

        // Static monitor with 0 dirty rects and pointer motion emits CursorOnly (no video encode)
        let d_cursor = ctrl.evaluate(DamageSample {
            has_desktop_frame: false,
            total_metadata_bytes: 0,
            dirty_rect_count: 0,
            move_rect_count: 0,
            pointer_updated: true,
            force_keyframe: false,
            now_us: 130_000,
        });
        assert_eq!(d_cursor, CaptureDecision::CursorOnly);

        // After 1 second of zero damage, emits a lightweight keepalive
        let d_keepalive = ctrl.evaluate(DamageSample {
            has_desktop_frame: false,
            total_metadata_bytes: 0,
            dirty_rect_count: 0,
            move_rect_count: 0,
            pointer_updated: false,
            force_keyframe: false,
            now_us: 1_200_000,
        });
        assert_eq!(d_keepalive, CaptureDecision::SendKeepalive);
    }
}
