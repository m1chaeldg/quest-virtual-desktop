pub mod cursor;
pub mod damage;
pub mod duplicator;
pub mod manager;

use quad_desk_protocol::{CursorPoseUpdate, CursorShapeUpdate, MonitorActivityState};

use crate::capture::duplicator::GpuCapturedFrame;

/// Events emitted from per-monitor DXGI Desktop Duplication capture threads
/// toward the hardware encoder (Section C) and TCP control channel.
pub enum CaptureEvent {
    /// Zero-copy VRAM `ID3D11Texture2D` ready for D3D11 NV12 conversion + NVENC/AMF/QuickSync.
    GpuFrame {
        frame: GpuCapturedFrame,
        force_idr: bool,
        dirty_rects: usize,
    },
    /// Lightweight hardware cursor position update (sub-10ms latency, no video encode).
    CursorPose(CursorPoseUpdate),
    /// Hardware cursor bitmap shape update (emitted only when OS cursor shape changes).
    CursorShape(CursorShapeUpdate),
    /// Periodic keepalive emitted when a monitor is static (code/docs) with zero dirty rects.
    StaticKeepalive {
        monitor_id: u8,
        activity: MonitorActivityState,
        timestamp_us: u64,
    },
    /// Emitted when `DXGI_ERROR_ACCESS_LOST` recovered quickly on the existing `ID3D11Device`.
    FastRecovered {
        monitor_id: u8,
        recovery_count: u64,
    },
    /// Emitted when monitor dimensions/format changed during recovery and needs full respawn.
    GeometryChanged {
        monitor_id: u8,
        device_name: String,
    },
}
