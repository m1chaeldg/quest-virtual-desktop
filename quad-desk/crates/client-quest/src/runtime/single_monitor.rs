//! Milestone 1 — End-to-End Single-Monitor Zero-Copy Video Pipeline Runtime for Meta Quest 3.
//!
//! Wires together:
//! - Headless `XR_KHR_vulkan_enable2` OpenXR session (`QuestVulkanSession` — zero scene shaders)
//! - **Layer 0:** `XR_FB_passthrough` full-room color passthrough (`QuestPassthrough`)
//! - **Layer 1:** 1 `XrCompositionLayerQuad` backed directly by `XR_KHR_android_surface_swapchain`
//!   + `ANativeWindow_fromSurface` + `AMediaCodec` (`video/hevc`) for **Monitor 0**
//! - Automatic UDP `:9940` LAN host discovery → TCP `:9941` HEVC handshake → UDP `:9942` chunk
//!   reassembly → zero-copy `AMediaCodec_releaseOutputBuffer(..., true)` with instant IDR recovery.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use android_activity::{AndroidApp, MainEvent, PollEvent};
use quad_desk_protocol::{
    HandshakeMonitorInfo, SpatialQuadLayout, VideoCodec, CONTROL_TCP_PORT, MEDIA_UDP_PORT,
};
use tracing::{error, info, warn};

use crate::compositor::{
    BlendModePreference, CompositorFrameLoop, MonitorLayerSurface, QuestPassthrough,
};
use crate::error::ClientError;
use crate::interaction::{PairingCredentials, QuestControlClient};
use crate::net::discover_windows_hosts;
use crate::runtime::HostLayoutStore;
use crate::video::{
    MonitorDecodeSpec, MultiMonitorDecodeManager, VideoIngressAction, ZeroCopyMonitorSurface,
};
use crate::xr::{QuestVulkanSession, QuestXrInstance, SessionEventOutcome};

/// Live Monitor 0 streaming state owned while connected to the Windows 11 host.
struct ActiveMonitor0Stream {
    stop_flag: Arc<AtomicBool>,
    udp_thread: Option<JoinHandle<()>>,
    decode_mgr: Arc<Mutex<MultiMonitorDecodeManager<ZeroCopyMonitorSurface>>>,
    monitor_surface: MonitorLayerSurface,
    rendered_frames_counter: Arc<AtomicU64>,
}

