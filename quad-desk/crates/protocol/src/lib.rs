//! Shared QuadDesk wire-protocol crate (`quad-desk-protocol`) used identically by
//! `host-windows` and `client-quest`.
//!
//! Transport layout over local 5 GHz / 6 GHz Wi-Fi + Ethernet:
//! - **Discovery (UDP port `9940` / mDNS):** `QUAD_DESK_HELLO` with hostname, IP, and monitor count
//! - **Control & Input (TCP port `9941`):** Codec/monitor/layout handshake, `PointerEvent`,
//!   `KeyEvent`, `RequestKeyframe(monitor_id)`, RTT `Ping`/`Pong`
//! - **Video & Audio Streams (UDP port `9942`):** MTU-safe (`<= 1200` bytes payload) fragments
//!   prefixed by the exact 20-byte packed `MediaPacketHeader`

pub mod auth;
pub mod control;
pub mod crypto;
pub mod discovery;
pub mod media;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::auth::{
    compute_pin_proof, compute_token_proof, constant_time_eq_32, from_hex, hmac_sha256, sha256,
    to_hex, HMAC_SHA256_BYTES, PAIR_NONCE_BYTES, PAIR_TOKEN_BYTES,
};
pub use crate::control::{
    build_default_arc_layout, handshake_monitors_from_topology, read_length_prefixed_body,
    write_all_flush, CompactControlPacket, ControlMessage, HandshakeMonitorInfo, PairStatus,
    MAX_CLIPBOARD_BYTES,
};
pub use crate::crypto::{
    fill_os_random, hkdf_expand, hkdf_extract, EphemeralP256KeyPair, KeyExchangePayload,
    MediaCipher, SessionCipher, UdpReplayWindow, MEDIA_ENCRYPTED_MAGIC, OP_ENCRYPTED_FRAME,
    OP_KEY_EXCHANGE,
};
pub use crate::discovery::{DiscoveryBeacon, MDNS_SERVICE_TYPE};
pub use crate::media::{
    fragment_video_nal, pack_audio_opus, FrameReassembler, MediaPacketHeader, ReassembledFrame,
    ReassemblyOutcome,
};

pub const DISCOVERY_UDP_PORT: u16 = 9940;
pub const CONTROL_TCP_PORT: u16 = 9941;
pub const MEDIA_UDP_PORT: u16 = 9942;
pub const MTU_SAFE_PAYLOAD_BYTES: usize = 1200;
pub const MEDIA_HEADER_BYTES: usize = 20;

pub const DISCOVERY_MAGIC: &str = "QUAD_DESK_HELLO";
pub const DISCOVERY_PROBE: &str = "QUAD_DESK_PROBE";

pub const STREAM_TYPE_VIDEO: u8 = 0;
pub const STREAM_TYPE_AUDIO: u8 = 1;
pub const AUDIO_MONITOR_ID: u8 = 255;

pub const FLAG_IDR_KEYFRAME: u8 = 1 << 0;
pub const FLAG_END_OF_FRAME: u8 = 1 << 1;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("packet too short: expected at least {expected} bytes, got {actual}")]
    PacketTooShort { expected: usize, actual: usize },
    #[error("control message serialization failed: {0}")]
    Serialization(#[from] bincode::Error),
    #[error("invalid discovery beacon format")]
    InvalidBeacon,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    Hevc,
    Av1,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorDepth {
    Sdr8Bit,
    Hdr10Bit,
}

/// Desktop bounding rectangle in Windows virtual screen coordinates.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl MonitorRect {
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }
}

/// Complete active display descriptor enumerated from DXGI `IDXGIOutput`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorDescriptor {
    pub monitor_id: u8,
    pub adapter_index: u32,
    pub output_index: u32,
    pub adapter_luid: u64,
    pub adapter_name: String,
    pub device_name: String,
    pub rect: MonitorRect,
    pub refresh_hz: u16,
    pub color_depth: ColorDepth,
    pub is_primary: bool,
    pub is_virtual_display: bool,
}

/// Union bounding box of the entire Windows virtual desktop (`SM_*VIRTUALSCREEN`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDesktopBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Immutable topology snapshot emitted at host startup and on every `WM_DISPLAYCHANGE`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayTopologySnapshot {
    pub generation: u64,
    pub virtual_desktop: VirtualDesktopBounds,
    pub monitors: Vec<MonitorDescriptor>,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpatialQuadLayout {
    pub monitor_id: u8,
    pub distance_m: f32,
    pub yaw_deg: f32,
    pub width_m: f32,
    pub height_m: f32,
    pub curved_cylinder: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShapeType {
    Monochrome,
    ColorBgra32,
    MaskedColorBgra32,
}

/// Lightweight pointer pose event emitted at sub-10ms latency without forcing a video encode.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPoseUpdate {
    pub monitor_id: u8,
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub timestamp_us: u64,
}

/// Hardware cursor bitmap sprite sent only when the OS cursor shape changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorShapeUpdate {
    pub monitor_id: u8,
    pub shape_type: CursorShapeType,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub hot_spot_x: u32,
    pub hot_spot_y: u32,
    pub pixels: Vec<u8>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorActivityState {
    ActiveMedia,
    StaticIdle,
    RecoveringAccessLost,
}
