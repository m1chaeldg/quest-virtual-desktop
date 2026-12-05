//! Multi-monitor DXGI Desktop Duplication Thread Manager (`CaptureManager`).
//!
//! Spawns one dedicated capture thread per active `MonitorDescriptor` and reacts incrementally
//! to `WM_DISPLAYCHANGE` `TopologyDiff` events so unchanged monitors never drop a frame.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use quad_desk_protocol::{DisplayTopologySnapshot, MonitorActivityState, MonitorDescriptor};
use tracing::{error, info, warn};

use crate::capture::cursor::CursorMode;
use crate::capture::damage::{
    AccessLostRecoveryAction, AccessLostRecoveryPolicy, CaptureDecision, DamageSample,
    DamageThrottleController,
};
use crate::capture::duplicator::MonitorDuplicator;
use crate::capture::CaptureEvent;
use crate::clock::qpc_now_us;
use crate::display::topology::TopologyDiff;
use crate::error::HostError;

#[derive(Copy, Clone, Debug)]
pub struct CaptureConfig {
    pub target_fps: u32,
    pub static_keepalive_ms: u64,
    pub cursor_mode: CursorMode,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            target_fps: 60,
            static_keepalive_ms: 1000,
            cursor_mode: CursorMode::SeparateSprite,
        }
    }
}

/// Lock-free atomic telemetry counters updated by each monitor capture thread.
#[derive(Default)]
pub struct MonitorCaptureStats {
    pub frames_encoded: AtomicU64,
    pub frames_skipped_static: AtomicU64,
    pub cursor_only_updates: AtomicU64,
    pub keepalives_sent: AtomicU64,
    pub access_lost_fast_recoveries: AtomicU64,
}

#[derive(Copy, Clone, Debug)]
pub struct MonitorStatsSnapshot {
    pub monitor_id: u8,
    pub frames_encoded: u64,
    pub frames_skipped_static: u64,
    pub cursor_only_updates: u64,
    pub keepalives_sent: u64,
    pub access_lost_fast_recoveries: u64,
}

pub struct MonitorStreamWorker {
    monitor: MonitorDescriptor,
    stop_flag: Arc<AtomicBool>,
    idr_requested: Arc<AtomicBool>,
    stats: Arc<MonitorCaptureStats>,
    join_handle: Option<JoinHandle<()>>,
}

impl MonitorStreamWorker {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MonitorStreamWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct CaptureManager {
    config: CaptureConfig,
    event_tx: SyncSender<CaptureEvent>,
    workers: HashMap<u8, MonitorStreamWorker>,
}

impl CaptureManager {
    pub fn new(config: CaptureConfig) -> (Self, Receiver<CaptureEvent>) {
        // Bounded channel sized for 4 concurrent 60 FPS virtual monitors without unbounded queuing
        let (event_tx, event_rx) = mpsc::sync_channel::<CaptureEvent>(32);
        (
            Self {
                config,
                event_tx,
                workers: HashMap::new(),
            },
            event_rx,
        )
    }

    /// Starts one dedicated zero-copy DXGI capture thread per active monitor in `snapshot`.
    pub fn start_all(
        &mut self,
        snapshot: &DisplayTopologySnapshot,
        only_monitor_id: Option<u8>,
    ) -> Result<(), HostError> {
        for monitor in &snapshot.monitors {
            if let Some(target) = only_monitor_id {
                if monitor.monitor_id != target {
                    continue;
                }
            }
            self.spawn_worker(monitor.clone())?;
        }
        Ok(())
    }

