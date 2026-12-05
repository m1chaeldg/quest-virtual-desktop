//! TCP Port `9941` Control & Input Channel framing shared by `host-windows`, `client-quest`,
//! and the Android Kotlin client.
//!
//! Compact binary frame layout: `[u32 LE body_len][u8 opcode][payload...]`
//! - Handshake negotiates codec (`HEVC`/`AV1`), monitor list `(monitor_id, width, height, refresh_hz)`,
//!   and initial ergonomic quad layout.
//! - Upstream carries `PointerEvent`, `KeyEvent`, `RequestKeyframe(monitor_id)`, `LayoutUpdate`, `Ping`.

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::{
    CursorPoseUpdate, CursorShapeUpdate, DisplayTopologySnapshot, MonitorActivityState,
    MonitorDescriptor, ProtocolError, SpatialQuadLayout, VideoCodec,
};

pub const MAX_CONTROL_FRAME_BYTES: usize = 96 * 1024;
pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;
pub const PROTOCOL_VERSION: u8 = 1;

pub const OP_HANDSHAKE_REQ: u8 = 0x01;
pub const OP_HANDSHAKE_RESP: u8 = 0x02;
pub const OP_PAIR_CHALLENGE: u8 = 0x03;
pub const OP_PAIR_AUTH: u8 = 0x04;
pub const OP_PAIR_RESULT: u8 = 0x05;
pub const OP_POINTER_EVENT: u8 = 0x10;
pub const OP_KEY_EVENT: u8 = 0x11;
pub const OP_REQUEST_KEYFRAME: u8 = 0x12;
pub const OP_LAYOUT_UPDATE: u8 = 0x13;
pub const OP_CLIPBOARD_UPDATE: u8 = 0x14;
pub const OP_PING: u8 = 0x20;
pub const OP_PONG: u8 = 0x21;

/// Status returned by the Windows 11 host in `PairResult`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum PairStatus {
    Ok = 0,
    InvalidPin = 1,
    InvalidToken = 2,
    LockedOut = 3,
}

impl PairStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Ok,
            1 => Self::InvalidPin,
            2 => Self::InvalidToken,
            _ => Self::LockedOut,
        }
    }
}

/// Wire-level monitor summary negotiated during TCP `:9941` handshake.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandshakeMonitorInfo {
    pub monitor_id: u8,
    pub width: u16,
    pub height: u16,
    pub refresh_hz: u16,
    pub virtual_x: i32,
    pub virtual_y: i32,
    pub is_primary: bool,
}

impl From<&MonitorDescriptor> for HandshakeMonitorInfo {
    fn from(m: &MonitorDescriptor) -> Self {
        Self {
            monitor_id: m.monitor_id,
            width: m.rect.width as u16,
            height: m.rect.height as u16,
            refresh_hz: m.refresh_hz,
            virtual_x: m.rect.x,
            virtual_y: m.rect.y,
            is_primary: m.is_primary,
        }
    }
}

/// Computes a comfortable ergonomic arc layout (`1.2m × 0.675m` at `1.3m` distance) for N monitors.
pub fn build_default_arc_layout(monitors: &[HandshakeMonitorInfo]) -> Vec<SpatialQuadLayout> {
    let yaws: &[f32] = match monitors.len() {
        0 | 1 => &[0.0],
        2 => &[-22.0, 22.0],
        3 => &[-34.0, 0.0, 34.0],
        _ => &[-46.0, -15.0, 15.0, 46.0],
    };

    monitors
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let aspect = (m.height as f32 / m.width.max(1) as f32).clamp(0.35, 1.0);
            let width_m = 1.20;
            SpatialQuadLayout {
                monitor_id: m.monitor_id,
                distance_m: 1.30,
                yaw_deg: *yaws.get(idx).unwrap_or(&0.0),
                width_m,
                height_m: width_m * aspect,
                curved_cylinder: false,
            }
        })
        .collect()
}

