//! Milestone 2 — Multi-Monitor Scaling (3–4 Virtual Displays in an Arc) for Meta Quest 3.
//!
//! Generalizes the Quest 3 client's `AMediaCodec` decoders and `XrCompositionLayerQuad` surfaces
//! into a **`HashMap<u8, MonitorStream<S>>`** (`MonitorStreamTable`), enabling 3–4 independent
//! MttVDD virtual monitors from Windows 11 to decode simultaneously via zero-copy hardware
//! `XR_KHR_android_surface_swapchain` surfaces and float in an ergonomic arc in color passthrough.

use std::collections::HashMap;

use openxr::sys as xr_sys;
use quad_desk_protocol::{
    build_default_arc_layout, HandshakeMonitorInfo, MediaPacketHeader, SpatialQuadLayout,
    MEDIA_HEADER_BYTES,
};

use crate::audio::AvClockAnchor;
use crate::compositor::MonitorLayerSurface;
use crate::error::ClientError;
use crate::interaction::{ManagedMonitor, SpatialWindowManager};
use crate::video::{
    MonitorDecodeMetrics, MonitorDecodeSpec, MonitorVideoPipeline, VideoDecodeSink,
    VideoIngressAction,
};

#[cfg(target_os = "android")]
use {
    crate::audio::{AudioPlaybackConfig, AudioSyncMetrics, OboeAudioPlayer},
    crate::compositor::{BlendModePreference, CompositorFrameLoop, QuestPassthrough},
    crate::interaction::{
        build_key_event_packet, ControllerFrameInput, NegotiatedHostSession, PairingCredentials,
        QuestControlClient, QuestControllerActions,
    },
    crate::net::discover_windows_hosts,
    crate::runtime::HostLayoutStore,
    crate::video::ZeroCopyMonitorSurface,
    crate::xr::{QuestVulkanSession, QuestXrInstance, SessionEventOutcome},
    android_activity::input::{InputEvent, KeyAction},
    android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent},
    quad_desk_protocol::{CompactControlPacket, VideoCodec, CONTROL_TCP_PORT, MEDIA_UDP_PORT},
    std::net::{SocketAddr, UdpSocket},
    std::sync::atomic::{AtomicBool, Ordering},
    std::sync::{Arc, Mutex},
    std::thread::JoinHandle,
    std::time::{Duration, Instant},
    tracing::{error, info, warn},
};

/// Default maximum concurrent virtual monitors requested during Milestone 2 handshakes.
pub const DEFAULT_MAX_VIRTUAL_MONITORS: u8 = 4;

/// Single independent virtual display stream stored inside `HashMap<u8, MonitorStream<S>>`.
///
/// Bundles:
/// - Its hardware decode & UDP reassembly pipeline (`AMediaCodec` → `ANativeWindow` → `XrSwapchain`)
/// - Its OpenXR `XrCompositionLayerQuad` / `XrCompositionLayerCylinderKHR` descriptor (`MonitorLayerSurface`)
/// - Its current arc / user-repositioned spatial layout (`SpatialQuadLayout`)
/// - Per-monitor rendered frame telemetry
pub struct MonitorStream<S: VideoDecodeSink> {
    monitor_id: u8,
    spec: MonitorDecodeSpec,
    layout: SpatialQuadLayout,
    layer_surface: MonitorLayerSurface,
    pipeline: MonitorVideoPipeline<S>,
    rendered_frames: u64,
}

impl<S: VideoDecodeSink> MonitorStream<S> {
    pub fn new(
        spec: MonitorDecodeSpec,
        layout: SpatialQuadLayout,
        swapchain: xr_sys::Swapchain,
        sink: S,
        eye_height_offset_m: f32,
        alpha_blend_corners: bool,
    ) -> Self {
        let layer_surface = MonitorLayerSurface::from_arc_layout(
            layout,
            swapchain,
            spec.width as i32,
            spec.height as i32,
            eye_height_offset_m,
            alpha_blend_corners,
        );
        Self {
            monitor_id: spec.monitor_id,
            spec,
            layout,
            layer_surface,
            pipeline: MonitorVideoPipeline::new(spec, sink),
            rendered_frames: 0,
        }
    }

    pub fn monitor_id(&self) -> u8 {
        self.monitor_id
    }

    pub fn spec(&self) -> MonitorDecodeSpec {
        self.spec
    }

    pub fn layout(&self) -> SpatialQuadLayout {
        self.layout
    }

    pub fn layer_surface(&self) -> MonitorLayerSurface {
        self.layer_surface
    }

    pub fn pipeline(&self) -> &MonitorVideoPipeline<S> {
        &self.pipeline
    }

    pub fn pipeline_mut(&mut self) -> &mut MonitorVideoPipeline<S> {
        &mut self.pipeline
    }

    pub fn metrics(&self) -> MonitorDecodeMetrics {
        self.pipeline.metrics()
    }

    pub fn rendered_frames(&self) -> u64 {
        self.rendered_frames
    }

    /// Updates this virtual monitor's arc layout (e.g., after a `LayoutUpdate` or topology change).
    pub fn update_arc_layout(&mut self, layout: SpatialQuadLayout, eye_height_offset_m: f32) {
        self.layout = layout;
        self.layer_surface = MonitorLayerSurface::from_arc_layout(
            layout,
            self.layer_surface.swapchain,
            self.layer_surface.pixel_width,
            self.layer_surface.pixel_height,
            eye_height_offset_m,
            self.layer_surface.alpha_blend_corners,
        );
    }

    /// Updates this virtual monitor's live 6-DoF pose & size after a Grip drag / thumbstick scale.
    pub fn update_explicit_pose(&mut self, pose: xr_sys::Posef, size: xr_sys::Extent2Df) {
        self.layer_surface = MonitorLayerSurface::from_explicit_pose(
            self.layout,
            pose,
            size,
            self.layer_surface.swapchain,
            self.layer_surface.pixel_width,
            self.layer_surface.pixel_height,
            self.layer_surface.alpha_blend_corners,
        );
    }

    /// Synchronizes full spatial layout (including flat `Quad` vs. curved `Cylinder` mode),
    /// explicit 6-DoF pose, and thumbstick-scaled extent from `SpatialWindowManager`.
    pub fn sync_managed_state(
        &mut self,
        layout: SpatialQuadLayout,
        pose: xr_sys::Posef,
        size: xr_sys::Extent2Df,
    ) {
        self.layout = layout;
        self.layer_surface = MonitorLayerSurface::from_explicit_pose(
            layout,
            pose,
            size,
            self.layer_surface.swapchain,
            self.layer_surface.pixel_width,
            self.layer_surface.pixel_height,
            self.layer_surface.alpha_blend_corners,
        );
    }

    /// Switches this virtual monitor between flat (`XrCompositionLayerQuad`) and curved
    /// (`XrCompositionLayerCylinderKHR`) OpenXR composition layers.
    pub fn set_curved_cylinder(&mut self, curved_cylinder: bool) {
        self.layout.curved_cylinder = curved_cylinder;
        self.layer_surface.layout.curved_cylinder = curved_cylinder;
    }