    /// Applies an incremental `WM_DISPLAYCHANGE` diff without disturbing unchanged monitors.
    pub fn apply_topology_update(
        &mut self,
        snapshot: &DisplayTopologySnapshot,
        diff: &TopologyDiff,
        only_monitor_id: Option<u8>,
    ) {
        for removed_device in &diff.removed_devices {
            let removed_id = self
                .workers
                .iter()
                .find(|(_, w)| &w.monitor.device_name == removed_device)
                .map(|(&id, _)| id);
            if let Some(id) = removed_id {
                if let Some(mut worker) = self.workers.remove(&id) {
                    info!(monitor_id = id, device = %removed_device, "Stopping capture thread for removed monitor");
                    worker.stop();
                }
            }
        }

        for changed in &diff.geometry_changed {
            let existing_id = self
                .workers
                .iter()
                .find(|(_, w)| w.monitor.device_name == changed.device_name)
                .map(|(&id, _)| id);
            if let Some(id) = existing_id {
                if let Some(mut worker) = self.workers.remove(&id) {
                    info!(
                        monitor_id = id,
                        device = %changed.device_name,
                        "Restarting capture thread after monitor geometry/format change"
                    );
                    worker.stop();
                }
            }
            if only_monitor_id.map_or(true, |id| id == changed.monitor_id) {
                if let Err(e) = self.spawn_worker(changed.clone()) {
                    error!(device = %changed.device_name, "Failed to restart worker: {e}");
                }
            }
        }

        for added in &diff.added {
            if only_monitor_id.map_or(true, |id| id == added.monitor_id) {
                if let Err(e) = self.spawn_worker(added.clone()) {
                    error!(device = %added.device_name, "Failed to spawn worker for added monitor: {e}");
                }
            }
        }

        // Re-key any surviving workers if Windows shifted monitor_id indices after hot-plug
        let mut rekeyed: HashMap<u8, MonitorStreamWorker> = HashMap::with_capacity(self.workers.len());
        for (_, mut worker) in self.workers.drain() {
            if let Some(updated) = snapshot
                .monitors
                .iter()
                .find(|m| m.device_name == worker.monitor.device_name)
            {
                worker.monitor.monitor_id = updated.monitor_id;
            }
            rekeyed.insert(worker.monitor.monitor_id, worker);
        }
        self.workers = rekeyed;
    }

    /// O(1) immediate IDR keyframe trigger for `monitor_id` (e.g. after UDP packet drop).
    pub fn request_idr(&self, monitor_id: u8) {
        if let Some(worker) = self.workers.get(&monitor_id) {
            worker.idr_requested.store(true, Ordering::Release);
        }
    }

    pub fn active_monitor_count(&self) -> usize {
        self.workers.len()
    }

    pub fn stats_snapshot(&self) -> Vec<MonitorStatsSnapshot> {
        let mut out: Vec<_> = self
            .workers
            .iter()
            .map(|(&monitor_id, w)| MonitorStatsSnapshot {
                monitor_id,
                frames_encoded: w.stats.frames_encoded.load(Ordering::Relaxed),
                frames_skipped_static: w.stats.frames_skipped_static.load(Ordering::Relaxed),
                cursor_only_updates: w.stats.cursor_only_updates.load(Ordering::Relaxed),
                keepalives_sent: w.stats.keepalives_sent.load(Ordering::Relaxed),
                access_lost_fast_recoveries: w
                    .stats
                    .access_lost_fast_recoveries
                    .load(Ordering::Relaxed),
            })
            .collect();
        out.sort_by_key(|s| s.monitor_id);
        out
    }

    pub fn stop_all(&mut self) {
        for (_, mut worker) in self.workers.drain() {
            worker.stop();
        }
    }

    fn spawn_worker(&mut self, monitor: MonitorDescriptor) -> Result<(), HostError> {
        let monitor_id = monitor.monitor_id;
        if let Some(mut existing) = self.workers.remove(&monitor_id) {
            existing.stop();
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let idr_requested = Arc::new(AtomicBool::new(true)); // First frame is always IDR
        let stats = Arc::new(MonitorCaptureStats::default());

        let worker_stop = Arc::clone(&stop_flag);
        let worker_idr = Arc::clone(&idr_requested);
        let worker_stats = Arc::clone(&stats);
        let tx = self.event_tx.clone();
        let cfg = self.config;
        let mon_clone = monitor.clone();
        let thread_name = format!("quaddesk-cap-m{monitor_id}");

        let join_handle = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                run_monitor_capture_loop(
                    mon_clone,
                    cfg,
                    worker_stop,
                    worker_idr,
                    worker_stats,
                    tx,
                );
            })
            .map_err(|e| HostError::Win32(format!("spawn capture thread: {e}")))?;

