//! Windows 11 Host LAN Transport Server:
//! - UDP port `9940`: `QUAD_DESK_HELLO` LAN discovery broadcaster & `QUAD_DESK_PROBE` responder
//! - TCP port `9941`: Control handshake, `PointerEvent` / `KeyEvent` → Win32 `SendInput`,
//!   `RequestKeyframe` → immediate IDR trigger, and QPC RTT `Ping`/`Pong`
//! - UDP port `9942`: Low-latency sender for MTU-safe video chunks & QPC-stamped Opus audio

use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use quad_desk_protocol::{
    build_default_arc_layout, handshake_monitors_from_topology, read_length_prefixed_body,
    write_all_flush, CompactControlPacket, DiscoveryBeacon, DisplayTopologySnapshot, PairStatus,
    VideoCodec, CONTROL_TCP_PORT, DISCOVERY_UDP_PORT, MEDIA_UDP_PORT,
};
use tracing::{info, warn};

use crate::clock::qpc_now_us;
use crate::error::HostError;
use crate::input::clipboard::OsClipboardBridge;
use crate::input::injector::OsInputInjector;
use crate::net::auth::{HostPairingManager, MAX_PAIR_ATTEMPTS_PER_CONN};

/// Shared runtime state connecting the TCP control thread with the capture/encode/audio loops.
pub struct HostSessionShared {
    pub topology: Mutex<DisplayTopologySnapshot>,
    pub active_client_udp: Mutex<Option<SocketAddr>>,
    pub pending_idr_monitors: Mutex<Vec<u8>>,
    pub negotiated_codec: Mutex<VideoCodec>,
    pub pairing: Arc<HostPairingManager>,
}

impl HostSessionShared {
    pub fn new(
        initial_topology: DisplayTopologySnapshot,
        default_codec: VideoCodec,
        pairing: Arc<HostPairingManager>,
    ) -> Self {
        Self {
            topology: Mutex::new(initial_topology),
            active_client_udp: Mutex::new(None),
            pending_idr_monitors: Mutex::new(Vec::new()),
            negotiated_codec: Mutex::new(default_codec),
            pairing,
        }
    }

    pub fn update_topology(&self, snapshot: DisplayTopologySnapshot) {
        if let Ok(mut guard) = self.topology.lock() {
            *guard = snapshot;
        }
    }

    pub fn client_udp_target(&self) -> Option<SocketAddr> {
        self.active_client_udp.lock().ok().and_then(|g| *g)
    }

