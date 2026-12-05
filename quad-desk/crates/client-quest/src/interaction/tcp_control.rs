//! Low-latency TCP `:9941` Control, Pairing Auth, Clipboard & Input Client for `client-quest`.
//!
//! Uses `quad_desk_protocol::CompactControlPacket` with `TCP_NODELAY` enabled so every
//! `PointerEvent(monitor_id, u, v, buttons)`, `KeyEvent`, `ClipboardUpdate`, `LayoutUpdate`, and
//! `RequestKeyframe(monitor_id)` reaches the Windows 11 host `SendInput` server immediately.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use quad_desk_protocol::{
    compute_pin_proof, compute_token_proof, read_length_prefixed_body, write_all_flush,
    CompactControlPacket, EphemeralP256KeyPair, HandshakeMonitorInfo, KeyExchangePayload,
    MediaCipher, PairStatus, SessionCipher, SpatialQuadLayout, VideoCodec, MEDIA_UDP_PORT,
    PAIR_TOKEN_BYTES,
};

use crate::error::ClientError;

/// Credentials provided by the Quest 3 client when connecting to a PIN-protected Windows 11 host.
#[derive(Clone, Debug, Default)]
pub struct PairingCredentials {
    pub client_id: String,
    pub saved_token: Option<[u8; PAIR_TOKEN_BYTES]>,
    pub pin_code: Option<String>,
    /// When set, the host's `PairChallenge.host_id` must match this expected trusted host ID.
    pub expected_host_id: Option<String>,
}

/// Negotiated session metadata returned by the Windows 11 host during TCP `:9941` handshake.
#[derive(Clone, Debug)]
pub struct NegotiatedHostSession {
    pub codec: VideoCodec,
    pub audio_sample_rate_hz: u32,
    pub audio_channels: u8,
    pub monitors: Vec<HandshakeMonitorInfo>,
    pub initial_layout: Vec<SpatialQuadLayout>,
    pub issued_token: Option<[u8; PAIR_TOKEN_BYTES]>,
    pub host_id: Option<String>,
}

/// Encrypted TCP `:9941` control & input channel connection to `host-windows`.
pub struct QuestControlClient {
    stream: TcpStream,
    cipher: SessionCipher,
    clipboard_seq: u32,
}

impl QuestControlClient {
    /// Connects to the Windows 11 host on TCP `:9941` (`TCP_NODELAY`), establishes AES-256-GCM
    /// session keys via ephemeral P-256 ECDH, transparently satisfies any `PairChallenge` using
    /// saved token or 6-digit PIN, and completes codec/monitor handshake.
    pub fn connect_and_handshake(
        host_control_addr: SocketAddr,
        preferred_codec: VideoCodec,
        client_udp_port: u16,
        max_monitors: u8,
    ) -> Result<(Self, NegotiatedHostSession), ClientError> {
        Self::connect_with_credentials(
            host_control_addr,
            preferred_codec,
            client_udp_port,
            max_monitors,
            &PairingCredentials {
                client_id: "quest3-openxr".to_string(),
                saved_token: None,
                pin_code: None,
                expected_host_id: None,
            },
        )
    }