/// Compact cross-language TCP `:9941` control messages (wire-identical with Android Kotlin client).
#[derive(Clone, Debug, PartialEq)]
pub enum CompactControlPacket {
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
        monitors: Vec<HandshakeMonitorInfo>,
        initial_layout: Vec<SpatialQuadLayout>,
    },
    PointerEvent {
        monitor_id: u8,
        u: f32,
        v: f32,
        buttons_mask: u32,
        scroll_delta_y: f32,
    },
    KeyEvent {
        key_code: u32,
        is_down: bool,
        modifiers_mask: u32,
    },
    RequestKeyframe {
        monitor_id: u8,
    },
    LayoutUpdate {
        layout: SpatialQuadLayout,
        enabled: bool,
    },
    Ping {
        client_timestamp_us: u64,
    },
    Pong {
        client_timestamp_us: u64,
        host_qpc_us: u64,
    },
    /// Host -> Client challenge requesting 6-digit PIN or trusted-token HMAC-SHA256 proof.
    PairChallenge {
        nonce: [u8; 16],
        requires_pin: bool,
        host_id: String,
    },
    /// Client -> Host proof computed with `compute_pin_proof` or `compute_token_proof`.
    PairAuth {
        client_id: String,
        hmac_proof: [u8; 32],
    },
    /// Host -> Client verification outcome and optional 32-byte reusable pairing token.
    PairResult {
        status: PairStatus,
        issued_token: Option<[u8; 32]>,
        message: String,
    },
    /// Bidirectional UTF-8 clipboard sync (capped at `MAX_CLIPBOARD_BYTES`).
    ClipboardUpdate {
        sequence: u32,
        text: String,
    },
}

impl CompactControlPacket {
    pub fn encode_framed(&self) -> Vec<u8> {
        let body = self.encode_body();
        let mut frame = Vec::with_capacity(4 + body.len());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        frame
    }