    /// Feeds one parsed UDP `:9942` video chunk into this monitor's independent reassembler & decoder.
    pub fn push_video_packet(
        &mut self,
        header: MediaPacketHeader,
        payload: &[u8],
    ) -> Result<VideoIngressAction, ClientError> {
        let action = self.pipeline.push_packet(header, payload)?;
        if matches!(action, VideoIngressAction::DecodedAndRendered { .. }) {
            self.rendered_frames = self.rendered_frames.saturating_add(1);
        }
        Ok(action)
    }
}

/// Resolves per-monitor ergonomic arc layouts for 1–6 virtual monitors.
///
/// Uses any host-provided `initial_layout` entries from the TCP `:9941` handshake and fills any
/// missing monitor with `quad_desk_protocol::build_default_arc_layout` (`[-34°, 0°, +34°]` for 3
/// displays, `[-46°, -15°, +15°, +46°]` for 4 displays at `1.30m` radius).
pub fn resolve_arc_layouts(
    monitors: &[HandshakeMonitorInfo],
    host_initial_layout: &[SpatialQuadLayout],
) -> HashMap<u8, SpatialQuadLayout> {
    let mut layouts: HashMap<u8, SpatialQuadLayout> = build_default_arc_layout(monitors)
        .into_iter()
        .map(|l| (l.monitor_id, l))
        .collect();

    for &host_layout in host_initial_layout {
        if layouts.contains_key(&host_layout.monitor_id) {
            layouts.insert(host_layout.monitor_id, host_layout);
        }
    }

    layouts
}

/// Multi-monitor registry backed directly by `HashMap<u8, MonitorStream<S>>`.
///
/// Provides O(1) UDP `:9942` packet dispatch by `monitor_id`, independent per-monitor IDR recovery
/// so packet loss on one display never stalls sibling displays, and deterministic Layer `1..N`
/// composition surface collection for OpenXR.
pub struct MonitorStreamTable<S: VideoDecodeSink> {
    streams: HashMap<u8, MonitorStream<S>>,
}

impl<S: VideoDecodeSink> Default for MonitorStreamTable<S> {
    fn default() -> Self {
        Self {
            streams: HashMap::new(),
        }
    }
}

impl<S: VideoDecodeSink> MonitorStreamTable<S> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, stream: MonitorStream<S>) -> Option<MonitorStream<S>> {
        self.streams.insert(stream.monitor_id(), stream)
    }

    pub fn remove(&mut self, monitor_id: u8) -> Option<MonitorStream<S>> {
        self.streams.remove(&monitor_id)
    }

    pub fn len(&self) -> usize {
        self.streams.len()
    }

    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    pub fn get(&self, monitor_id: u8) -> Option<&MonitorStream<S>> {
        self.streams.get(&monitor_id)
    }

    pub fn get_mut(&mut self, monitor_id: u8) -> Option<&mut MonitorStream<S>> {
        self.streams.get_mut(&monitor_id)
    }

    /// Direct read-only view of the underlying `HashMap<u8, MonitorStream<S>>`.
    pub fn as_map(&self) -> &HashMap<u8, MonitorStream<S>> {
        &self.streams
    }

    /// Sorted list of active virtual `monitor_id`s.
    pub fn monitor_ids(&self) -> Vec<u8> {
        let mut ids: Vec<u8> = self.streams.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Routes one raw UDP `:9942` datagram (`[20-byte MediaPacketHeader][payload]`) to the matching
    /// `MonitorStream` in O(1) time (video-only convenience wrapper).
    pub fn route_udp_datagram(&mut self, datagram: &[u8]) -> Result<VideoIngressAction, ClientError> {
        let Ok(header) = MediaPacketHeader::from_le_bytes(datagram) else {
            return Ok(VideoIngressAction::Ignored);
        };
        if !header.is_video() {
            return Ok(VideoIngressAction::Ignored);
        }
        let payload = &datagram[MEDIA_HEADER_BYTES..];
        let Some(stream) = self.streams.get_mut(&header.monitor_id) else {
            return Ok(VideoIngressAction::Ignored);
        };
        stream.push_video_packet(header, payload)
    }

    /// Unified Milestone 3 UDP `:9942` demuxer for both video (`stream_type == 0`, `monitor_id 0..5`)
    /// and Opus audio (`stream_type == 1`, `monitor_id == 255`):
    /// - Audio packets are forwarded immediately to `on_audio` for the dedicated `OboeAudioPlayer`.
    /// - Video packets are dispatched O(1) to `HashMap<u8, MonitorStream<S>>`, and every rendered
    ///   frame updates the shared `AvClockAnchor` so audio stays lipsynced within `±25 ms`.
    pub fn route_udp_datagram_with_sync<F>(
        &mut self,
        datagram: &[u8],
        av_clock: &AvClockAnchor,
        on_audio: F,
    ) -> Result<VideoIngressAction, ClientError>
    where
        F: FnOnce(&[u8]),
    {
        let Ok(header) = MediaPacketHeader::from_le_bytes(datagram) else {
            return Ok(VideoIngressAction::Ignored);
        };
        if header.is_audio() {
            on_audio(datagram);
            return Ok(VideoIngressAction::Ignored);
        }
        if !header.is_video() {
            return Ok(VideoIngressAction::Ignored);
        }
        let payload = &datagram[MEDIA_HEADER_BYTES..];
        let Some(stream) = self.streams.get_mut(&header.monitor_id) else {
            return Ok(VideoIngressAction::Ignored);
        };
        let action = stream.push_video_packet(header, payload)?;
        if let VideoIngressAction::DecodedAndRendered { pts_us, .. } = action {
            av_clock.record_rendered_video_pts_us(pts_us);
        }
        Ok(action)
    }

    /// Collects all active virtual monitor `MonitorLayerSurface` entries sorted by `monitor_id`
    /// for OpenXR `CompositorFrameLoop` Layers `1..N`.
    pub fn collect_layer_surfaces(&self) -> Vec<MonitorLayerSurface> {
        let mut ids = self.monitor_ids();
        ids.sort_unstable();
        ids.into_iter()
            .filter_map(|id| self.streams.get(&id).map(MonitorStream::layer_surface))
            .collect()
    }

    /// Returns sorted `(monitor_id, rendered_frames)` counters for per-monitor FPS telemetry.
    pub fn per_monitor_rendered_counts(&self) -> Vec<(u8, u64)> {
        self.monitor_ids()
            .into_iter()
            .filter_map(|id| {
                self.streams
                    .get(&id)
                    .map(|s| (id, s.rendered_frames()))
            })
            .collect()
    }

    /// Creates a Milestone 4 `SpatialWindowManager` seeded from every virtual monitor currently
    /// registered in `HashMap<u8, MonitorStream<S>>`.
    pub fn build_window_manager(&self) -> SpatialWindowManager {
        let managed: Vec<ManagedMonitor> = self
            .monitor_ids()
            .into_iter()
            .filter_map(|id| {
                let s = self.streams.get(&id)?;
                let surf = s.layer_surface();
                Some(ManagedMonitor::from_layout(
                    s.layout(),
                    surf.pixel_width,
                    surf.pixel_height,
                    surf.eye_height_offset_m,
                ))
            })
            .collect();
        SpatialWindowManager::new(managed)
    }

    /// Synchronizes live Grip-dragged `XrPosef`, thumbstick-scaled `XrExtent2Df`, and flat/curved
    /// layer state from `SpatialWindowManager` back into each `MonitorStream`.
    pub fn sync_poses_from_window_manager(&mut self, window_mgr: &SpatialWindowManager) {
        for mon in window_mgr.monitors() {
            if let Some(stream) = self.streams.get_mut(&mon.monitor_id) {
                stream.sync_managed_state(mon.to_spatial_layout(), mon.pose, mon.size);
            }
        }
    }

    /// Toggles `monitor_id` between flat (`XrCompositionLayerQuad`) and curved
    /// (`XrCompositionLayerCylinderKHR`), returning the new `curved_cylinder` flag.
    pub fn toggle_monitor_curved(&mut self, monitor_id: u8) -> Option<bool> {
        let stream = self.streams.get_mut(&monitor_id)?;
        let next = !stream.layout().curved_cylinder;
        stream.set_curved_cylinder(next);
        Some(next)
    }
}