    pub fn take_pending_idr_requests(&self) -> Vec<u8> {
        self.pending_idr_monitors
            .lock()
            .map(|mut g| core::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

pub struct HostNetworkServer {
    stop_flag: Arc<AtomicBool>,
    udp_media_socket: UdpSocket,
    shared: Arc<HostSessionShared>,
    discovery_thread: Option<JoinHandle<()>>,
    tcp_thread: Option<JoinHandle<()>>,
}

impl HostNetworkServer {
    pub fn start(
        hostname: String,
        shared: Arc<HostSessionShared>,
    ) -> Result<Self, HostError> {
        let stop_flag = Arc::new(AtomicBool::new(false));

        let udp_media_socket = UdpSocket::bind("0.0.0.0:0")?;
        udp_media_socket.set_nonblocking(true)?;

        // 1. Spawn UDP 9940 Discovery Broadcaster & Probe Responder
        let disc_stop = Arc::clone(&stop_flag);
        let disc_shared = Arc::clone(&shared);
        let disc_host = hostname.clone();
        let discovery_thread = std::thread::Builder::new()
            .name("quaddesk-udp-discovery".to_string())
            .spawn(move || {
                run_discovery_broadcaster(disc_host, disc_shared, disc_stop);
            })
            .map_err(|e| HostError::Win32(format!("spawn discovery thread: {e}")))?;

        // 2. Spawn TCP 9941 Control & SendInput Server
        let tcp_stop = Arc::clone(&stop_flag);
        let tcp_shared = Arc::clone(&shared);
        let tcp_thread = std::thread::Builder::new()
            .name("quaddesk-tcp-control".to_string())
            .spawn(move || {
                run_tcp_control_server(tcp_shared, tcp_stop);
            })
            .map_err(|e| HostError::Win32(format!("spawn tcp control thread: {e}")))?;

        Ok(Self {
            stop_flag,
            udp_media_socket,
            shared,
            discovery_thread: Some(discovery_thread),
            tcp_thread: Some(tcp_thread),
        })
    }

    /// Sends an MTU-safe video or Opus audio datagram over UDP to the connected Quest client.
    pub fn send_media_datagram(&self, datagram: &[u8]) {
        if let Some(target) = self.shared.client_udp_target() {
            let _ = self.udp_media_socket.send_to(datagram, target);
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.discovery_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.tcp_thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for HostNetworkServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Detects the primary outbound LAN IPv4 address without sending any packets on the wire.
fn detect_local_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9940").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4.to_string()),
        _ => None,
    }
}

fn run_discovery_broadcaster(
    hostname: String,
    shared: Arc<HostSessionShared>,
    stop_flag: Arc<AtomicBool>,
) {
    let socket = match UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], DISCOVERY_UDP_PORT))) {
        Ok(s) => s,
        Err(e) => {
            warn!("Could not bind UDP :{DISCOVERY_UDP_PORT} for discovery ({e}); using ephemeral sender");
            match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => s,
                Err(_) => return,
            }
        }
    };
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));

    let broadcast_target = SocketAddr::from(([255, 255, 255, 255], DISCOVERY_UDP_PORT));
    let mut last_broadcast = Instant::now() - Duration::from_secs(5);
    let mut buf = [0u8; 512];

    info!(
        port = DISCOVERY_UDP_PORT,
        hostname = %hostname,
        host_ip = ?detect_local_ipv4(),
        "UDP LAN discovery broadcaster active"
    );

    while !stop_flag.load(Ordering::Acquire) {
        let make_beacon = || {
            let monitor_count = shared
                .topology
                .lock()
                .map(|t| t.monitors.len().clamp(1, 6) as u8)
                .unwrap_or(1);
            DiscoveryBeacon {
                hostname: hostname.clone(),
                host_ip: detect_local_ipv4(),
                control_port: CONTROL_TCP_PORT,
                media_port: MEDIA_UDP_PORT,
                monitor_count,
                codecs: vec![VideoCodec::Hevc, VideoCodec::Av1],
            }
            .format_wire()
        };

        if last_broadcast.elapsed() >= Duration::from_secs(2) {
            let payload = make_beacon();
            let _ = socket.send_to(payload.as_bytes(), broadcast_target);
            last_broadcast = Instant::now();
        }

        if let Ok((len, peer)) = socket.recv_from(&mut buf) {
            if DiscoveryBeacon::is_probe(&buf[..len]) {
                let payload = make_beacon();
                let _ = socket.send_to(payload.as_bytes(), peer);
            }
        }
    }
}

