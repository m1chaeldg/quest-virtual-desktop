//! Shared QuadDesk wire-protocol structs used identically by `host-windows` and `client-quest`.
//!
//! Transport ports:
//! - UDP `9940`: LAN discovery (`QUAD_DESK_HELLO` beacons & `QUAD_DESK_PROBE`)
//! - TCP `9941`: Control handshake, display topology updates, input events, IDR requests
//! - UDP `9942`: MTU-safe (`<= 1200` bytes payload) fragmented video NALs & Opus audio packets

use serde::{Deserialize, Serialize};
use thiserror::Error;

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

/// Exact 20-byte packed UDP media packet header (little-endian wire order).
#[repr(C, packed)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MediaPacketHeader {
    pub stream_type: u8,  // 0 = Video, 1 = Audio
    pub monitor_id: u8,   // 0..5 for monitors, 255 for audio
    pub flags: u8,        // bit 0: IDR keyframe, bit 1: end-of-frame
    pub reserved: u8,
    pub frame_id: u32,    // Monotonic frame counter
    pub chunk_idx: u16,   // Fragment index within frame
    pub chunk_total: u16, // Total fragments in frame
    pub timestamp_us: u64, // Host QPC microsecond timestamp for A/V sync
}

impl MediaPacketHeader {
    pub fn to_le_bytes(self) -> [u8; MEDIA_HEADER_BYTES] {
        let mut out = [0u8; MEDIA_HEADER_BYTES];
        out[0] = self.stream_type;
        out[1] = self.monitor_id;
        out[2] = self.flags;
        out[3] = self.reserved;
        out[4..8].copy_from_slice(&self.frame_id.to_le_bytes());
        out[8..10].copy_from_slice(&self.chunk_idx.to_le_bytes());
        out[10..12].copy_from_slice(&self.chunk_total.to_le_bytes());
        out[12..20].copy_from_slice(&self.timestamp_us.to_le_bytes());
        out
    }

    pub fn from_le_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < MEDIA_HEADER_BYTES {
            return Err(ProtocolError::PacketTooShort {
                expected: MEDIA_HEADER_BYTES,
                actual: bytes.len(),
            });
        }
        Ok(Self {
            stream_type: bytes[0],
            monitor_id: bytes[1],
            flags: bytes[2],
            reserved: bytes[3],
            frame_id: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            chunk_idx: u16::from_le_bytes([bytes[8], bytes[9]]),
            chunk_total: u16::from_le_bytes([bytes[10], bytes[11]]),
            timestamp_us: u64::from_le_bytes([
                bytes[12], bytes[13], bytes[14], bytes[15],
                bytes[16], bytes[17], bytes[18], bytes[19],
            ]),
        })
    }

    pub fn is_idr_keyframe(&self) -> bool {
        (self.flags & FLAG_IDR_KEYFRAME) != 0
    }

    pub fn is_end_of_frame(&self) -> bool {
        (self.flags & FLAG_END_OF_FRAME) != 0
    }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ControlMessage {
    HandshakeRequest {
        preferred_codec: VideoCodec,
        client_udp_port: u16,
        max_monitors: u8,
        audio_opus_enabled: bool,
    },
    HandshakeResponse {
        negotiated_codec: VideoCodec,
        audio_sample_rate_hz: u32,
        audio_channels: u8,
        topology: DisplayTopologySnapshot,
        initial_layout: Vec<SpatialQuadLayout>,
    },
    TopologyChanged {
        topology: DisplayTopologySnapshot,
    },
    CursorPose(CursorPoseUpdate),
    CursorShape(CursorShapeUpdate),
    MonitorKeepalive {
        monitor_id: u8,
        activity: MonitorActivityState,
        timestamp_us: u64,
    },
    PointerEvent {
        monitor_id: u8,
        u: f32,
        v: f32,
        buttons_mask: u32,
        scroll_delta_y: f32,
    },
    KeyEvent {
        vk_code: u32,
        is_down: bool,
        modifiers_mask: u32,
    },
    RequestKeyframe {
        monitor_id: u8,
    },
    Ping {
        client_timestamp_us: u64,
    },
    Pong {
        client_timestamp_us: u64,
        host_qpc_us: u64,
    },
}

impl ControlMessage {
    /// Length-prefixed (`u32` little-endian) bincode frame for TCP port 9941.
    pub fn encode_framed(&self) -> Result<Vec<u8>, ProtocolError> {
        let payload = bincode::serialize(self)?;
        let len = payload.len() as u32;
        let mut out = Vec::with_capacity(4 + payload.len());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode_body(body: &[u8]) -> Result<Self, ProtocolError> {
        Ok(bincode::deserialize(body)?)
    }
}

/// Broadcast beacon payload sent by `host-windows` on UDP port 9940.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryBeacon {
    pub hostname: String,
    pub control_port: u16,
    pub media_port: u16,
    pub monitor_count: u8,
    pub codecs: Vec<VideoCodec>,
}

impl DiscoveryBeacon {
    pub fn format_wire(&self) -> String {
        let codec_list = self
            .codecs
            .iter()
            .map(|c| match c {
                VideoCodec::Hevc => "HEVC",
                VideoCodec::Av1 => "AV1",
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{}|{}|{}|{}|{}|{}",
            DISCOVERY_MAGIC,
            self.hostname,
            self.control_port,
            self.media_port,
            self.monitor_count,
            codec_list
        )
    }

    pub fn parse_wire(text: &str) -> Result<Self, ProtocolError> {
        let parts: Vec<&str> = text.trim().split('|').collect();
        if parts.first().copied() != Some(DISCOVERY_MAGIC) || parts.len() < 6 {
            return Err(ProtocolError::InvalidBeacon);
        }
        let codecs = parts[5]
            .split(',')
            .filter_map(|t| match t.trim().to_ascii_uppercase().as_str() {
                "HEVC" | "H265" => Some(VideoCodec::Hevc),
                "AV1" | "AV01" => Some(VideoCodec::Av1),
                _ => None,
            })
            .collect();
        Ok(Self {
            hostname: parts[1].to_string(),
            control_port: parts[2].parse().unwrap_or(CONTROL_TCP_PORT),
            media_port: parts[3].parse().unwrap_or(MEDIA_UDP_PORT),
            monitor_count: parts[4].parse().unwrap_or(1),
            codecs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_packet_header_is_exactly_20_bytes() {
        assert_eq!(core::mem::size_of::<MediaPacketHeader>(), MEDIA_HEADER_BYTES);
        let h = MediaPacketHeader {
            stream_type: STREAM_TYPE_VIDEO,
            monitor_id: 2,
            flags: FLAG_IDR_KEYFRAME | FLAG_END_OF_FRAME,
            reserved: 0,
            frame_id: 9001,
            chunk_idx: 1,
            chunk_total: 4,
            timestamp_us: 123_456_789_012,
        };
        let raw = h.to_le_bytes();
        let decoded = MediaPacketHeader::from_le_bytes(&raw).unwrap();
        assert_eq!(decoded, h);
    }

    #[test]
    fn discovery_beacon_round_trips() {
        let beacon = DiscoveryBeacon {
            hostname: "WIN11-DESK".to_string(),
            control_port: CONTROL_TCP_PORT,
            media_port: MEDIA_UDP_PORT,
            monitor_count: 4,
            codecs: vec![VideoCodec::Hevc, VideoCodec::Av1],
        };
        let wire = beacon.format_wire();
        assert_eq!(DiscoveryBeacon::parse_wire(&wire).unwrap(), beacon);
    }
}