impl ActiveMonitor0Stream {
    fn connect_and_start(
        xr_instance: &QuestXrInstance,
        session: &QuestVulkanSession,
        host_control_addr: SocketAddr,
        credentials: &PairingCredentials,
        host_store: Option<&mut HostLayoutStore>,
    ) -> Result<Self, ClientError> {
        // 1. Bind local UDP :9942 media receiver before TCP handshake so we never miss the first IDR
        let udp_socket = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], MEDIA_UDP_PORT)))
            .or_else(|_| UdpSocket::bind("0.0.0.0:0"))
            .map_err(|e| ClientError::Android(format!("bind UDP media socket: {e}")))?;
        let local_udp_port = udp_socket
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(MEDIA_UDP_PORT);
        let _ = udp_socket.set_read_timeout(Some(Duration::from_millis(15)));

        // 2. Encrypted TCP :9941 handshake negotiating HEVC + Monitor 0 geometry
        let (control_client, negotiated) = QuestControlClient::connect_with_credentials(
            host_control_addr,
            VideoCodec::Hevc,
            local_udp_port,
            1,
            credentials,
        )?;
        if let (Some(store), Some(tok), Some(h_id)) = (
            host_store,
            negotiated.issued_token,
            negotiated.host_id.as_deref(),
        ) {
            store.save_pairing_token(h_id, tok);
        }
        let mut media_cipher = control_client.clone_media_cipher();

        let mon0 = negotiated
            .monitors
            .iter()
            .copied()
            .find(|m| m.monitor_id == 0)
            .or_else(|| negotiated.monitors.first().copied())
            .unwrap_or(HandshakeMonitorInfo {
                monitor_id: 0,
                width: 1920,
                height: 1080,
                refresh_hz: 60,
                virtual_x: 0,
                virtual_y: 0,
                is_primary: true,
            });

        let spec = MonitorDecodeSpec::from_handshake(mon0, negotiated.codec);
        let zero_copy_surface =
            ZeroCopyMonitorSurface::create(xr_instance, session.raw_session(), spec)?;

        let aspect = (mon0.height as f32 / mon0.width.max(1) as f32).clamp(0.35, 1.0);
        let layout = SpatialQuadLayout {
            monitor_id: mon0.monitor_id,
            distance_m: 1.30,
            yaw_deg: 0.0,
            width_m: 1.20,
            height_m: 1.20 * aspect,
            curved_cylinder: false,
        };
        let monitor_surface = MonitorLayerSurface::from_arc_layout(
            layout,
            zero_copy_surface.raw_swapchain(),
            mon0.width as i32,
            mon0.height as i32,
            0.0,
            false,
        );

        let mut mgr = MultiMonitorDecodeManager::new();
        mgr.register_monitor(spec, zero_copy_surface);
        let decode_mgr = Arc::new(Mutex::new(mgr));
        let control = Arc::new(Mutex::new(control_client));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let rendered_frames_counter = Arc::new(AtomicU64::new(0));

        // 3. Dedicated AES-256-GCM authenticated UDP :9942 ingress thread -> FrameReassembler -> AMediaCodec -> XrSwapchain
        let rx_mgr = Arc::clone(&decode_mgr);
        let rx_ctrl = Arc::clone(&control);
        let rx_stop = Arc::clone(&stop_flag);
        let rx_count = Arc::clone(&rendered_frames_counter);

        let expected_host_ip = host_control_addr.ip();

        let udp_thread = std::thread::Builder::new()
            .name("quaddesk-m1-udp-rx".to_string())
            .spawn(move || {
                let mut datagram_buf = [0u8; 2048];
                while !rx_stop.load(Ordering::Acquire) {
                    let (len, src_addr) = match udp_socket.recv_from(&mut datagram_buf) {
                        Ok(res) => res,
                        Err(ref e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                || e.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            continue;
                        }
                        Err(e) => {
                            warn!(error = %e, "UDP :9942 recv error");
                            continue;
                        }
                    };
                    if src_addr.ip() != expected_host_ip {
                        continue;
                    }

                    // Strictly require authenticated AES-256-GCM "QDE1" encryption + anti-replay
                    let Some(plain) = media_cipher.decrypt_datagram(&datagram_buf[..len]) else {
                        continue;
                    };

                    let action = {
                        let Ok(mut guard) = rx_mgr.lock() else {
                            continue;
                        };
                        match guard.push_udp_datagram(&plain) {
                            Ok(a) => a,
                            Err(e) => {
                                warn!(error = %e, "AMediaCodec zero-copy decode error");
                                VideoIngressAction::Ignored
                            }
                        }
                    };

                    match action {
                        VideoIngressAction::DecodedAndRendered { .. } => {
                            rx_count.fetch_add(1, Ordering::Relaxed);
                        }
                        VideoIngressAction::RequestIdrKeyframe { monitor_id } => {
                            if let Ok(mut c) = rx_ctrl.lock() {
                                let _ = c.request_keyframe(monitor_id);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| ClientError::Android(format!("spawn UDP video ingress thread: {e}")))?;

        info!(
            host = %host_control_addr,
            monitor_id = mon0.monitor_id,
            resolution = %format!("{}x{}@{}Hz", mon0.width, mon0.height, mon0.refresh_hz),
            codec = ?negotiated.codec,
            local_udp_port,
            "Milestone 1 Monitor 0 zero-copy HEVC -> XrSwapchain stream active"
        );

        Ok(Self {
            stop_flag,
            udp_thread: Some(udp_thread),
            decode_mgr,
            monitor_surface,
            rendered_frames_counter,
        })
    }

    fn poll_render_before_submit(&self) {
        if let Ok(mut guard) = self.decode_mgr.try_lock() {
            if let Ok(updated) = guard.poll_render_all() {
                if !updated.is_empty() {
                    self.rendered_frames_counter
                        .fetch_add(updated.len() as u64, Ordering::Relaxed);
                }
            }
        }
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.udp_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ActiveMonitor0Stream {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Executes Milestone 1 on Meta Quest 3:
/// Color Passthrough (`Layer 0`) + 1 Zero-Copy Monitor 0 `XrCompositionLayerQuad` (`Layer 1`)
/// at 1080p/1440p @ 60 FPS with zero GPU shader passes.
pub struct SingleMonitorQuestRuntime;

impl SingleMonitorQuestRuntime {
    pub fn run(app: &AndroidApp, xr_instance: &QuestXrInstance) -> Result<(), ClientError> {
        let mut session = QuestVulkanSession::create(xr_instance)?;
        let passthrough = QuestPassthrough::start(xr_instance, session.raw_session())?;

        let caps = xr_instance.capabilities();
        let mut frame_loop = CompositorFrameLoop::new(
            xr_instance.instance(),
            session.raw_session(),
            caps.max_layer_count,
            caps.negotiated_extensions.composition_layer_cylinder,
            BlendModePreference::Opaque,
        );

        let mut host_store = app
            .internal_data_path()
            .map(|dir| HostLayoutStore::load(dir.join("quaddesk_hosts.txt")));
        let mut active_stream: Option<ActiveMonitor0Stream> = None;
        let mut last_discovery_attempt = Instant::now() - Duration::from_secs(10);
        let mut last_fps_log = Instant::now();
        let mut last_frame_total: u64 = 0;
        let mut should_exit = false;

        info!(
            paired_hosts = host_store.as_ref().map_or(0, HostLayoutStore::trusted_host_count),
            "Entering Milestone 1 OpenXR frame loop (Layer 0 Passthrough + Layer 1 Monitor 0 Quad)"
        );

        while !should_exit {
            // 1. Pump Android NativeActivity lifecycle events
            app.poll_events(Some(Duration::from_millis(0)), |event| {
                if let PollEvent::Main(MainEvent::Destroy) = event {
                    should_exit = true;
                }
            });
            if should_exit {
                break;
            }

            // 2. Pump OpenXR session state events (READY -> xrBeginSession, STOPPING -> xrEndSession)
            match session.poll_events()? {
                SessionEventOutcome::ExitRequested => break,
                SessionEventOutcome::Continue { session_running } => {
                    if !session_running {
                        std::thread::sleep(Duration::from_millis(16));
                        continue;
                    }
                }
            }

            // 3. Auto-connect ONLY to USB-C ADB loopback (127.0.0.1) or previously paired LAN hosts
            if active_stream.is_none() && last_discovery_attempt.elapsed() >= Duration::from_secs(2)
            {
                last_discovery_attempt = Instant::now();

                let usb_addr = SocketAddr::from(([127, 0, 0, 1], CONTROL_TCP_PORT));
                let usb_creds = PairingCredentials {
                    client_id: "quest3-openxr".to_string(),
                    saved_token: None,
                    pin_code: None,
                    expected_host_id: None,
                };
                if let Ok(stream) = ActiveMonitor0Stream::connect_and_start(
                    xr_instance,
                    &session,
                    usb_addr,
                    &usb_creds,
                    host_store.as_mut(),
                ) {
                    info!(control = %usb_addr, "Connected over trusted USB-C loopback tunnel");
                    active_stream = Some(stream);
                } else {
                    match discover_windows_hosts(Duration::from_millis(250)) {
                        Ok(endpoints) => {
                            for endpoint in endpoints {
                                let creds = match host_store.as_ref() {
                                    Some(store) => store.auto_connect_credentials_for(
                                        endpoint.control_addr,
                                        &endpoint.hostname,
                                    ),
                                    None if endpoint.control_addr.ip().is_loopback() => {
                                        Some(usb_creds.clone())
                                    }
                                    None => None,
                                };
                                let Some(creds) = creds else {
                                    warn!(
                                        hostname = %endpoint.hostname,
                                        control = %endpoint.control_addr,
                                        "Ignoring unpaired LAN host beacon; only previously paired hosts or USB-C loopback (127.0.0.1) may auto-connect"
                                    );
                                    continue;
                                };
                                info!(
                                    hostname = %endpoint.hostname,
                                    control = %endpoint.control_addr,
                                    "Connecting to paired Windows 11 QuadDesk host; starting Monitor 0 stream"
                                );
                                match ActiveMonitor0Stream::connect_and_start(
                                    xr_instance,
                                    &session,
                                    endpoint.control_addr,
                                    &creds,
                                    host_store.as_mut(),
                                ) {
                                    Ok(stream) => {
                                        active_stream = Some(stream);
                                        break;
                                    }
                                    Err(err) => {
                                        warn!(error = %err, "Failed to start Monitor 0 zero-copy stream");
                                    }
                                }
                            }
                        }
                        Err(err) => warn!(error = %err, "Host discovery probe failed"),
                    }
                }
            }

            // 4. Painter's Algorithm compositor tick: Layer 0 (Passthrough) + Layer 1 (Monitor 0 Quad)
            let monitor_slice: &[MonitorLayerSurface] = match active_stream.as_ref() {
                Some(s) => core::slice::from_ref(&s.monitor_surface),
                None => &[],
            };

            if let Err(err) = frame_loop.tick_frame(
                session.local_space(),
                Some(passthrough.raw_layer()),
                monitor_slice,
                None, // Zero projection overlay in Milestone 1 -> near-0% Adreno GPU load
                |_predicted_display_ns| {
                    if let Some(ref stream) = active_stream {
                        stream.poll_render_before_submit();
                    }
                },
            ) {
                error!(error = %err, "OpenXR compositor frame tick failed");
                break;
            }

            // 5. Log decoded 60 FPS video telemetry every 5 seconds
            if last_fps_log.elapsed() >= Duration::from_secs(5) {
                if let Some(ref stream) = active_stream {
                    let now_total = stream.rendered_frames_counter.load(Ordering::Relaxed);
                    let secs = last_fps_log.elapsed().as_secs_f64().max(0.001);
                    let fps = (now_total.saturating_sub(last_frame_total) as f64) / secs;
                    last_frame_total = now_total;
                    info!(
                        monitor0_decoded_fps = format!("{fps:.1}"),
                        total_frames = now_total,
                        "Milestone 1 Quest 3 zero-copy surface telemetry"
                    );
                }
                last_fps_log = Instant::now();
            }
        }

        drop(active_stream);
        drop(passthrough);
        drop(session);
        Ok(())
    }
}
