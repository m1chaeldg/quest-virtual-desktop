//! Meta Quest 3 native OpenXR client library (`cdylib`) sharing identical wire-protocol
//! structs from `quad-desk-protocol` with `host-windows`.
//!
//! Planned runtime stack:
//! - `XR_KHR_android_create_instance` + `XR_KHR_vulkan_enable2`
//! - `XR_FB_passthrough` (full-room color passthrough)
//! - `XR_KHR_android_surface_swapchain` + `AMediaCodec` zero-copy HEVC/AV1 decode
//! - `oboe` / `AAudio` low-latency Opus audio playback

pub use quad_desk_protocol::{
    ControlMessage, DisplayTopologySnapshot, MediaPacketHeader, MonitorDescriptor,
    SpatialQuadLayout, VideoCodec, CONTROL_TCP_PORT, DISCOVERY_UDP_PORT, MEDIA_UDP_PORT,
};

/// Required OpenXR extensions enabled during `xrCreateInstance`.
pub const REQUIRED_OPENXR_EXTENSIONS: &[&str] = &[
    "XR_KHR_android_create_instance",
    "XR_KHR_vulkan_enable2",
    "XR_FB_passthrough",
    "XR_KHR_android_surface_swapchain",
];

/// Optional OpenXR extensions for curved ultrawide displays and hand-tracking raycast input.
pub const OPTIONAL_OPENXR_EXTENSIONS: &[&str] = &[
    "XR_KHR_composition_layer_cylinder",
    "XR_EXT_hand_tracking",
];

/// Builds a default ergonomic curved arc layout from a `DisplayTopologySnapshot` received
/// during the TCP `:9941` handshake or on a `WM_DISPLAYCHANGE` `TopologyChanged` event.
pub fn build_arc_layout(topology: &DisplayTopologySnapshot) -> Vec<SpatialQuadLayout> {
    let count = topology.monitors.len();
    let yaws: &[f32] = match count {
        0 | 1 => &[0.0],
        2 => &[-22.0, 22.0],
        3 => &[-34.0, 0.0, 34.0],
        _ => &[-46.0, -15.0, 15.0, 46.0],
    };

    topology
        .monitors
        .iter()
        .enumerate()
        .map(|(idx, mon)| {
            let aspect = (mon.rect.height as f32 / mon.rect.width.max(1) as f32).clamp(0.35, 1.0);
            let width_m = 1.20;
            SpatialQuadLayout {
                monitor_id: mon.monitor_id,
                distance_m: 1.30,
                yaw_deg: *yaws.get(idx).unwrap_or(&0.0),
                width_m,
                height_m: width_m * aspect,
                curved_cylinder: false,
            }
        })
        .collect()
}