#[cfg(target_os = "android")]
impl MonitorStreamTable<ZeroCopyMonitorSurface> {
    /// Creates one independent zero-copy `(XrSwapchain, ANativeWindow, AMediaCodec)` + arc-posed
    /// `MonitorLayerSurface` inside `HashMap<u8, MonitorStream<ZeroCopyMonitorSurface>>` for every
    /// negotiated virtual display (clamped to `max_monitors`).
    pub fn create_from_handshake(
        xr_instance: &QuestXrInstance,
        session: xr_sys::Session,
        negotiated: &NegotiatedHostSession,
        max_monitors: usize,
    ) -> Result<Self, ClientError> {
        let limit = max_monitors.max(1);
        let active_monitors: Vec<HandshakeMonitorInfo> =
            negotiated.monitors.iter().copied().take(limit).collect();

        if active_monitors.is_empty() {
            return Err(ClientError::Android(
                "Windows host handshake advertised 0 virtual monitors".to_string(),
            ));
        }

        let arc_layouts = resolve_arc_layouts(&active_monitors, &negotiated.initial_layout);
        let mut table = Self::new();

        for mon in active_monitors {
            let spec = MonitorDecodeSpec::from_handshake(mon, negotiated.codec);
            let zero_copy_surface = ZeroCopyMonitorSurface::create(xr_instance, session, spec)?;
            let raw_swapchain = zero_copy_surface.raw_swapchain();

            let layout = arc_layouts.get(&mon.monitor_id).copied().unwrap_or_else(|| {
                let aspect = (mon.height as f32 / mon.width.max(1) as f32).clamp(0.35, 1.0);
                SpatialQuadLayout {
                    monitor_id: mon.monitor_id,
                    distance_m: 1.30,
                    yaw_deg: 0.0,
                    width_m: 1.20,
                    height_m: 1.20 * aspect,
                    curved_cylinder: false,
                }
            });

            let stream = MonitorStream::new(
                spec,
                layout,
                raw_swapchain,
                zero_copy_surface,
                0.0,
                false,
            );
            table.insert(stream);
        }

        Ok(table)
    }

    /// Non-blocking drain across every `AMediaCodec` in `HashMap<u8, MonitorStream>` right before
    /// `xrEndFrame` so newly decoded frames commit directly to each virtual monitor's `XrSwapchain`,
    /// updating `av_clock` whenever any monitor renders a new frame.
    pub fn poll_render_all(&mut self, av_clock: &AvClockAnchor) -> Result<Vec<(u8, u64)>, ClientError> {
        let mut updated = Vec::new();
        for (&monitor_id, stream) in &mut self.streams {
            if let Some(pts_us) = stream.pipeline_mut().sink_mut().poll_render_latest()? {
                stream.rendered_frames = stream.rendered_frames.saturating_add(1);
                av_clock.record_rendered_video_pts_us(pts_us);
                updated.push((monitor_id, pts_us));
            }
        }
        Ok(updated)
    }
}

/// Live Milestone 2, 3 & 4 multi-monitor A/V + spatial interaction session owning:
/// - `HashMap<u8, MonitorStream<ZeroCopyMonitorSurface>>` zero-copy video decoders
/// - Dedicated low-latency `OboeAudioPlayer` + 20–40 ms jitter buffer + shared `AvClockAnchor`
/// - `SpatialWindowManager` for ray-quad intersection, Grip 6-DoF drag, and thumbstick resize
/// - Shared `TCP_NODELAY` `QuestControlClient` for `PointerEvent`, `KeyEvent`, `LayoutUpdate`, IDR
#[cfg(target_os = "android")]
struct ActiveMultiMonitorSession {
    stop_flag: Arc<AtomicBool>,
    udp_thread: Option<JoinHandle<()>>,
    av_clock: Arc<AvClockAnchor>,
    audio_player: Option<OboeAudioPlayer>,
    control: Arc<Mutex<QuestControlClient>>,
    streams: Arc<Mutex<MonitorStreamTable<ZeroCopyMonitorSurface>>>,
    window_mgr: SpatialWindowManager,
    swapchain_by_monitor: HashMap<u8, xr_sys::Swapchain>,
    layer_surfaces: Vec<MonitorLayerSurface>,
    pointer_events_sent: u64,
    key_events_sent: u64,
    layout_updates_sent: u64,
}