    pub fn encode_body(&self) -> Vec<u8> {
        let mut body = Vec::new();
        match self {
            Self::HandshakeRequest {
                preferred_codec,
                client_udp_port,
                max_monitors,
                audio_opus_enabled,
            } => {
                body.push(OP_HANDSHAKE_REQ);
                body.push(PROTOCOL_VERSION);
                body.push(codec_to_wire(*preferred_codec));
                body.extend_from_slice(&client_udp_port.to_le_bytes());
                body.push(*max_monitors);
                body.push(if *audio_opus_enabled { 1 } else { 0 });
            }

            Self::HandshakeResponse {
                negotiated_codec,
                audio_sample_rate_hz,
                audio_channels,
                monitors,
                initial_layout,
            } => {
                body.push(OP_HANDSHAKE_RESP);
                body.push(codec_to_wire(*negotiated_codec));
                body.extend_from_slice(&audio_sample_rate_hz.to_le_bytes());
                body.push(*audio_channels);
                body.extend_from_slice(&(monitors.len() as u16).to_le_bytes());
                for m in monitors {
                    body.push(m.monitor_id);
                    body.extend_from_slice(&m.width.to_le_bytes());
                    body.extend_from_slice(&m.height.to_le_bytes());
                    body.extend_from_slice(&m.refresh_hz.to_le_bytes());
                    body.extend_from_slice(&m.virtual_x.to_le_bytes());
                    body.extend_from_slice(&m.virtual_y.to_le_bytes());
                    body.push(if m.is_primary { 1 } else { 0 });
                    body.push(0); // reserved
                }
                // Trailing initial quad layout block (backwards-compatible with readers that stop after monitors)
                body.extend_from_slice(&(initial_layout.len() as u16).to_le_bytes());
                for l in initial_layout {
                    body.push(l.monitor_id);
                    body.extend_from_slice(&l.distance_m.to_le_bytes());
                    body.extend_from_slice(&l.yaw_deg.to_le_bytes());
                    body.extend_from_slice(&l.width_m.to_le_bytes());
                    body.extend_from_slice(&l.height_m.to_le_bytes());
                    body.push(if l.curved_cylinder { 1 } else { 0 });
                }
            }

            Self::PointerEvent {
                monitor_id,
                u,
                v,
                buttons_mask,
                scroll_delta_y,
            } => {
                body.push(OP_POINTER_EVENT);
                body.push(*monitor_id);
                body.extend_from_slice(&u.clamp(0.0, 1.0).to_le_bytes());
                body.extend_from_slice(&v.clamp(0.0, 1.0).to_le_bytes());
                body.extend_from_slice(&buttons_mask.to_le_bytes());
                body.extend_from_slice(&scroll_delta_y.to_le_bytes());
            }

            Self::KeyEvent {
                key_code,
                is_down,
                modifiers_mask,
            } => {
                body.push(OP_KEY_EVENT);
                body.extend_from_slice(&key_code.to_le_bytes());
                body.push(if *is_down { 1 } else { 0 });
                body.extend_from_slice(&modifiers_mask.to_le_bytes());
            }

            Self::RequestKeyframe { monitor_id } => {
                body.push(OP_REQUEST_KEYFRAME);
                body.push(*monitor_id);
            }

            Self::LayoutUpdate { layout, enabled } => {
                body.push(OP_LAYOUT_UPDATE);
                body.push(layout.monitor_id);
                body.extend_from_slice(&layout.distance_m.to_le_bytes());
                body.extend_from_slice(&layout.yaw_deg.to_le_bytes());
                body.extend_from_slice(&layout.width_m.to_le_bytes());
                body.extend_from_slice(&layout.height_m.to_le_bytes());
                body.push(if layout.curved_cylinder { 1 } else { 0 });
                body.push(if *enabled { 1 } else { 0 });
            }

            Self::Ping { client_timestamp_us } => {
                body.push(OP_PING);
                body.extend_from_slice(&client_timestamp_us.to_le_bytes());
            }

            Self::Pong {
                client_timestamp_us,
                host_qpc_us,
            } => {
                body.push(OP_PONG);
                body.extend_from_slice(&client_timestamp_us.to_le_bytes());
                body.extend_from_slice(&host_qpc_us.to_le_bytes());
            }

            Self::PairChallenge {
                nonce,
                requires_pin,
                host_id,
            } => {
                let id_bytes = host_id.as_bytes();
                let id_len = id_bytes.len().min(128) as u8;
                body.push(OP_PAIR_CHALLENGE);
                body.extend_from_slice(nonce);
                body.push(if *requires_pin { 1 } else { 0 });
                body.push(id_len);
                body.extend_from_slice(&id_bytes[..id_len as usize]);
            }

            Self::PairAuth {
                client_id,
                hmac_proof,
            } => {
                let id_bytes = client_id.as_bytes();
                let id_len = id_bytes.len().min(128) as u8;
                body.push(OP_PAIR_AUTH);
                body.push(id_len);
                body.extend_from_slice(&id_bytes[..id_len as usize]);
                body.extend_from_slice(hmac_proof);
            }

            Self::PairResult {
                status,
                issued_token,
                message,
            } => {
                let msg_bytes = message.as_bytes();
                let msg_len = msg_bytes.len().min(512) as u16;
                body.push(OP_PAIR_RESULT);
                body.push(*status as u8);
                if let Some(tok) = issued_token {
                    body.push(32);
                    body.extend_from_slice(tok);
                } else {
                    body.push(0);
                }
                body.extend_from_slice(&msg_len.to_le_bytes());
                body.extend_from_slice(&msg_bytes[..msg_len as usize]);
            }

            Self::ClipboardUpdate { sequence, text } => {
                let raw = text.as_bytes();
                let clamped_len = raw.len().min(MAX_CLIPBOARD_BYTES);
                // Ensure valid UTF-8 boundary if truncated
                let mut valid_len = clamped_len;
                while valid_len > 0 && std::str::from_utf8(&raw[..valid_len]).is_err() {
                    valid_len -= 1;
                }
                body.push(OP_CLIPBOARD_UPDATE);
                body.extend_from_slice(&sequence.to_le_bytes());
                body.extend_from_slice(&(valid_len as u32).to_le_bytes());
                body.extend_from_slice(&raw[..valid_len]);
            }
        }
        body
    }

