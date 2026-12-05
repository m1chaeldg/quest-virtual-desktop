//! Meta Quest 3 native OpenXR client library (`cdylib`) built directly with `openxr` (0.22+),
//! `ndk`, and `android-activity` — zero Unity or Unreal engine overhead.
//!
//! Shares identical wire-protocol structs, TCP control framing, UDP discovery, and MTU frame
//! reassembly from `quad-desk-protocol` with `host-windows`.
//!
//! - **Section 4A (`xr`):** `XR_KHR_android_create_instance`, `XR_KHR_vulkan_enable2` /
//!   `XR_KHR_opengl_es_enable`, `XR_FB_passthrough`, `XR_KHR_android_surface_swapchain`,
//!   minimal headless Vulkan2 `QuestVulkanSession`, and optional cylinder + hand tracking.
//! - **Section 4B (`video`):** Zero-copy `xrCreateSwapchainAndroidSurfaceKHR` →
//!   `ANativeWindow_fromSurface` → `AMediaCodec` (`video/hevc` / `video/av01`) →
//!   `AMediaCodec_releaseOutputBuffer(..., true)` direct to OpenXR swapchain Surface.
//! - **Section 4C (`compositor`):** Painter's Algorithm `xrWaitFrame → xrBeginFrame → xrEndFrame`
//!   layer stack: Layer 0 `XrCompositionLayerPassthroughFB`, Layers 1..N
//!   `XrCompositionLayerQuad` / `XrCompositionLayerCylinderKHR`, optional Layer N+1
//!   `XrCompositionLayerProjection` minimal laser/grab-handle overlay.
//! - **Section 4D (`audio`):** Dedicated `oboe` (`AAudio`) `PerformanceMode::LowLatency` thread,
//!   Opus 48 kHz stereo decoder with PLC, 20–40 ms jitter buffer, and ±25 ms A/V drift correction.
//! - **Section 4E (`interaction`):** OpenXR Touch controller `XrSpaceLocation` aim raycasting,
//!   `[0.0..1.0]` UV `PointerEvent` TCP `:9941` dispatch, Grip 6-DoF monitor repositioning, and
//!   thumbstick up/down `XrExtent2Df` scaling.
//! - **Milestone 1 & 2 (`net` + `runtime`):** End-to-end single-monitor (`SingleMonitorQuestRuntime`)
//!   and multi-monitor (`MultiMonitorQuestRuntime` backed by `HashMap<u8, MonitorStream>`) zero-copy
//!   HEVC/AV1 streaming for 3–4 independent MttVDD virtual displays floating in an arc.

#[cfg(target_os = "android")]
pub mod android_entry;
pub mod audio;
pub mod compositor;
pub mod error;
pub mod interaction;
pub mod net;
pub mod runtime;
pub mod update;
pub mod video;
pub mod xr;

#[cfg(target_os = "android")]
pub use crate::audio::OboeAudioPlayer;
pub use crate::audio::{
    AudioJitterBuffer, AudioPlaybackConfig, AudioSyncMetrics, AvClockAnchor, DecodedAudioChunk,
    OpusUdpDecoder,
};
pub use crate::compositor::{
    arc_cylinder_pose, arc_quad_pose, build_minimal_overlay_triangles,
    build_monitor_composition_layer, build_passthrough_composition_layer, BlendModePreference,
    CompositorFrameLoop, CompositorLayerStack, FrameTickResult, LaserRaySpec,
    MonitorCompositionLayer, MonitorLayerSurface, OverlayVertex, ProjectionOverlayLayer,
    QuestPassthrough,
};
pub use crate::error::ClientError;
pub use crate::interaction::{
    aim_ray_from_location, aim_ray_from_pose, android_keycode_to_win32_code,
    build_key_event_packet, encode_modifiers_mask, intersect_ray_with_cylinder,
    intersect_ray_with_quad, is_space_location_valid, raycast_monitors, ControllerFrameInput,
    InteractionFrameOutput, ManagedMonitor, MonitorRayHit, NegotiatedHostSession,
    QuestControlClient, QuestControllerActions, RaycastQuadTarget, SpatialWindowManager,
    KEY_MOD_ALT, KEY_MOD_CTRL, KEY_MOD_META, KEY_MOD_SHIFT, MAX_MONITOR_WIDTH_M,
    MAX_RAYCAST_DISTANCE_M, MIN_MONITOR_WIDTH_M, MOUSE_BUTTON_LEFT_BIT, MOUSE_BUTTON_MIDDLE_BIT,
    MOUSE_BUTTON_RIGHT_BIT,
};
pub use crate::net::{discover_windows_host, parse_beacon_to_endpoint, DiscoveredHostEndpoint};
#[cfg(target_os = "android")]
pub use crate::runtime::{MultiMonitorQuestRuntime, SingleMonitorQuestRuntime};
pub use crate::runtime::{
    resolve_arc_layouts, MonitorStream, MonitorStreamTable, DEFAULT_MAX_VIRTUAL_MONITORS,
};
pub use crate::update::{
    evaluate_releases_json, filter_releases_by_channel, is_release_newer, normalize_repo_slug,
    select_newest_release, GitHubRelease, GitHubReleaseAsset, QuestUpdateChannel,
    QuestUpdateConfig, QuestUpdateOutcome, SemVer, UPDATE_CONFIG_FILENAME, UPDATE_STATUS_FILENAME,
};
pub use crate::video::{
    codec_mime_type, MonitorDecodeMetrics, MonitorDecodeSpec, MonitorVideoPipeline,
    MultiMonitorDecodeManager, VideoDecodeSink, VideoIngressAction,
};
#[cfg(target_os = "android")]
pub use crate::video::{
    AndroidSurfaceSwapchain, DecodeDrainResult, ZeroCopyMediaCodecDecoder, ZeroCopyMonitorSurface,
};
pub use crate::xr::{
    negotiate_extensions, AvailableExtensions, ExtensionPolicy, GraphicsBackend,
    GraphicsPreference, NegotiatedExtensions, QuestRuntimeCapabilities, QuestXrConfig,
    QuestXrInstance, OPTIONAL_OPENXR_EXTENSIONS, REQUIRED_OPENXR_EXTENSIONS,
};
#[cfg(target_os = "android")]
pub use crate::xr::{QuestVulkanSession, SessionEventOutcome};

pub use quad_desk_protocol::{
    build_default_arc_layout, handshake_monitors_from_topology, CompactControlPacket,
    ControlMessage, DiscoveryBeacon, DisplayTopologySnapshot, FrameReassembler,
    HandshakeMonitorInfo, MediaPacketHeader, MonitorDescriptor, ReassembledFrame,
    ReassemblyOutcome, SpatialQuadLayout, VideoCodec, CONTROL_TCP_PORT, DISCOVERY_UDP_PORT,
    MDNS_SERVICE_TYPE, MEDIA_UDP_PORT,
};

/// Builds a default ergonomic curved arc layout from a `DisplayTopologySnapshot` received
/// during the TCP `:9941` handshake or on a `WM_DISPLAYCHANGE` `TopologyChanged` event.
pub fn build_arc_layout(topology: &DisplayTopologySnapshot) -> Vec<SpatialQuadLayout> {
    let monitors = handshake_monitors_from_topology(topology);
    build_default_arc_layout(&monitors)
}