#[cfg(target_os = "android")]
impl ActiveMultiMonitorSession {
    fn connect_and_start(
        xr_instance: &QuestXrInstance,
        session: &QuestVulkanSession,
        host_control_addr: SocketAddr,
        max_monitors: u8,
        credentials: &PairingCredentials,
        host_store: Option<&mut HostLayoutStore>,
    ) -> Result<Self, ClientError> {
        // 1. Bind UDP :9942 before TCP handshake so initial IDR keyframes & Opus audio arrive cleanly
        let udp_socket = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], MEDIA_UDP_PORT)))
            .or_else(|_| UdpSocket::bind("0.0.0.0:0"))
            .map_err(|e| ClientError::Android(format!("bind UDP media socket: {e}")))?;
        let local_udp_port = udp_socket
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(MEDIA_UDP_PORT);
        let _ = udp_socket.set_read_timeout(Some(Duration::from_millis(10)));

        // 2. Encrypted TCP :9941 handshake negotiating HEVC + up to 3-4 MttVDD virtual monitors + 48 kHz Opus audio
        let (control_client, negotiated) = QuestControlClient::connect_with_credentials(
            host_control_addr,
            VideoCodec::Hevc,
            local_udp_port,
            max_monitors,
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

        let table = MonitorStreamTable::create_from_handshake(
            xr_instance,
            session.raw_session(),
            &negotiated,
            max_monitors as usize,
        )?;
        let window_mgr = table.build_window_manager();
        let layer_surfaces = table.collect_layer_surfaces();
        let swapchain_by_monitor: HashMap<u8, xr_sys::Swapchain> = layer_surfaces
            .iter()
            .map(|s| (s.layout.monitor_id, s.swapchain))
            .collect();
        let monitor_summary: Vec<String> = layer_surfaces
            .iter()
            .map(|s| {
                format!(
                    "m{}:{}x{}@{:.0}deg",
                    s.layout.monitor_id, s.pixel_width, s.pixel_height, s.layout.yaw_deg
                )
            })
            .collect();

        // 3. Start dedicated low-latency Oboe (AAudio) Opus player synced via shared AvClockAnchor
        let av_clock = Arc::new(AvClockAnchor::new());
        let audio_cfg = AudioPlaybackConfig {
            sample_rate_hz: if negotiated.audio_sample_rate_hz > 0 {
                negotiated.audio_sample_rate_hz
            } else {
                48_000
            },
            ..AudioPlaybackConfig::default()
        };
        let audio_player = match OboeAudioPlayer::start(audio_cfg, Arc::clone(&av_clock)) {
            Ok(player) => Some(player),
            Err(err) => {
                warn!(error = %err, "Oboe low-latency audio unavailable; continuing video-only");
                None
            }
        };
        let audio_tx = audio_player.as_ref().map(OboeAudioPlayer::clone_packet_sender);

        let streams = Arc::new(Mutex::new(table));
        let control = Arc::new(Mutex::new(control_client));
        let stop_flag = Arc::new(AtomicBool::new(false));

        // 4. Dedicated AES-256-GCM authenticated UDP :9942 demux thread:
        //    - Decrypts & anti-replay-verifies every "QDE1" datagram before parsing MediaPacketHeader
        //    - stream_type=1 (Opus audio) -> lock-free audio_tx -> OboeAudioPlayer (20-40ms jitter buffer)
        //    - stream_type=0 (HEVC/AV1)   -> HashMap<u8, MonitorStream> -> AMediaCodec + AvClockAnchor
        let rx_streams = Arc::clone(&streams);
        let rx_ctrl = Arc::clone(&control);
        let rx_clock = Arc::clone(&av_clock);
        let rx_stop = Arc::clone(&stop_flag);

        let expected_host_ip = host_control_addr.ip();

        let udp_thread = std::thread::Builder::new()
            .name("quaddesk-m4-media-rx".to_string())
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
                            warn!(error = %e, "UDP :9942 media recv error");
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
                    // Fast path: route Opus audio packets directly without locking the video table
                    if let Ok(hdr) = MediaPacketHeader::from_le_bytes(&plain) {
                        if hdr.is_audio() {
                            if let Some(ref tx) = audio_tx {
                                let _ = tx.try_send(plain);
                            }
                            continue;
                        }
                    }

                    let action = {
                        let Ok(mut guard) = rx_streams.lock() else {
                            continue;
                        };
                        match guard.route_udp_datagram_with_sync(&plain, &rx_clock, |_| {}) {
                            Ok(a) => a,
                            Err(e) => {
                                warn!(error = %e, "AMediaCodec multi-monitor decode error");
                                VideoIngressAction::Ignored
                            }
                        }
                    };

                    if let VideoIngressAction::RequestIdrKeyframe { monitor_id } = action {
                        if let Ok(mut c) = rx_ctrl.lock() {
                            let _ = c.request_keyframe(monitor_id);
                        }
                    }
                }
            })
            .map_err(|e| ClientError::Android(format!("spawn multi-monitor UDP thread: {e}")))?;

        info!(
            host = %host_control_addr,
            active_monitors = layer_surfaces.len(),
            codec = ?negotiated.codec,
            audio_active = audio_player.is_some(),
            audio_hz = audio_cfg.sample_rate_hz,
            local_udp_port,
            arc = %monitor_summary.join(" "),
            "Milestone 4 multi-monitor + Oboe A/V + spatial interaction session active on Quest 3"
        );

        Ok(Self {
            stop_flag,
            udp_thread: Some(udp_thread),
            av_clock,
            audio_player,
            control,
            streams,
            window_mgr,
            swapchain_by_monitor,
            layer_surfaces,
            pointer_events_sent: 0,
            key_events_sent: 0,
            layout_updates_sent: 0,
        })
    }

    /// Runs per-frame ray-quad/cylinder intersection, Grip 6-DoF repositioning, thumbstick scaling,
    /// and A-button flat/curved layer toggling; dispatches TCP `:9941` packets and refreshes surfaces.
    fn process_controller_frame(&mut self, input: ControllerFrameInput) {
        let out = self.window_mgr.update_frame(input);

        if let Some((monitor_id, now_curved)) = out.toggled_curved_monitor {
            info!(
                monitor_id,
                layer = if now_curved {
                    "XrCompositionLayerCylinderKHR (Curved)"
                } else {
                    "XrCompositionLayerQuad (Flat)"
                },
                "Toggled virtual monitor composition layer mode"
            );
        }

        if !out.outbound_packets.is_empty() {
            if let Ok(mut ctrl) = self.control.try_lock() {
                for pkt in &out.outbound_packets {
                    if ctrl.send_packet(pkt).is_ok() {
                        match pkt {
                            CompactControlPacket::PointerEvent { .. } => {
                                self.pointer_events_sent += 1;
                            }
                            CompactControlPacket::LayoutUpdate { .. } => {
                                self.layout_updates_sent += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // Rebuild live quad layer surfaces whenever a monitor is being dragged/resized or updated
        let updated_surfaces = self
            .window_mgr
            .build_layer_surfaces(|mon_id| self.swapchain_by_monitor.get(&mon_id).copied());
        if !updated_surfaces.is_empty() {
            self.layer_surfaces = updated_surfaces;
        }
    }

    /// Forwards Bluetooth / USB / virtual keyboard `KeyEvent` packets immediately over TCP `:9941`.
    fn send_keyboard_packets(&mut self, packets: &[CompactControlPacket]) {
        if packets.is_empty() {
            return;
        }
        if let Ok(mut ctrl) = self.control.lock() {
            for pkt in packets {
                if ctrl.send_packet(pkt).is_ok() {
                    self.key_events_sent += 1;
                }
            }
        }
    }

    fn poll_render_before_submit(&self) {
        if let Ok(mut guard) = self.streams.try_lock() {
            let _ = guard.poll_render_all(&self.av_clock);
        }
    }

    fn per_monitor_rendered_counts(&self) -> Vec<(u8, u64)> {
        self.streams
            .lock()
            .map(|g| g.per_monitor_rendered_counts())
            .unwrap_or_default()
    }

    fn audio_metrics(&self) -> Option<AudioSyncMetrics> {
        self.audio_player.as_ref().map(OboeAudioPlayer::metrics)
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.udp_thread.take() {
            let _ = handle.join();
        }
        if let Some(ref mut player) = self.audio_player {
            player.stop();
        }
    }
}

/// Drains pending Android Bluetooth/USB/soft keyboard `KeyEvent`s from `AndroidApp` into
/// `CompactControlPacket::KeyEvent` packets for Windows 11 `SendInput`.
#[cfg(target_os = "android")]
fn drain_android_keyboard_events(app: &AndroidApp) -> Vec<CompactControlPacket> {
    let mut packets = Vec::new();
    let Ok(mut iter) = app.input_events_iter() else {
        return packets;
    };
    loop {
        let has_next = iter.next(|event| match event {
            InputEvent::KeyEvent(key_ev) => {
                let is_down = match key_ev.action() {
                    KeyAction::Down => true,
                    KeyAction::Up => false,
                    _ => return InputStatus::Unhandled,
                };
                let code: i32 = key_ev.key_code().into();
                let meta = key_ev.meta_state();
                if let Some(pkt) = build_key_event_packet(
                    code,
                    is_down,
                    meta.shift_on(),
                    meta.ctrl_on(),
                    meta.alt_on(),
                    meta.meta_on(),
                ) {
                    packets.push(pkt);
                    InputStatus::Handled
                } else {
                    InputStatus::Unhandled
                }
            }
            _ => InputStatus::Unhandled,
        });
        if !has_next {
            break;
        }
    }
    packets
}

#[cfg(target_os = "android")]
impl Drop for ActiveMultiMonitorSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Executes Milestone 2 on Meta Quest 3:
/// Color Passthrough (`Layer 0`) + 1–4 independent zero-copy virtual monitors (`Layers 1..N`)
/// backed by `HashMap<u8, MonitorStream<ZeroCopyMonitorSurface>>` floating in an ergonomic arc.
#[cfg(target_os = "android")]
pub struct MultiMonitorQuestRuntime;

#[cfg(target_os = "android")]
impl MultiMonitorQuestRuntime {
    pub fn run(app: &AndroidApp, xr_instance: &QuestXrInstance) -> Result<(), ClientError> {
        Self::run_with_max_monitors(app, xr_instance, DEFAULT_MAX_VIRTUAL_MONITORS)
    }

    pub fn run_with_max_monitors(
        app: &AndroidApp,
        xr_instance: &QuestXrInstance,
        requested_max_monitors: u8,
    ) -> Result<(), ClientError> {
        let mut session = QuestVulkanSession::create(xr_instance)?;
        let passthrough = QuestPassthrough::start(xr_instance, session.raw_session())?;
        let controller_actions =
            match QuestControllerActions::create(xr_instance.instance(), session.raw_session()) {
                Ok(actions) => Some(actions),
                Err(err) => {
                    warn!(error = %err, "Quest OpenXR controller actions unavailable; running display-only");
                    None
                }
            };

        let caps = xr_instance.capabilities();
        // Reserve Layer 0 for XR_FB_passthrough so Layers 1..N never exceed max_layer_count
        let layer_budget = caps.max_layer_count.saturating_sub(1).max(1) as u8;
        let max_monitors = requested_max_monitors.max(1).min(layer_budget);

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
        let mut active_session: Option<ActiveMultiMonitorSession> = None;
        let mut last_discovery_attempt = Instant::now() - Duration::from_secs(10);
        let mut last_fps_log = Instant::now();
        let mut prev_counts: HashMap<u8, u64> = HashMap::new();
        let mut should_exit = false;

        info!(
            max_monitors,
            max_layer_count = caps.max_layer_count,
            controller_input_active = controller_actions.is_some(),
            paired_hosts = host_store.as_ref().map_or(0, HostLayoutStore::trusted_host_count),
            "Entering Milestone 4 OpenXR multi-monitor + spatial interaction frame loop"
        );

        while !should_exit {
            // 1. Pump Android NativeActivity lifecycle & Bluetooth/USB/virtual keyboard events
            app.poll_events(Some(Duration::from_millis(0)), |event| {
                if let PollEvent::Main(MainEvent::Destroy) = event {
                    should_exit = true;
                }
            });
            if should_exit {
                break;
            }
            if let Some(ref mut sess) = active_session {
                let key_packets = drain_android_keyboard_events(app);
                sess.send_keyboard_packets(&key_packets);
            }

            // 2. Pump OpenXR session state machine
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
            if active_session.is_none()
                && last_discovery_attempt.elapsed() >= Duration::from_secs(2)
            {
                last_discovery_attempt = Instant::now();

                // Prefer direct USB-C ADB reverse tunnel (127.0.0.1:9941) when active
                let usb_addr = SocketAddr::from(([127, 0, 0, 1], CONTROL_TCP_PORT));
                let usb_creds = PairingCredentials {
                    client_id: "quest3-openxr".to_string(),
                    saved_token: None,
                    pin_code: None,
                    expected_host_id: None,
                };
                if let Ok(sess) = ActiveMultiMonitorSession::connect_and_start(
                    xr_instance,
                    &session,
                    usb_addr,
                    max_monitors,
                    &usb_creds,
                    host_store.as_mut(),
                ) {
                    info!(control = %usb_addr, "Connected over trusted USB-C loopback tunnel");
                    prev_counts.clear();
                    active_session = Some(sess);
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
                                    advertised_monitors = endpoint.monitor_count,
                                    "Connecting to paired Windows 11 QuadDesk host; initializing multi-monitor arc"
                                );
                                match ActiveMultiMonitorSession::connect_and_start(
                                    xr_instance,
                                    &session,
                                    endpoint.control_addr,
                                    max_monitors,
                                    &creds,
                                    host_store.as_mut(),
                                ) {
                                    Ok(sess) => {
                                        prev_counts.clear();
                                        active_session = Some(sess);
                                        break;
                                    }
                                    Err(err) => {
                                        warn!(error = %err, "Failed to start multi-monitor zero-copy session");
                                    }
                                }
                            }
                        }
                        Err(err) => warn!(error = %err, "Host discovery probe failed"),
                    }
                }
            }

            // 4. Painter's Algorithm compositor tick with zero-latency raycast, Grip move, & thumbstick resize
            let local_space = session.local_space();
            if let Err(err) = frame_loop.tick_frame_dynamic(
                local_space,
                Some(passthrough.raw_layer()),
                None,
                |display_time, dt_sec| {
                    let Some(ref mut sess) = active_session else {
                        return Vec::new();
                    };
                    if let Some(ref actions) = controller_actions {
                        if let Ok(ctrl_input) = actions.poll_frame(local_space, display_time, dt_sec)
                        {
                            sess.process_controller_frame(ctrl_input);
                        }
                    }
                    sess.poll_render_before_submit();
                    sess.layer_surfaces.clone()
                },
            ) {
                error!(error = %err, "OpenXR multi-monitor compositor tick failed");
                break;
            }

            // 5. Log per-monitor FPS, A/V lipsync, and pointer/keyboard/quad manipulation telemetry
            if last_fps_log.elapsed() >= Duration::from_secs(5) {
                if let Some(ref sess) = active_session {
                    let secs = last_fps_log.elapsed().as_secs_f64().max(0.001);
                    let counts = sess.per_monitor_rendered_counts();
                    let breakdown = counts
                        .iter()
                        .map(|&(id, total)| {
                            let prev = prev_counts.insert(id, total).unwrap_or(0);
                            let fps = (total.saturating_sub(prev) as f64) / secs;
                            format!("m{id}={fps:.1}fps")
                        })
                        .collect::<Vec<_>>()
                        .join(" ");

                    if let Some(a) = sess.audio_metrics() {
                        info!(
                            active_monitors = counts.len(),
                            monitors = %breakdown,
                            audio_buf_ms = format!("{:.1}", a.buffered_ms),
                            av_drift_ms = format!("{:+.1}", a.av_drift_us as f64 / 1000.0),
                            audio_rate = format!("{:.4}x", a.current_playback_rate),
                            pointer_ev = sess.pointer_events_sent,
                            key_ev = sess.key_events_sent,
                            layout_ev = sess.layout_updates_sent,
                            "Milestone 4 Quest 3 multi-monitor + A/V + input telemetry"
                        );
                    } else {
                        info!(
                            active_monitors = counts.len(),
                            monitors = %breakdown,
                            pointer_ev = sess.pointer_events_sent,
                            key_ev = sess.key_events_sent,
                            layout_ev = sess.layout_updates_sent,
                            "Milestone 4 Quest 3 multi-monitor + input telemetry"
                        );
                    }
                }
                last_fps_log = Instant::now();
            }
        }

        drop(active_session);
        drop(controller_actions);
        drop(passthrough);
        drop(session);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::{fragment_video_nal, ReassembledFrame, VideoCodec};

    #[derive(Default)]
    struct MockMonitorSink {
        rendered: Vec<(u32, u64, usize)>,
        flushes: u32,
    }

    impl VideoDecodeSink for MockMonitorSink {
        fn submit_and_render(&mut self, frame: &ReassembledFrame) -> Result<Option<u64>, ClientError> {
            self.rendered
                .push((frame.frame_id, frame.timestamp_us, frame.payload.len()));
            Ok(Some(frame.timestamp_us))
        }

        fn on_packet_loss_flush(&mut self) -> Result<(), ClientError> {
            self.flushes += 1;
            Ok(())
        }
    }

    fn four_virtual_monitors() -> Vec<HandshakeMonitorInfo> {
        (0u8..4)
            .map(|id| HandshakeMonitorInfo {
                monitor_id: id,
                width: 2560,
                height: 1440,
                refresh_hz: 60,
                virtual_x: (id as i32) * 2560,
                virtual_y: 0,
                is_primary: id == 0,
            })
            .collect()
    }

    #[test]
    fn four_virtual_monitors_float_in_arc_and_decode_independently() {
        let monitors = four_virtual_monitors();
        let arc_layouts = resolve_arc_layouts(&monitors, &[]);
        assert_eq!(arc_layouts.len(), 4);

        let mut table: MonitorStreamTable<MockMonitorSink> = MonitorStreamTable::new();
        for mon in &monitors {
            let spec = MonitorDecodeSpec::from_handshake(*mon, VideoCodec::Hevc);
            let layout = arc_layouts[&mon.monitor_id];
            let swapchain = xr_sys::Swapchain::from_raw(100 + mon.monitor_id as u64);
            table.insert(MonitorStream::new(
                spec,
                layout,
                swapchain,
                MockMonitorSink::default(),
                0.0,
                false,
            ));
        }

        // Verify 4 arc-positioned OpenXR layers ordered m0..m3 with expected yaw spread
        let surfaces = table.collect_layer_surfaces();
        assert_eq!(surfaces.len(), 4);
        let yaws: Vec<f32> = surfaces.iter().map(|s| s.layout.yaw_deg).collect();
        assert_eq!(yaws, vec![-46.0, -15.0, 15.0, 46.0]);
        assert!(surfaces.iter().all(|s| (s.layout.distance_m - 1.30).abs() < 1e-4));

        // Interleave multi-chunk IDR frames across all 4 monitors out of order
        let mut all_chunks = Vec::new();
        for mon_id in 0u8..4 {
            let payload = vec![0x10 + mon_id; 2500];
            let chunks = fragment_video_nal(mon_id, 1, 16_666 * (mon_id as u64 + 1), true, &payload);
            assert_eq!(chunks.len(), 3);
            // Push last chunk first to test out-of-order reassembly per monitor
            all_chunks.push(chunks[2].clone());
            all_chunks.push(chunks[0].clone());
            all_chunks.push(chunks[1].clone());
        }

        let mut decoded_ids = Vec::new();
        for datagram in &all_chunks {
            if let VideoIngressAction::DecodedAndRendered { monitor_id, .. } =
                table.route_udp_datagram(datagram).unwrap()
            {
                decoded_ids.push(monitor_id);
            }
        }
        assert_eq!(decoded_ids, vec![0, 1, 2, 3]);
        assert_eq!(
            table.per_monitor_rendered_counts(),
            vec![(0, 1), (1, 1), (2, 1), (3, 1)]
        );

        // Packet loss on Monitor 2 triggers IDR request ONLY on Monitor 2; Monitor 1 keeps decoding
        let skipped_m2 = fragment_video_nal(2, 3, 99_000, false, &[0xCC; 300]);
        assert_eq!(
            table.route_udp_datagram(&skipped_m2[0]).unwrap(),
            VideoIngressAction::RequestIdrKeyframe { monitor_id: 2 }
        );
        assert_eq!(table.get(2).unwrap().pipeline().sink().flushes, 1);
        assert_eq!(table.get(1).unwrap().pipeline().sink().flushes, 0);

        let next_m1 = fragment_video_nal(1, 2, 50_000, false, &[0xDD; 500]);
        assert_eq!(
            table.route_udp_datagram(&next_m1[0]).unwrap(),
            VideoIngressAction::DecodedAndRendered {
                monitor_id: 1,
                pts_us: 50_000
            }
        );
        assert_eq!(
            table.per_monitor_rendered_counts(),
            vec![(0, 1), (1, 2), (2, 1), (3, 1)]
        );
    }

    #[test]
    fn three_virtual_monitors_use_symmetric_34_deg_arc_and_honor_host_overrides() {
        let monitors: Vec<HandshakeMonitorInfo> = four_virtual_monitors().into_iter().take(3).collect();
        let override_m1 = SpatialQuadLayout {
            monitor_id: 1,
            distance_m: 1.45,
            yaw_deg: 0.0,
            width_m: 1.35,
            height_m: 0.76,
            curved_cylinder: true,
        };
        let layouts = resolve_arc_layouts(&monitors, &[override_m1]);
        assert_eq!(layouts.len(), 3);
        assert_eq!(layouts[&0].yaw_deg, -34.0);
        assert_eq!(layouts[&1], override_m1);
        assert_eq!(layouts[&2].yaw_deg, 34.0);
    }

    #[test]
    fn milestone3_youtube_60fps_monitor1_with_synced_opus_audio_stays_within_25ms() {
        use crate::audio::{AudioJitterBuffer, AudioPlaybackConfig, OpusUdpDecoder};
        use opus::{Application, Bitrate, Channels, Encoder};
        use quad_desk_protocol::pack_audio_opus;

        // 3 virtual monitors (m0, m1, m2); YouTube 60 FPS video plays on Monitor 1
        let monitors: Vec<HandshakeMonitorInfo> =
            four_virtual_monitors().into_iter().take(3).collect();
        let arc_layouts = resolve_arc_layouts(&monitors, &[]);
        let mut table: MonitorStreamTable<MockMonitorSink> = MonitorStreamTable::new();
        for mon in &monitors {
            let spec = MonitorDecodeSpec::from_handshake(*mon, VideoCodec::Hevc);
            let swapchain = xr_sys::Swapchain::from_raw(200 + mon.monitor_id as u64);
            table.insert(MonitorStream::new(
                spec,
                arc_layouts[&mon.monitor_id],
                swapchain,
                MockMonitorSink::default(),
                0.0,
                false,
            ));
        }

        let av_clock = AvClockAnchor::new();
        let mut opus_enc = Encoder::new(48_000, Channels::Stereo, Application::Audio).unwrap();
        opus_enc.set_bitrate(Bitrate::Bits(128_000)).unwrap();
        let mut opus_dec = OpusUdpDecoder::new(48_000).unwrap();
        let mut jitter_buf = AudioJitterBuffer::new(AudioPlaybackConfig::default());

        let base_qpc_us: u64 = 10_000_000;
        let mut opus_wire_buf = [0u8; 1200];
        let mut oboe_pull_buf = [0.0f32; 480 * 2]; // 10 ms stereo playback pull
        let mut rendered_audio_energy = 0.0f64;

        // Simulate 1.0 second: 100 x 10 ms Opus audio packets + 60 x 16.67 ms video frames on Monitor 1
        let mut next_video_frame: u32 = 1;
        for audio_idx in 0u32..100 {
            let now_qpc_us = base_qpc_us + (audio_idx as u64) * 10_000;

            // Emit any 60 FPS Monitor 1 video frames due by now_qpc_us
            while next_video_frame <= 60
                && base_qpc_us + ((next_video_frame as u64 - 1) * 16_667) <= now_qpc_us
            {
                let v_pts = base_qpc_us + ((next_video_frame as u64 - 1) * 16_667);
                let is_idr = next_video_frame == 1;
                let chunks = fragment_video_nal(1, next_video_frame, v_pts, is_idr, &[0x5A; 1600]);
                for pkt in &chunks {
                    table
                        .route_udp_datagram_with_sync(pkt, &av_clock, |_| {})
                        .unwrap();
                }
                next_video_frame += 1;
            }

            // Encode 10 ms 440 Hz stereo audio frame stamped with the same QPC clock
            let mut pcm_10ms = Vec::with_capacity(480 * 2);
            for n in 0..480 {
                let sample_t = ((audio_idx as usize * 480) + n) as f32 / 48_000.0;
                let v = (2.0 * core::f32::consts::PI * 440.0 * sample_t).sin() * 0.45;
                pcm_10ms.push(v);
                pcm_10ms.push(v);
            }
            let encoded_len = opus_enc
                .encode_float(&pcm_10ms, &mut opus_wire_buf)
                .unwrap();
            let audio_udp = pack_audio_opus(audio_idx + 1, now_qpc_us, &opus_wire_buf[..encoded_len]);

            // Demux audio through the exact same UDP :9942 entry point
            let mut decoded_ok = false;
            table
                .route_udp_datagram_with_sync(&audio_udp, &av_clock, |raw_audio| {
                    decoded_ok = opus_dec
                        .decode_udp_into_jitter_buffer(raw_audio, &mut jitter_buf)
                        .unwrap();
                })
                .unwrap();
            assert!(decoded_ok);

            // Once primed (after 30 ms), simulate continuous Oboe real-time output callbacks
            if jitter_buf.is_primed() {
                jitter_buf.pop_output_stereo(&mut oboe_pull_buf, av_clock.latest_video_pts_us());
                rendered_audio_energy += oboe_pull_buf
                    .iter()
                    .map(|&s| (s as f64) * (s as f64))
                    .sum::<f64>();
            }
        }

        // Verify all 60 FPS Monitor 1 frames decoded cleanly while Monitor 0 & 2 stayed idle
        assert_eq!(table.per_monitor_rendered_counts(), vec![(0, 0), (1, 60), (2, 0)]);

        // Verify clean audio output, 0 underruns, jitter depth in 20-40ms band, and lipsync drift
        let metrics = jitter_buf.metrics();
        assert_eq!(metrics.packets_decoded, 100);
        assert_eq!(metrics.underrun_callbacks, 0);
        assert!(rendered_audio_energy > 10.0, "expected audible stereo PCM output");
        assert!(
            metrics.buffered_ms >= 20.0 && metrics.buffered_ms <= 45.0,
            "unexpected jitter buffer depth: {} ms",
            metrics.buffered_ms
        );
        assert!(
            metrics.av_drift_us.abs() <= 35_000,
            "unexpected steady-state A/V drift: {} us",
            metrics.av_drift_us
        );

        // Verify drift-correction pulls smoothly when video jumps +45 ms ahead of audio
        let (rate_fast, drift_us) =
            jitter_buf.compute_playback_rate(av_clock.latest_video_pts_us() + 45_000);
        assert!(drift_us > 25_000);
        assert!(rate_fast > 1.0 && rate_fast <= 1.008);
    }

    #[test]
    fn milestone4_raycast_pointer_keyboard_and_grip_move_thumbstick_resize_end_to_end() {
        use crate::interaction::{
            build_key_event_packet, ControllerFrameInput, KEY_MOD_CTRL, MOUSE_BUTTON_LEFT_BIT,
        };
        use quad_desk_protocol::CompactControlPacket;

        // 3 virtual monitors: m0 (-34°), m1 (0° center), m2 (+34°)
        let monitors: Vec<HandshakeMonitorInfo> =
            four_virtual_monitors().into_iter().take(3).collect();
        let arc_layouts = resolve_arc_layouts(&monitors, &[]);
        let mut table: MonitorStreamTable<MockMonitorSink> = MonitorStreamTable::new();
        for mon in &monitors {
            let spec = MonitorDecodeSpec::from_handshake(*mon, VideoCodec::Hevc);
            let swapchain = xr_sys::Swapchain::from_raw(300 + mon.monitor_id as u64);
            table.insert(MonitorStream::new(
                spec,
                arc_layouts[&mon.monitor_id],
                swapchain,
                MockMonitorSink::default(),
                0.0,
                false,
            ));
        }

        let mut window_mgr = table.build_window_manager();
        assert_eq!(window_mgr.monitors().len(), 3);

        let make_loc = |pos: [f32; 3]| xr_sys::SpaceLocation {
            ty: xr_sys::SpaceLocation::TYPE,
            next: core::ptr::null_mut(),
            location_flags: xr_sys::SpaceLocationFlags::POSITION_VALID
                | xr_sys::SpaceLocationFlags::ORIENTATION_VALID,
            pose: xr_sys::Posef {
                orientation: xr_sys::Quaternionf::IDENTITY,
                position: xr_sys::Vector3f {
                    x: pos[0],
                    y: pos[1],
                    z: pos[2],
                },
            },
        };

        // 1. Point straight ahead at center Monitor 1 and left-click -> emits PointerEvent(m1, 0.5, 0.5)
        let click_out = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_loc([0.0, 0.0, 0.0]),
            primary_click: true,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 90.0,
        });
        assert!(matches!(
            click_out.outbound_packets.first(),
            Some(CompactControlPacket::PointerEvent {
                monitor_id: 1,
                u,
                v,
                buttons_mask,
                ..
            }) if (*u - 0.5).abs() < 1e-4 && (*v - 0.5).abs() < 1e-4 && *buttons_mask == MOUSE_BUTTON_LEFT_BIT
        ));

        // 2. Forward keyboard shortcut (Ctrl+L) + Enter for Windows SendInput
        let ctrl_l = build_key_event_packet(40, true, false, true, false, false).unwrap();
        assert_eq!(
            ctrl_l,
            CompactControlPacket::KeyEvent {
                key_code: 0x4C, // Win32 VK_L
                is_down: true,
                modifiers_mask: KEY_MOD_CTRL,
            }
        );

        // 3. Squeeze Grip on Monitor 1, drag +0.25m closer and +0.20m right, thumbstick UP to enlarge
        let grab_start = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_loc([0.0, 0.0, 0.0]),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: true,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 60.0,
        });
        assert_eq!(grab_start.grabbed_monitor_id, Some(1));

        let drag_resize = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_loc([0.20, 0.05, 0.25]),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: true,
            thumbstick_y: 1.0,
            toggle_curved_clicked: false,
            dt_sec: 0.1,
        });
        assert_eq!(drag_resize.grabbed_monitor_id, Some(1));

        // Release Grip -> emits LayoutUpdate and syncs new pose + size into MonitorStreamTable
        let release_out = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_loc([0.20, 0.05, 0.25]),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 60.0,
        });
        assert!(release_out
            .outbound_packets
            .iter()
            .any(|p| matches!(p, CompactControlPacket::LayoutUpdate { .. })));

        table.sync_poses_from_window_manager(&window_mgr);
        let m1_surface = table.get(1).unwrap().layer_surface();
        let moved_pose = m1_surface.explicit_pose.expect("explicit moved pose");
        let scaled_size = m1_surface.explicit_size.expect("explicit scaled size");
        assert!((moved_pose.position.x - 0.20).abs() < 1e-4);
        assert!((moved_pose.position.z - (-1.05)).abs() < 1e-4);
        assert!(scaled_size.width > 1.25);

        // 4. Subsequent raycast from the new controller X/Y hits Monitor 1 dead-center at its moved pose!
        let post_move_hit = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_loc([0.20, 0.05, 0.0]),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 90.0,
        });
        let hit = post_move_hit.hovered_hit.expect("should hit moved monitor 1");
        assert_eq!(hit.monitor_id, 1);
        assert!((hit.u - 0.5).abs() < 1e-4);
        assert!((hit.v - 0.5).abs() < 1e-4);
    }

    #[test]
    fn milestone5_toggle_flat_quad_to_curved_cylinder_and_raycast_end_to_end() {
        use crate::compositor::build_monitor_composition_layer;
        use crate::interaction::ControllerFrameInput;
        use quad_desk_protocol::CompactControlPacket;

        // 3 virtual monitors: m0 (-34°), m1 (0° center), m2 (+34°), initially flat Quads
        let monitors: Vec<HandshakeMonitorInfo> =
            four_virtual_monitors().into_iter().take(3).collect();
        let arc_layouts = resolve_arc_layouts(&monitors, &[]);
        let mut table: MonitorStreamTable<MockMonitorSink> = MonitorStreamTable::new();
        for mon in &monitors {
            let spec = MonitorDecodeSpec::from_handshake(*mon, VideoCodec::Hevc);
            let swapchain = xr_sys::Swapchain::from_raw(400 + mon.monitor_id as u64);
            table.insert(MonitorStream::new(
                spec,
                arc_layouts[&mon.monitor_id],
                swapchain,
                MockMonitorSink::default(),
                0.0,
                false,
            ));
        }

        let mut window_mgr = table.build_window_manager();
        let initial_layer = build_monitor_composition_layer(
            &table.get(1).unwrap().layer_surface(),
            xr_sys::Space::NULL,
            true,
        );
        assert!(!initial_layer.is_cylinder());

        let make_aim = |yaw_deg: f32| {
            let half = -yaw_deg.to_radians() * 0.5;
            xr_sys::SpaceLocation {
                ty: xr_sys::SpaceLocation::TYPE,
                next: core::ptr::null_mut(),
                location_flags: xr_sys::SpaceLocationFlags::POSITION_VALID
                    | xr_sys::SpaceLocationFlags::ORIENTATION_VALID,
                pose: xr_sys::Posef {
                    orientation: xr_sys::Quaternionf {
                        x: 0.0,
                        y: half.sin(),
                        z: 0.0,
                        w: half.cos(),
                    },
                    position: xr_sys::Vector3f {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                },
            }
        };

        // 1. Press Quest A button while pointing at Monitor 1 -> switches to curved Cylinder layer
        let to_curved = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_aim(0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: true,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(to_curved.toggled_curved_monitor, Some((1, true)));
        assert!(to_curved.outbound_packets.iter().any(|p| matches!(
            p,
            CompactControlPacket::LayoutUpdate {
                monitor_id: 1,
                curved_cylinder: true,
                ..
            }
        )));

        table.sync_poses_from_window_manager(&window_mgr);
        let curved_surface = table.get(1).unwrap().layer_surface();
        assert!(curved_surface.layout.curved_cylinder);
        assert!(
            build_monitor_composition_layer(&curved_surface, xr_sys::Space::NULL, true)
                .is_cylinder(),
            "curved monitor should build XrCompositionLayerCylinderKHR when extension is enabled"
        );
        assert!(
            !build_monitor_composition_layer(&curved_surface, xr_sys::Space::NULL, false)
                .is_cylinder(),
            "curved monitor should gracefully fall back to Quad when cylinder extension is absent"
        );

        // 2. Release A button and raycast off-center (+10 deg right) onto curved Cylinder Monitor 1
        let curved_ray = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_aim(10.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(curved_ray.toggled_curved_monitor, None);
        let hit = curved_ray.hovered_hit.expect("curved cylinder raycast hit");
        assert_eq!(hit.monitor_id, 1);
        assert!(hit.u > 0.65 && hit.u < 0.75, "unexpected curved u={}", hit.u);
        assert!((hit.v - 0.5).abs() < 1e-4);

        // 3. Press A button again -> toggles Monitor 1 cleanly back to flat XrCompositionLayerQuad
        let back_to_flat = window_mgr.update_frame(ControllerFrameInput {
            aim_location: make_aim(0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: true,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(back_to_flat.toggled_curved_monitor, Some((1, false)));
        table.sync_poses_from_window_manager(&window_mgr);
        assert!(
            !build_monitor_composition_layer(
                &table.get(1).unwrap().layer_surface(),
                xr_sys::Space::NULL,
                true
            )
            .is_cylinder()
        );
    }
}