    pub fn decode_body(body: &[u8]) -> Option<Self> {
        let &opcode = body.first()?;
        match opcode {
            OP_HANDSHAKE_REQ if body.len() >= 7 => Some(Self::HandshakeRequest {
                preferred_codec: codec_from_wire(body[2]),
                client_udp_port: u16::from_le_bytes([body[3], body[4]]),
                max_monitors: body[5],
                audio_opus_enabled: body[6] != 0,
            }),

            OP_HANDSHAKE_RESP if body.len() >= 9 => {
                let negotiated_codec = codec_from_wire(body[1]);
                let audio_sample_rate_hz =
                    u32::from_le_bytes([body[2], body[3], body[4], body[5]]);
                let audio_channels = body[6];
                let mon_count = u16::from_le_bytes([body[7], body[8]]) as usize;
                let mut cursor = 9usize;
                let mut monitors = Vec::with_capacity(mon_count.min(8));
                for _ in 0..mon_count.min(8) {
                    if cursor + 17 > body.len() {
                        break;
                    }
                    monitors.push(HandshakeMonitorInfo {
                        monitor_id: body[cursor],
                        width: u16::from_le_bytes([body[cursor + 1], body[cursor + 2]]),
                        height: u16::from_le_bytes([body[cursor + 3], body[cursor + 4]]),
                        refresh_hz: u16::from_le_bytes([body[cursor + 5], body[cursor + 6]]),
                        virtual_x: i32::from_le_bytes([
                            body[cursor + 7],
                            body[cursor + 8],
                            body[cursor + 9],
                            body[cursor + 10],
                        ]),
                        virtual_y: i32::from_le_bytes([
                            body[cursor + 11],
                            body[cursor + 12],
                            body[cursor + 13],
                            body[cursor + 14],
                        ]),
                        is_primary: body[cursor + 15] != 0,
                    });
                    cursor += 17;
                }

                let mut initial_layout = Vec::new();
                if cursor + 2 <= body.len() {
                    let layout_count =
                        u16::from_le_bytes([body[cursor], body[cursor + 1]]) as usize;
                    cursor += 2;
                    for _ in 0..layout_count.min(8) {
                        if cursor + 18 > body.len() {
                            break;
                        }
                        initial_layout.push(SpatialQuadLayout {
                            monitor_id: body[cursor],
                            distance_m: f32::from_le_bytes([
                                body[cursor + 1],
                                body[cursor + 2],
                                body[cursor + 3],
                                body[cursor + 4],
                            ]),
                            yaw_deg: f32::from_le_bytes([
                                body[cursor + 5],
                                body[cursor + 6],
                                body[cursor + 7],
                                body[cursor + 8],
                            ]),
                            width_m: f32::from_le_bytes([
                                body[cursor + 9],
                                body[cursor + 10],
                                body[cursor + 11],
                                body[cursor + 12],
                            ]),
                            height_m: f32::from_le_bytes([
                                body[cursor + 13],
                                body[cursor + 14],
                                body[cursor + 15],
                                body[cursor + 16],
                            ]),
                            curved_cylinder: body[cursor + 17] != 0,
                        });
                        cursor += 18;
                    }
                }
                if initial_layout.is_empty() {
                    initial_layout = build_default_arc_layout(&monitors);
                }

                Some(Self::HandshakeResponse {
                    negotiated_codec,
                    audio_sample_rate_hz,
                    audio_channels,
                    monitors,
                    initial_layout,
                })
            }

            OP_POINTER_EVENT if body.len() >= 18 => Some(Self::PointerEvent {
                monitor_id: body[1],
                u: f32::from_le_bytes([body[2], body[3], body[4], body[5]]),
                v: f32::from_le_bytes([body[6], body[7], body[8], body[9]]),
                buttons_mask: u32::from_le_bytes([body[10], body[11], body[12], body[13]]),
                scroll_delta_y: f32::from_le_bytes([body[14], body[15], body[16], body[17]]),
            }),

            OP_KEY_EVENT if body.len() >= 10 => Some(Self::KeyEvent {
                key_code: u32::from_le_bytes([body[1], body[2], body[3], body[4]]),
                is_down: body[5] != 0,
                modifiers_mask: u32::from_le_bytes([body[6], body[7], body[8], body[9]]),
            }),

            OP_REQUEST_KEYFRAME if body.len() >= 2 => {
                Some(Self::RequestKeyframe { monitor_id: body[1] })
            }

            OP_LAYOUT_UPDATE if body.len() >= 20 => Some(Self::LayoutUpdate {
                layout: SpatialQuadLayout {
                    monitor_id: body[1],
                    distance_m: f32::from_le_bytes([body[2], body[3], body[4], body[5]]),
                    yaw_deg: f32::from_le_bytes([body[6], body[7], body[8], body[9]]),
                    width_m: f32::from_le_bytes([body[10], body[11], body[12], body[13]]),
                    height_m: f32::from_le_bytes([body[14], body[15], body[16], body[17]]),
                    curved_cylinder: body[18] != 0,
                },
                enabled: body[19] != 0,
            }),

            OP_PING if body.len() >= 9 => Some(Self::Ping {
                client_timestamp_us: u64::from_le_bytes([
                    body[1], body[2], body[3], body[4], body[5], body[6], body[7], body[8],
                ]),
            }),

            OP_PONG if body.len() >= 17 => Some(Self::Pong {
                client_timestamp_us: u64::from_le_bytes([
                    body[1], body[2], body[3], body[4], body[5], body[6], body[7], body[8],
                ]),
                host_qpc_us: u64::from_le_bytes([
                    body[9], body[10], body[11], body[12], body[13], body[14], body[15], body[16],
                ]),
            }),

            OP_PAIR_CHALLENGE if body.len() >= 19 => {
                let mut nonce = [0u8; 16];
                nonce.copy_from_slice(&body[1..17]);
                let requires_pin = body[17] != 0;
                let id_len = body[18] as usize;
                if body.len() < 19 + id_len {
                    return None;
                }
                let host_id = String::from_utf8_lossy(&body[19..19 + id_len]).into_owned();
                Some(Self::PairChallenge {
                    nonce,
                    requires_pin,
                    host_id,
                })
            }

            OP_PAIR_AUTH if body.len() >= 34 => {
                let id_len = body[1] as usize;
                if body.len() < 2 + id_len + 32 {
                    return None;
                }
                let client_id = String::from_utf8_lossy(&body[2..2 + id_len]).into_owned();
                let mut hmac_proof = [0u8; 32];
                hmac_proof.copy_from_slice(&body[2 + id_len..2 + id_len + 32]);
                Some(Self::PairAuth {
                    client_id,
                    hmac_proof,
                })
            }

            OP_PAIR_RESULT if body.len() >= 5 => {
                let status = PairStatus::from_u8(body[1]);
                let tok_len = body[2] as usize;
                if body.len() < 3 + tok_len + 2 {
                    return None;
                }
                let issued_token = if tok_len == 32 {
                    let mut tok = [0u8; 32];
                    tok.copy_from_slice(&body[3..35]);
                    Some(tok)
                } else {
                    None
                };
                let msg_off = 3 + tok_len;
                let msg_len = u16::from_le_bytes([body[msg_off], body[msg_off + 1]]) as usize;
                if body.len() < msg_off + 2 + msg_len {
                    return None;
                }
                let message =
                    String::from_utf8_lossy(&body[msg_off + 2..msg_off + 2 + msg_len]).into_owned();
                Some(Self::PairResult {
                    status,
                    issued_token,
                    message,
                })
            }

            OP_CLIPBOARD_UPDATE if body.len() >= 9 => {
                let sequence = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
                let text_len = u32::from_le_bytes([body[5], body[6], body[7], body[8]]) as usize;
                if text_len > MAX_CLIPBOARD_BYTES || body.len() < 9 + text_len {
                    return None;
                }
                let text = String::from_utf8_lossy(&body[9..9 + text_len]).into_owned();
                Some(Self::ClipboardUpdate { sequence, text })
            }

            _ => None,
        }
    }
}

