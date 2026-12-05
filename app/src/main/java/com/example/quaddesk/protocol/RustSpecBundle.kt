package com.example.quaddesk.protocol

data class MilestoneChecklistItem(
    val number: Int,
    val title: String,
    val hostSummary: String,
    val clientSummary: String,
    val clientReady: Boolean,
)

data class OpenXrExtensionSpec(
    val extensionName: String,
    val purpose: String,
    val required: Boolean,
)

object QuadDeskReferenceSpec {

    val openXrExtensions: List<OpenXrExtensionSpec> = listOf(
        OpenXrExtensionSpec("XR_KHR_android_create_instance", "Android OpenXR instance lifecycle & JVM binding", true),
        OpenXrExtensionSpec("XR_KHR_vulkan_enable2", "Graphics swapchain binding (Vulkan / OpenGL ES)", true),
        OpenXrExtensionSpec("XR_FB_passthrough", "Full-room color passthrough (physical desk & keyboard)", true),
        OpenXrExtensionSpec("XR_KHR_android_surface_swapchain", "Zero-copy MediaCodec Surface → XrSwapchain output", true),
        OpenXrExtensionSpec("XR_KHR_composition_layer_cylinder", "Curved ultrawide monitor cylinder projection", false),
        OpenXrExtensionSpec("XR_EXT_hand_tracking", "Pinch-to-click spatial pointer without controllers", false),
    )

    val milestones: List<MilestoneChecklistItem> = listOf(
        MilestoneChecklistItem(
            number = 1,
            title = "Single-Monitor Zero-Copy Video",
            hostSummary = "DXGI Output Duplication → D3D11 NV12 → NVENC/AMF HEVC → UDP :9942",
            clientSummary = "MediaCodec HW HEVC/AV1 Surface decode + UDP 20-byte MediaPacketHeader reassembly",
            clientReady = true,
        ),
        MilestoneChecklistItem(
            number = 2,
            title = "Multi-Monitor Arc (3–4 Virtual Displays)",
            hostSummary = "MttVDD 1080p/1440p @ 60 Hz virtual monitors + per-monitor encode workers",
            clientSummary = "HashMap<monitorId, MonitorVideoDecoder> + ergonomic spatial arc canvas",
            clientReady = true,
        ),
        MilestoneChecklistItem(
            number = 3,
            title = "Media Audio & QPC A/V Lipsync",
            hostSummary = "WASAPI Loopback 48 kHz stereo → Opus 128 kbps + QPC microsecond timestamp",
            clientSummary = "AudioTrack PERFORMANCE_MODE_LOW_LATENCY + Opus decoder + ±25 ms drift sync",
            clientReady = true,
        ),
        MilestoneChecklistItem(
            number = 4,
            title = "Pointer, Keyboard & Spatial Control",
            hostSummary = "Win32 SendInput (MOUSEEVENTF_ABSOLUTE | VIRTUALDESK) over TCP :9941",
            clientSummary = "Normalized [0..1] UV raycast pointer, key injection, distance & scale controls",
            clientReady = true,
        ),
        MilestoneChecklistItem(
            number = 5,
            title = "Dirty-Rect Idle & Curved Cylinder Layers",
            hostSummary = "DXGI dirty-rect skipping, ACCESS_LOST fast recovery, IDR-on-demand",
            clientSummary = "Auto IDR request on UDP chunk drop + Flat Quad / Curved Cylinder toggle",
            clientReady = true,
        ),
    )

    val rustWireProtocolSnippet: String = """
// QuadDesk Shared Wire Contract (crates/protocol/src/lib.rs)
// Ports: Discovery UDP 9940 | Control TCP 9941 | Media UDP 9942

pub const DISCOVERY_UDP_PORT: u16 = 9940;
pub const CONTROL_TCP_PORT: u16 = 9941;
pub const MEDIA_UDP_PORT: u16 = 9942;
pub const MTU_SAFE_PAYLOAD: usize = 1200;

// Broadcast beacon on UDP 9940:
// "QUAD_DESK_HELLO|<hostname>|9941|9942|<monitor_count>|HEVC,AV1"

#[repr(C, packed)]
#[derive(Copy, Clone, Debug)]
pub struct MediaPacketHeader {
    pub stream_type: u8,    // 0 = Video, 1 = Audio
    pub monitor_id: u8,     // 0..5 for monitors, 255 for audio
    pub flags: u8,          // bit 0: IDR keyframe, bit 1: end-of-frame
    pub reserved: u8,
    pub frame_id: u32,      // Monotonic little-endian frame counter
    pub chunk_idx: u16,     // Fragment index within frame
    pub chunk_total: u16,   // Total fragments in frame
    pub timestamp_us: u64,  // Host QPC timestamp for A/V sync
}

// TCP Port 9941 Frame: [u32 LE body_len][u8 opcode][payload...]
// Opcodes:
// 0x01 HandshakeReq  (ver:u8, codec:u8, client_udp_port:u16, max_mon:u8, opus:u8)
// 0x02 HandshakeResp (codec:u8, audio_hz:u32, ch:u8, count:u16, monitors[17B]...)
// 0x10 PointerEvent  (mon_id:u8, u:f32, v:f32, buttons:u32, scroll_y:f32)
// 0x11 KeyEvent      (keycode:u32, is_down:u8, modifiers:u32)
// 0x12 RequestIdr    (mon_id:u8)
// 0x13 LayoutUpdate  (mon_id:u8, dist:f32, yaw:f32, w:f32, h:f32, curved:u8, on:u8)
// 0x20 Ping          (client_ts_us:u64)
// 0x21 Pong          (client_ts_us:u64, host_qpc_us:u64)
""".trimIndent()
}
