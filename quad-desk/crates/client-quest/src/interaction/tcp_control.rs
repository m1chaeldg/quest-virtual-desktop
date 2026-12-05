//! Low-latency TCP `:9941` Control & Input Client for `client-quest`.
//!
//! Uses `quad_desk_protocol::CompactControlPacket` with `TCP_NODELAY` enabled so every
//! `PointerEvent(monitor_id, u, v, buttons)`, `KeyEvent`, `LayoutUpdate`, and
//! `RequestKeyframe(monitor_id)` reaches the Windows 11 host `SendInput` server immediately.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use quad_desk_protocol::{
    read_length_prefixed_body, write_all_flush, CompactControlPacket, HandshakeMonitorInfo,
    SpatialQuadLayout, VideoCodec, MEDIA_UDP_PORT,
};

use crate::error::ClientError;

/// Negotiated session metadata returned by the Windows 11 host during TCP `:9941` handshake.
#[derive(Clone, Debug)]
pub struct NegotiatedHostSession {
    pub codec: VideoCodec,
    pub audio_sample_rate_hz: u32,
    pub audio_channels: u8,
    pub monitors: Vec<HandshakeMonitorInfo>,
    pub initial_layout: Vec<SpatialQuadLayout>,
}

/// TCP `:9941` control & input channel connection to `host-windows`.
pub struct QuestControlClient {
    stream: TcpStream,
}

impl QuestControlClient {
    /// Connects to the Windows 11 host on TCP `:9941` (`TCP_NODELAY`), performs the codec/monitor
    /// handshake, and returns the negotiated session alongside the live control client.
    pub fn connect_and_handshake(
        host_control_addr: SocketAddr,
        preferred_codec: VideoCodec,
        client_udp_port: u16,
        max_monitors: u8,
    ) -> Result<(Self, NegotiatedHostSession), ClientError> {
        let mut stream = TcpStream::connect_timeout(&host_control_addr, Duration::from_secs(3))
            .map_err(|e| ClientError::Android(format!("TCP connect {host_control_addr}: {e}")))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

        let req = CompactControlPacket::HandshakeRequest {
            preferred_codec,
            client_udp_port: if client_udp_port == 0 {
                MEDIA_UDP_PORT
            } else {
                client_udp_port
            },
            max_monitors,
            audio_opus_enabled: true,
        }
        .encode_framed();
        write_all_flush(&mut stream, &req)
            .map_err(|e| ClientError::Android(format!("TCP handshake write: {e}")))?;

        let body = read_length_prefixed_body(&mut stream)
            .map_err(|e| ClientError::Android(format!("TCP handshake read: {e}")))?;
        let packet = CompactControlPacket::decode_body(&body).ok_or_else(|| {
            ClientError::Android("invalid HandshakeResponse from host".to_string())
        })?;

        let session = match packet {
            CompactControlPacket::HandshakeResponse {
                negotiated_codec,
                audio_sample_rate_hz,
                audio_channels,
                monitors,
                initial_layout,
            } => NegotiatedHostSession {
                codec: negotiated_codec,
                audio_sample_rate_hz,
                audio_channels,
                monitors,
                initial_layout,
            },
            other => {
                return Err(ClientError::Android(format!(
                    "expected HandshakeResponse, got {other:?}"
                )));
            }
        };

        let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
        Ok((Self { stream }, session))
    }

    /// Sends any `CompactControlPacket` (`PointerEvent`, `KeyEvent`, `RequestKeyframe`,
    /// `LayoutUpdate`, `Ping`) immediately over the `TCP_NODELAY` control channel.
    pub fn send_packet(&mut self, packet: &CompactControlPacket) -> Result<(), ClientError> {
        let framed = packet.encode_framed();
        write_all_flush(&mut self.stream, &framed)
            .map_err(|e| ClientError::Android(format!("TCP control send failed: {e}")))
    }

    /// Convenience batch sender for `InteractionFrameOutput::outbound_packets`.
    pub fn send_all(&mut self, packets: &[CompactControlPacket]) -> Result<(), ClientError> {
        for pkt in packets {
            self.send_packet(pkt)?;
        }
        Ok(())
    }

    /// Requests an immediate IDR keyframe for `monitor_id` when UDP packet loss occurs.
    pub fn request_keyframe(&mut self, monitor_id: u8) -> Result<(), ClientError> {
        self.send_packet(&CompactControlPacket::RequestKeyframe { monitor_id })
    }
}