    pub fn connect_with_credentials(
        host_control_addr: SocketAddr,
        preferred_codec: VideoCodec,
        client_udp_port: u16,
        max_monitors: u8,
        credentials: &PairingCredentials,
    ) -> Result<(Self, NegotiatedHostSession), ClientError> {
        let mut stream = TcpStream::connect_timeout(&host_control_addr, Duration::from_secs(3))
            .map_err(|e| ClientError::Android(format!("TCP connect {host_control_addr}: {e}")))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

        // 1. Ephemeral P-256 ECDH key exchange + HKDF-SHA256 AES-256-GCM session derivation
        let client_kp = EphemeralP256KeyPair::generate();
        let kex_frame = client_kp.encode_key_exchange_frame();
        write_all_flush(&mut stream, &kex_frame)
            .map_err(|e| ClientError::Android(format!("TCP key exchange write: {e}")))?;

        let host_kex_body = read_length_prefixed_body(&mut stream)
            .map_err(|e| ClientError::Android(format!("TCP key exchange read: {e}")))?
            .ok_or_else(|| {
                ClientError::Android("empty or oversized key exchange frame from host".to_string())
            })?;
        let host_kex = KeyExchangePayload::decode_body(&host_kex_body).ok_or_else(|| {
            ClientError::Android("invalid or unsupported key exchange frame from host".to_string())
        })?;
        let mut cipher = client_kp
            .derive_session(&host_kex, false)
            .map_err(|e| ClientError::Android(format!("ECDH session key derivation failed: {e}")))?;

        // 2. Send encrypted HandshakeRequest
        let req_pkt = CompactControlPacket::HandshakeRequest {
            preferred_codec,
            client_udp_port: if client_udp_port == 0 {
                MEDIA_UDP_PORT
            } else {
                client_udp_port
            },
            max_monitors,
            audio_opus_enabled: true,
        };
        let req = cipher
            .encrypt_control_frame(&req_pkt.encode_body())
            .map_err(|e| ClientError::Android(format!("encrypt HandshakeRequest: {e}")))?;
        write_all_flush(&mut stream, &req)
            .map_err(|e| ClientError::Android(format!("TCP handshake write: {e}")))?;

        let mut issued_token: Option<[u8; PAIR_TOKEN_BYTES]> = None;
        let mut host_id: Option<String> = None;

        let session = loop {
            let encrypted_body = read_length_prefixed_body(&mut stream)
                .map_err(|e| ClientError::Android(format!("TCP handshake read: {e}")))?
                .ok_or_else(|| {
                    ClientError::Android("empty or oversized control frame from host".to_string())
                })?;
            let body = cipher.decrypt_control_body(&encrypted_body).ok_or_else(|| {
                ClientError::Android(
                    "rejected unencrypted, tampered, or replayed control frame from host".to_string(),
                )
            })?;
            let packet = CompactControlPacket::decode_body(&body).ok_or_else(|| {
                ClientError::Android("invalid control packet from host".to_string())
            })?;

            match packet {
                CompactControlPacket::PairChallenge {
                    nonce,
                    host_id: h_id,
                    ..
                } => {
                    if let Some(ref expected) = credentials.expected_host_id {
                        if h_id != *expected {
                            return Err(ClientError::Android(format!(
                                "Host identity mismatch: expected '{expected}', got '{h_id}'"
                            )));
                        }
                    }
                    host_id = Some(h_id);
                    let client_id = if credentials.client_id.trim().is_empty() {
                        "quest3-openxr"
                    } else {
                        credentials.client_id.trim()
                    };
                    let proof = if let Some(tok) = credentials.saved_token {
                        compute_token_proof(&tok, &nonce, client_id)
                    } else if let Some(pin) = credentials.pin_code.as_deref() {
                        compute_pin_proof(pin, &nonce, client_id)
                    } else {
                        return Err(ClientError::Android(
                            "Host requires 6-digit PIN pairing; supply PairingCredentials".to_string(),
                        ));
                    };

                    let auth_pkt = CompactControlPacket::PairAuth {
                        client_id: client_id.to_string(),
                        hmac_proof: proof,
                    };
                    let auth = cipher
                        .encrypt_control_frame(&auth_pkt.encode_body())
                        .map_err(|e| ClientError::Android(format!("encrypt PairAuth: {e}")))?;
                    write_all_flush(&mut stream, &auth)
                        .map_err(|e| ClientError::Android(format!("TCP PairAuth write: {e}")))?;
                }

                CompactControlPacket::PairResult {
                    status,
                    issued_token: tok,
                    message,
                } => {
                    if status != PairStatus::Ok {
                        return Err(ClientError::Android(format!(
                            "Host pairing rejected ({status:?}): {message}"
                        )));
                    }
                    issued_token = tok;
                }

                CompactControlPacket::HandshakeResponse {
                    negotiated_codec,
                    audio_sample_rate_hz,
                    audio_channels,
                    monitors,
                    initial_layout,
                } => {
                    break NegotiatedHostSession {
                        codec: negotiated_codec,
                        audio_sample_rate_hz,
                        audio_channels,
                        monitors,
                        initial_layout,
                        issued_token,
                        host_id,
                    };
                }

                other => {
                    return Err(ClientError::Android(format!(
                        "expected HandshakeResponse or PairChallenge, got {other:?}"
                    )));
                }
            }
        };

        let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
        Ok((
            Self {
                stream,
                cipher,
                clipboard_seq: 1,
            },
            session,
        ))
    }

    /// Returns a dedicated AES-256-GCM UDP media cipher sharing the negotiated session key
    /// so the UDP media receiver thread can decrypt datagrams without locking TCP control.
    pub fn clone_media_cipher(&self) -> MediaCipher {
        self.cipher.clone_media_cipher()
    }

    /// Encrypts and sends any `CompactControlPacket` (`PointerEvent`, `KeyEvent`, `ClipboardUpdate`,
    /// `RequestKeyframe`, `LayoutUpdate`, `Ping`) immediately over the `TCP_NODELAY` control channel.
    pub fn send_packet(&mut self, packet: &CompactControlPacket) -> Result<(), ClientError> {
        let framed = self
            .cipher
            .encrypt_control_frame(&packet.encode_body())
            .map_err(|e| ClientError::Android(format!("TCP control encrypt failed: {e}")))?;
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

    /// Pushes UTF-8 clipboard text to the Windows 11 host.
    pub fn send_clipboard_text(&mut self, text: String) -> Result<(), ClientError> {
        let seq = self.clipboard_seq;
        self.clipboard_seq = self.clipboard_seq.wrapping_add(1);
        self.send_packet(&CompactControlPacket::ClipboardUpdate {
            sequence: seq,
            text,
        })
    }

    /// Non-blocking poll for incoming encrypted host control packets (e.g., `ClipboardUpdate`, `Pong`).
    pub fn poll_incoming(&mut self) -> Option<CompactControlPacket> {
        match read_length_prefixed_body(&mut self.stream) {
            Ok(Some(encrypted_body)) => {
                let plain = self.cipher.decrypt_control_body(&encrypted_body)?;
                CompactControlPacket::decode_body(&plain)
            }
            _ => None,
        }
    }

    /// Requests an immediate IDR keyframe for `monitor_id` when UDP packet loss occurs.
    pub fn request_keyframe(&mut self, monitor_id: u8) -> Result<(), ClientError> {
        self.send_packet(&CompactControlPacket::RequestKeyframe { monitor_id })
    }
}