        info!(
            monitor_id,
            device = %monitor.device_name,
            rect = %format!("{}x{}@({},{})", monitor.rect.width, monitor.rect.height, monitor.rect.x, monitor.rect.y),
            "Spawned dedicated zero-copy DXGI capture thread"
        );

        self.workers.insert(
            monitor_id,
            MonitorStreamWorker {
                monitor,
                stop_flag,
                idr_requested,
                stats,
                join_handle: Some(join_handle),
            },
        );
        Ok(())
    }
}

fn run_monitor_capture_loop(
    monitor: MonitorDescriptor,
    config: CaptureConfig,
    stop_flag: Arc<AtomicBool>,
    idr_requested: Arc<AtomicBool>,
    stats: Arc<MonitorCaptureStats>,
    tx: SyncSender<CaptureEvent>,
) {
    let mut duplicator = match MonitorDuplicator::new(monitor.clone()) {
        Ok(d) => d,
        Err(e) => {
            error!(
                monitor_id = monitor.monitor_id,
                device = %monitor.device_name,
                "Failed to initialize DXGI OutputDuplication: {e}"
            );
            return;
        }
    };

    let mut throttle = DamageThrottleController::new(config.target_fps, config.static_keepalive_ms);
    let mut recovery_policy = AccessLostRecoveryPolicy::new();

    while !stop_flag.load(Ordering::Acquire) {
        let timeout_ms = throttle.recommended_acquire_timeout_ms();

        match duplicator.acquire_frame(timeout_ms) {
            Ok(Some(captured)) => {
                recovery_policy.record_recovered();
                // Emit lightweight hardware cursor updates immediately for sub-10ms pointer latency
                let pointer_updated =
                    captured.meta.cursor.pose.is_some() || captured.meta.cursor.shape.is_some();

                if config.cursor_mode == CursorMode::SeparateSprite {
                    if let Some(shape) = captured.meta.cursor.shape.clone() {
                        let _ = tx.try_send(CaptureEvent::CursorShape(shape));
                    }
                    if let Some(pose) = captured.meta.cursor.pose {
                        let _ = tx.try_send(CaptureEvent::CursorPose(pose));
                    }
                }

                let force_keyframe = idr_requested.swap(false, Ordering::AcqRel);
                let sample = DamageSample {
                    has_desktop_frame: captured.meta.has_desktop_frame,
                    total_metadata_bytes: captured.meta.total_metadata_bytes,
                    dirty_rect_count: captured.meta.dirty_rect_count,
                    move_rect_count: captured.meta.move_rect_count,
                    pointer_updated,
                    force_keyframe,
                    now_us: captured.meta.timestamp_us,
                };

                match throttle.evaluate(sample) {
                    CaptureDecision::EncodeFrame {
                        dirty_rects,
                        force_idr,
                        ..
                    } => {
                        stats.frames_encoded.fetch_add(1, Ordering::Relaxed);
                        if tx
                            .try_send(CaptureEvent::GpuFrame {
                                frame: captured,
                                force_idr,
                                dirty_rects,
                            })
                            .is_err()
                        {
                            // Encoder backpressure: drop frame cleanly to stay low-latency
                            stats.frames_skipped_static.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    CaptureDecision::CursorOnly => {
                        stats.cursor_only_updates.fetch_add(1, Ordering::Relaxed);
                    }
                    CaptureDecision::SkipStatic => {
                        stats.frames_skipped_static.fetch_add(1, Ordering::Relaxed);
                    }
                    CaptureDecision::SendKeepalive => {
                        stats.keepalives_sent.fetch_add(1, Ordering::Relaxed);
                        let _ = tx.try_send(CaptureEvent::StaticKeepalive {
                            monitor_id: monitor.monitor_id,
                            activity: throttle.activity(),
                            timestamp_us: captured.meta.timestamp_us,
                        });
                    }
                }
            }

            Ok(None) => {
                // DXGI_ERROR_WAIT_TIMEOUT: screen is completely idle -> 0% encode load
                recovery_policy.record_recovered();
                let now_us = qpc_now_us();

                // If a Quest client just connected or requested an IDR while this monitor is static,
                // re-encode the cached resident VRAM texture immediately without waiting for pixels to move.
                if idr_requested.load(Ordering::Acquire) {
                    if let Some(cached_frame) = duplicator.clone_last_vram_frame() {
                        idr_requested.store(false, Ordering::Release);
                        stats.frames_encoded.fetch_add(1, Ordering::Relaxed);
                        let _ = tx.try_send(CaptureEvent::GpuFrame {
                            frame: cached_frame,
                            force_idr: true,
                            dirty_rects: 0,
                        });
                        continue;
                    }
                }

                let decision = throttle.evaluate(DamageSample {
                    has_desktop_frame: false,
                    total_metadata_bytes: 0,
                    dirty_rect_count: 0,
                    move_rect_count: 0,
                    pointer_updated: false,
                    force_keyframe: false,
                    now_us,
                });
                if matches!(decision, CaptureDecision::SendKeepalive) {
                    stats.keepalives_sent.fetch_add(1, Ordering::Relaxed);
                    let _ = tx.try_send(CaptureEvent::StaticKeepalive {
                        monitor_id: monitor.monitor_id,
                        activity: MonitorActivityState::StaticIdle,
                        timestamp_us: now_us,
                    });
                } else {
                    stats.frames_skipped_static.fetch_add(1, Ordering::Relaxed);
                }
            }

            Err(HostError::AccessLost) => {
                throttle.notify_access_lost();
                let action = recovery_policy.next_action();
                let recovery_res = match action {
                    AccessLostRecoveryAction::FastReopenDuplication { backoff_ms } => {
                        warn!(
                            monitor_id = monitor.monitor_id,
                            device = %monitor.device_name,
                            backoff_ms,
                            "DXGI_ERROR_ACCESS_LOST — fast duplication recovery on existing ID3D11Device"
                        );
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        duplicator.recover_fast()
                    }
                    AccessLostRecoveryAction::RebuildDeviceAndDuplicator { backoff_ms } => {
                        warn!(
                            monitor_id = monitor.monitor_id,
                            device = %monitor.device_name,
                            backoff_ms,
                            "DXGI_ERROR_ACCESS_LOST persisted — rebuilding ID3D11Device + OutputDuplication"
                        );
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        MonitorDuplicator::new(monitor.clone()).map(|new_dup| {
                            duplicator = new_dup;
                        })
                    }
                };

                match recovery_res {
                    Ok(()) => {
                        recovery_policy.record_recovered();
                        let count = stats
                            .access_lost_fast_recoveries
                            .fetch_add(1, Ordering::Relaxed)
                            + 1;
                        throttle.notify_recovered();
                        idr_requested.store(true, Ordering::Release);
                        info!(
                            monitor_id = monitor.monitor_id,
                            recovery_count = count,
                            "Automatic DXGI_ERROR_ACCESS_LOST recovery succeeded; IDR keyframe queued"
                        );
                        let _ = tx.try_send(CaptureEvent::FastRecovered {
                            monitor_id: monitor.monitor_id,
                            recovery_count: count,
                        });
                    }
                    Err(HostError::GeometryChanged { .. }) => {
                        warn!(
                            monitor_id = monitor.monitor_id,
                            device = %monitor.device_name,
                            "Output geometry changed during ACCESS_LOST; signaling worker respawn"
                        );
                        let _ = tx.try_send(CaptureEvent::GeometryChanged {
                            monitor_id: monitor.monitor_id,
                            device_name: monitor.device_name.clone(),
                        });
                        break;
                    }
                    Err(e) => {
                        warn!(
                            monitor_id = monitor.monitor_id,
                            "ACCESS_LOST recovery attempt deferred (UAC/Lock Screen?): {e}"
                        );
                    }
                }
            }

            Err(e) => {
                error!(
                    monitor_id = monitor.monitor_id,
                    "Unexpected DXGI duplication error: {e}"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    info!(
        monitor_id = monitor.monitor_id,
        device = %monitor.device_name,
        "Monitor capture thread exited cleanly"
    );
}
