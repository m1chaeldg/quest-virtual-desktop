//! Compact binary TCP control wire codec (port 9941) matching the Android / Quest 3 client.
//!
//! Frame layout: `[u32 LE body_len][u8 opcode][payload...]`
//! Opcodes:
//! - `0x01` HandshakeRequest
//! - `0x02` HandshakeResponse
//! - `0x10` PointerEvent (monitor_id, u, v, buttons_mask, scroll_delta_y)
//! - `0x11` KeyEvent     (key_code, is_down, modifiers_mask)
//! - `0x12` RequestKeyframe (monitor_id)
//! - `0x13` LayoutUpdate
//! - `0x20` Ping (client_timestamp_us)
//! - `0x21` Pong (client_timestamp_us, host_qpc_us)

use quad_desk_protocol::{DisplayTopologySnapshot, VideoCodec};

pub const OP_HANDSHAKE_REQ: u8 = 0x01;
pub const OP_HANDSHAKE_RESP: u8 = 0x02;
pub const OP_POINTER_EVENT: u8 = 0x10;
pub const OP_KEY_EVENT: u8 = 0x11;
pub const OP_REQUEST_KEYFRAME: u8 = 0x12;
pub const OP_LAYOUT_UPDATE: u8 = 0x13;
pub const OP_PING: u8 = 0x20;
pub const OP_PONG: u8 = 0x21;

#[derive(Clone, Debug, PartialEq)]
pub enum InboundClientCommand {
    HandshakeRequest {
        preferred_codec: VideoCodec,
        client_udp_port: u16,
        max_monitors: u8,
        audio_opus_enabled: bool,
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
        monitor_id: u8,
    },
    Ping {
        client_timestamp_us: u64,
    },
}

pub fn decode_client_body(body: &[u8]) -> Option<InboundClientCommand> {
    let &opcode = body.first()?;
    match opcode {
        OP_HANDSHAKE_REQ if body.len() >= 7 => {
            let _version = body[1];
            let preferred_codec = match body[2] {
                1 => VideoCodec::Av1,
                _ => VideoCodec::Hevc,
            };
            let client_udp_port = u16::from_le_bytes([body[3], body[4]]);
            let max_monitors = body[5];
            let audio_opus_enabled = body[6] != 0;
            Some(InboundClientCommand::HandshakeRequest {
                preferred_codec,
                client_udp_port,
                max_monitors,
                audio_opus_enabled,
            })
        }

        OP_POINTER_EVENT if body.len() >= 18 => {
            let monitor_id = body[1];
            let u = f32::from_le_bytes([body[2], body[3], body[4], body[5]]);
            let v = f32::from_le_bytes([body[6], body[7], body[8], body[9]]);
            let buttons_mask = u32::from_le_bytes([body[10], body[11], body[12], body[13]]);
            let scroll_delta_y = f32::from_le_bytes([body[14], body[15], body[16], body[17]]);
            Some(InboundClientCommand::PointerEvent {
                monitor_id,
                u,
                v,
                buttons_mask,
                scroll_delta_y,
            })
        }

        OP_KEY_EVENT if body.len() >= 10 => {
            let key_code = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
            let is_down = body[5] != 0;
            let modifiers_mask = u32::from_le_bytes([body[6], body[7], body[8], body[9]]);
            Some(InboundClientCommand::KeyEvent {
                key_code,
                is_down,
                modifiers_mask,
            })
        }

        OP_REQUEST_KEYFRAME if body.len() >= 2 => {
            Some(InboundClientCommand::RequestKeyframe { monitor_id: body[1] })
        }

        OP_LAYOUT_UPDATE if body.len() >= 2 => {
            Some(InboundClientCommand::LayoutUpdate { monitor_id: body[1] })
        }

        OP_PING if body.len() >= 9 => {
            let ts = u64::from_le_bytes([
                body[1], body[2], body[3], body[4], body[5], body[6], body[7], body[8],
            ]);
            Some(InboundClientCommand::Ping {
                client_timestamp_us: ts,
            })
        }

        _ => None,
    }
}

pub fn encode_handshake_response_frame(
    codec: VideoCodec,
    audio_sample_rate_hz: u32,
    audio_channels: u8,
    topology: &DisplayTopologySnapshot,
) -> Vec<u8> {
    let body_len = 9 + topology.monitors.len() * 17;
    let mut out = Vec::with_capacity(4 + body_len);
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    out.push(OP_HANDSHAKE_RESP);
    out.push(match codec {
        VideoCodec::Hevc => 0,
        VideoCodec::Av1 => 1,
    });
    out.extend_from_slice(&audio_sample_rate_hz.to_le_bytes());
    out.push(audio_channels);
    out.extend_from_slice(&(topology.monitors.len() as u16).to_le_bytes());

    for mon in &topology.monitors {
        out.push(mon.monitor_id);
        out.extend_from_slice(&(mon.rect.width as u16).to_le_bytes());
        out.extend_from_slice(&(mon.rect.height as u16).to_le_bytes());
        out.extend_from_slice(&mon.refresh_hz.to_le_bytes());
        out.extend_from_slice(&mon.rect.x.to_le_bytes());
        out.extend_from_slice(&mon.rect.y.to_le_bytes());
        out.push(if mon.is_primary { 1 } else { 0 });
        out.push(0); // reserved
    }
    out
}

pub fn encode_pong_frame(client_timestamp_us: u64, host_qpc_us: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 17);
    out.extend_from_slice(&17u32.to_le_bytes());
    out.push(OP_PONG);
    out.extend_from_slice(&client_timestamp_us.to_le_bytes());
    out.extend_from_slice(&host_qpc_us.to_le_bytes());
    out
}