/// Full typed Rust-to-Rust `serde` + `bincode` control enum (for extended cursor sprites
/// and full DXGI topology snapshots).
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

pub fn read_length_prefixed_body<R: Read>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let body_len = u32::from_le_bytes(len_buf) as usize;
    if body_len == 0 || body_len > MAX_CONTROL_FRAME_BYTES {
        return Ok(None);
    }
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn write_all_flush<W: Write>(writer: &mut W, frame: &[u8]) -> std::io::Result<()> {
    writer.write_all(frame)?;
    writer.flush()
}

fn codec_to_wire(codec: VideoCodec) -> u8 {
    match codec {
        VideoCodec::Hevc => 0,
        VideoCodec::Av1 => 1,
    }
}

fn codec_from_wire(id: u8) -> VideoCodec {
    match id {
        1 => VideoCodec::Av1,
        _ => VideoCodec::Hevc,
    }
}

pub fn handshake_monitors_from_topology(topology: &DisplayTopologySnapshot) -> Vec<HandshakeMonitorInfo> {
    topology.monitors.iter().map(HandshakeMonitorInfo::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_handshake_pointer_and_idr_round_trip() {
        let mons = vec![
            HandshakeMonitorInfo {
                monitor_id: 0,
                width: 2560,
                height: 1440,
                refresh_hz: 60,
                virtual_x: 0,
                virtual_y: 0,
                is_primary: true,
            },
            HandshakeMonitorInfo {
                monitor_id: 1,
                width: 1920,
                height: 1080,
                refresh_hz: 60,
                virtual_x: 2560,
                virtual_y: 0,
                is_primary: false,
            },
        ];
        let layout = build_default_arc_layout(&mons);
        let resp = CompactControlPacket::HandshakeResponse {
            negotiated_codec: VideoCodec::Av1,
            audio_sample_rate_hz: 48_000,
            audio_channels: 2,
            monitors: mons,
            initial_layout: layout,
        };
        let framed = resp.encode_framed();
        let decoded = CompactControlPacket::decode_body(&framed[4..]).unwrap();
        assert_eq!(decoded, resp);

        let ptr = CompactControlPacket::PointerEvent {
            monitor_id: 1,
            u: 0.42,
            v: 0.75,
            buttons_mask: 1,
            scroll_delta_y: -1.0,
        };
        let ptr_framed = ptr.encode_framed();
        assert_eq!(CompactControlPacket::decode_body(&ptr_framed[4..]).unwrap(), ptr);

        let idr = CompactControlPacket::RequestKeyframe { monitor_id: 2 };
        let idr_framed = idr.encode_framed();
        assert_eq!(CompactControlPacket::decode_body(&idr_framed[4..]).unwrap(), idr);

        let challenge = CompactControlPacket::PairChallenge {
            nonce: [0x11; 16],
            requires_pin: true,
            host_id: "WIN11-WORKSTATION".to_string(),
        };
        assert_eq!(
            CompactControlPacket::decode_body(&challenge.encode_framed()[4..]).unwrap(),
            challenge
        );

        let auth = CompactControlPacket::PairAuth {
            client_id: "quest3-dev".to_string(),
            hmac_proof: [0x22; 32],
        };
        assert_eq!(
            CompactControlPacket::decode_body(&auth.encode_framed()[4..]).unwrap(),
            auth
        );

        let result = CompactControlPacket::PairResult {
            status: PairStatus::Ok,
            issued_token: Some([0x33; 32]),
            message: "Paired".to_string(),
        };
        assert_eq!(
            CompactControlPacket::decode_body(&result.encode_framed()[4..]).unwrap(),
            result
        );

        let clip = CompactControlPacket::ClipboardUpdate {
            sequence: 42,
            text: "cargo run --release -p quad-desk-host-windows".to_string(),
        };
        assert_eq!(
            CompactControlPacket::decode_body(&clip.encode_framed()[4..]).unwrap(),
            clip
        );
    }
}