fn run_tcp_control_server(shared: Arc<HostSessionShared>, stop_flag: Arc<AtomicBool>) {
    let listener = match TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], CONTROL_TCP_PORT))) {
        Ok(l) => l,
        Err(e) => {
            warn!("Failed to bind TCP control port {CONTROL_TCP_PORT}: {e}");
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    info!(port = CONTROL_TCP_PORT, "TCP Control & Win32 SendInput server listening");

    while !stop_flag.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, peer)) => {
                info!(peer = %peer, "Quest/Android client connected to TCP control channel");
                handle_client_connection(stream, peer.ip(), &shared, &stop_flag);
                if let Ok(mut target) = shared.active_client_udp.lock() {
                    *target = None;
                }
                info!(peer = %peer, "Client disconnected from TCP control channel");
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                warn!("TCP accept error: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_client_connection(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    shared: &Arc<HostSessionShared>,
    stop_flag: &Arc<AtomicBool>,
) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));

    let mut injector = OsInputInjector::new();
    let mut clipboard = OsClipboardBridge::new();
    let mut last_clipboard_poll = Instant::now();

    let require_pairing = shared.pairing.require_pairing();
    let mut authenticated = !require_pairing;
    let connected_at = Instant::now();
    const UNAUTH_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
    let mut challenge_nonce = shared.pairing.generate_nonce();
    let mut failed_pair_attempts: u8 = 0;
    let mut pending_handshake: Option<(VideoCodec, u16)> = None;

    if require_pairing && shared.pairing.is_peer_locked_out(peer_ip) {
        let locked = CompactControlPacket::PairResult {
            status: PairStatus::LockedOut,
            issued_token: None,
            message: "Too many failed pairing attempts; temporarily locked out.".to_string(),
        }
        .encode_framed();
        let _ = write_all_flush(&mut stream, &locked);
        return;
    }

    let complete_handshake =
        |stream: &mut TcpStream, codec: VideoCodec, client_udp_port: u16| {
            let udp_port = if client_udp_port == 0 {
                MEDIA_UDP_PORT
            } else {
                client_udp_port
            };
            if let Ok(mut target) = shared.active_client_udp.lock() {
                *target = Some(SocketAddr::new(peer_ip, udp_port));
            }
            if let Ok(mut codec_guard) = shared.negotiated_codec.lock() {
                *codec_guard = codec;
            }

            if let Ok(topo) = shared.topology.lock() {
                if let Ok(mut idrs) = shared.pending_idr_monitors.lock() {
                    for m in &topo.monitors {
                        idrs.push(m.monitor_id);
                    }
                }
                let monitors = handshake_monitors_from_topology(&topo);
                let initial_layout = build_default_arc_layout(&monitors);
                let resp = CompactControlPacket::HandshakeResponse {
                    negotiated_codec: codec,
                    audio_sample_rate_hz: 48_000,
                    audio_channels: 2,
                    monitors,
                    initial_layout,
                }
                .encode_framed();
                let _ = write_all_flush(stream, &resp);
            }

            info!(
                peer_udp = %SocketAddr::new(peer_ip, udp_port),
                codec = ?codec,
                "Completed authenticated client handshake; streaming UDP media"
            );
        };

    while !stop_flag.load(Ordering::Acquire) {
        if !authenticated && connected_at.elapsed() >= UNAUTH_HANDSHAKE_TIMEOUT {
            warn!(peer = %peer_ip, "Closing unauthenticated TCP connection after handshake timeout");
            break;
        }
        let body = match read_length_prefixed_body(&mut stream) {
            Ok(Some(b)) => b,
            Ok(None) => continue,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                // Poll local Windows 11 clipboard every 400 ms while authenticated
                if authenticated && last_clipboard_poll.elapsed() >= Duration::from_millis(400) {
                    last_clipboard_poll = Instant::now();
                    if let Some((sequence, text)) = clipboard.poll_local_change() {
                        let pkt = CompactControlPacket::ClipboardUpdate { sequence, text }
                            .encode_framed();
                        if write_all_flush(&mut stream, &pkt).is_err() {
                            break;
                        }
                    }
                }
                continue;
            }
            Err(_) => break,
        };

        let Some(packet) = CompactControlPacket::decode_body(&body) else {
            continue;
        };

        match packet {
            CompactControlPacket::HandshakeRequest {
                preferred_codec,
                client_udp_port,
                ..
            } => {
                if authenticated {
                    complete_handshake(&mut stream, preferred_codec, client_udp_port);
                } else {
                    pending_handshake = Some((preferred_codec, client_udp_port));
                    challenge_nonce = shared.pairing.generate_nonce();
                    let challenge = CompactControlPacket::PairChallenge {
                        nonce: challenge_nonce,
                        requires_pin: true,
                        host_id: shared.pairing.host_id().to_string(),
                    }
                    .encode_framed();
                    let _ = write_all_flush(&mut stream, &challenge);
                    info!(
                        peer = %peer_ip,
                        "Issued HMAC-SHA256 pairing challenge to connecting client"
                    );
                }
            }

            CompactControlPacket::PairAuth {
                client_id,
                hmac_proof,
            } => {
                if failed_pair_attempts >= MAX_PAIR_ATTEMPTS_PER_CONN
                    || shared.pairing.is_peer_locked_out(peer_ip)
                {
                    let locked = CompactControlPacket::PairResult {
                        status: PairStatus::LockedOut,
                        issued_token: None,
                        message: "Too many failed pairing attempts; temporarily locked out."
                            .to_string(),
                    }
                    .encode_framed();
                    let _ = write_all_flush(&mut stream, &locked);
                    break;
                }

                let outcome = shared.pairing.verify_auth_for_peer(
                    peer_ip,
                    &challenge_nonce,
                    &client_id,
                    &hmac_proof,
                );
                let result_pkt = CompactControlPacket::PairResult {
                    status: outcome.status,
                    issued_token: outcome.issued_token,
                    message: outcome.message.clone(),
                }
                .encode_framed();
                let _ = write_all_flush(&mut stream, &result_pkt);

                if outcome.status == PairStatus::Ok {
                    authenticated = true;
                    info!(
                        peer = %peer_ip,
                        client_id = %client_id,
                        "Client passed HMAC-SHA256 pairing verification"
                    );
                    if let Some((codec, udp_port)) = pending_handshake.take() {
                        complete_handshake(&mut stream, codec, udp_port);
                    }
                } else {
                    failed_pair_attempts = failed_pair_attempts.saturating_add(1);
                    warn!(
                        peer = %peer_ip,
                        client_id = %client_id,
                        attempts = failed_pair_attempts,
                        "Rejected unauthenticated pairing attempt"
                    );
                    if outcome.status == PairStatus::LockedOut {
                        break;
                    }
                }
            }

            CompactControlPacket::PointerEvent {
                monitor_id,
                u,
                v,
                buttons_mask,
                scroll_delta_y,
            } => {
                if !authenticated {
                    warn!(peer = %peer_ip, "Blocked unauthenticated PointerEvent");
                    continue;
                }
                if let Ok(topo) = shared.topology.lock() {
                    if let Err(e) = injector.inject_pointer_event(
                        &topo,
                        monitor_id,
                        u,
                        v,
                        buttons_mask,
                        scroll_delta_y,
                    ) {
                        warn!("SendInput pointer injection failed: {e}");
                    }
                }
            }

            CompactControlPacket::KeyEvent {
                key_code,
                is_down,
                modifiers_mask,
            } => {
                if !authenticated {
                    warn!(peer = %peer_ip, "Blocked unauthenticated KeyEvent");
                    continue;
                }
                if let Err(e) = injector.inject_key_event(key_code, is_down, modifiers_mask) {
                    warn!("SendInput keyboard injection failed: {e}");
                }
            }

            CompactControlPacket::ClipboardUpdate { text, .. } => {
                if !authenticated {
                    warn!(peer = %peer_ip, "Blocked unauthenticated ClipboardUpdate");
                    continue;
                }
                if let Err(e) = clipboard.apply_remote_text(&text) {
                    warn!("Failed to apply remote clipboard text: {e}");
                } else {
                    info!(bytes = text.len(), "Synced remote clipboard to Windows 11");
                }
            }

            CompactControlPacket::RequestKeyframe { monitor_id } => {
                if authenticated {
                    if let Ok(mut idrs) = shared.pending_idr_monitors.lock() {
                        if !idrs.contains(&monitor_id) && idrs.len() < 16 {
                            idrs.push(monitor_id);
                        }
                    }
                }
            }

            CompactControlPacket::LayoutUpdate { .. } => {}

            CompactControlPacket::Ping { client_timestamp_us } => {
                let pong = CompactControlPacket::Pong {
                    client_timestamp_us,
                    host_qpc_us: qpc_now_us(),
                }
                .encode_framed();
                let _ = write_all_flush(&mut stream, &pong);
            }

            CompactControlPacket::HandshakeResponse { .. }
            | CompactControlPacket::Pong { .. }
            | CompactControlPacket::PairChallenge { .. }
            | CompactControlPacket::PairResult { .. } => {}
        }
    }

    // Never leave virtual mouse buttons stuck down if client disconnects mid-drag
    injector.release_all_buttons();
}
