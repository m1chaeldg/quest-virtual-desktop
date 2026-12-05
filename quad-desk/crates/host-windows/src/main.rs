mod audio;
mod capture;
mod clock;
mod display;
mod encode;
mod error;
mod input;
mod net;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use quad_desk_protocol::{ColorDepth, DisplayTopologySnapshot, VideoCodec};
use tracing::{error, info, warn};

use crate::audio::config::{AudioCaptureConfig, OpusFrameDurationMs};
use crate::audio::wasapi::WasapiLoopbackWorker;
use crate::capture::cursor::CursorMode;
use crate::capture::manager::{CaptureConfig, CaptureManager};
use crate::capture::CaptureEvent;
use crate::display::mttvdd::MttVddConfig;
use crate::display::topology::enumerate_display_topology;
use crate::display::watcher::DisplayChangeWatcher;
use crate::encode::pipeline::EncodePipelineManager;
use crate::error::HostError;
use crate::net::auth::HostPairingManager;
use crate::net::server::{HostNetworkServer, HostSessionShared};

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CodecArg {
    Hevc,
    Av1,
}

impl From<CodecArg> for VideoCodec {
    fn from(value: CodecArg) -> Self {
        match value {
            CodecArg::Hevc => VideoCodec::Hevc,
            CodecArg::Av1 => VideoCodec::Av1,
        }
    }
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum UpdateChannelArg {
    Stable,
    Prerelease,
    Draft,
}

impl UpdateChannelArg {
    fn as_str(self) -> &'static str {
        match self {
            UpdateChannelArg::Stable => "stable",
            UpdateChannelArg::Prerelease => "prerelease",
            UpdateChannelArg::Draft => "draft",
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "quad-desk-host",
    version,
    about = "QuadDesk Windows 11 Host Daemon — MttVDD + Zero-Copy DXGI Capture + ASIC Encode + WASAPI Opus"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the complete Windows 11 Host Daemon (Sections A–E):
    /// MttVDD DXGI Topology + Zero-Copy Capture + ASIC HEVC/AV1 Encode +
    /// WASAPI Opus QPC Audio + Win32 SendInput + LAN UDP/TCP Streaming (ports 9940–9942).
    Serve {
        /// Hardware codec (`hevc` or `av1`).
        #[arg(long, value_enum, default_value_t = CodecArg::Hevc)]
        codec: CodecArg,

        /// Optional bitrate override per monitor in Mbps (15..=25 Mbps).
        #[arg(long)]
        bitrate_mbps: Option<u32>,

        /// Target active-media frame rate (default 60 FPS).
        #[arg(long, default_value_t = 60)]
        fps: u32,

        /// Broadcast hostname advertised on UDP port 9940.
        #[arg(long, default_value = "WIN11-QUADDESK")]
        hostname: String,

        /// Opus frame duration in milliseconds (10 or 20, default 10 ms).
        #[arg(long, default_value_t = 10)]
        audio_frame_ms: u32,

        /// Optional single monitor_id to stream (e.g. `--monitor 0` for Milestone 1 single-monitor mode).
        #[arg(long)]
        monitor: Option<u8>,

        /// Disable WASAPI audio capture (video-only zero-copy pipeline mode).
        #[arg(long, default_value_t = false)]
        no_audio: bool,

        /// Optional fixed 6-digit pairing PIN (auto-generated randomly when omitted).
        #[arg(long)]
        pin: Option<String>,

        /// Opt-in flag to disable PIN pairing on trusted private lab networks.
        #[arg(long, default_value_t = false)]
        open_lan: bool,

        /// Bind strictly to loopback (127.0.0.1) and disable UDP :9940 LAN broadcasts for wired USB-C ADB sessions.
        #[arg(long, default_value_t = false)]
        usb_only: bool,
    },

    /// Enumerate all active Windows 11 IDXGIOutput monitors and virtual screen bounding rectangles.
    Topology {
        /// Output machine-readable JSON snapshot.
        #[arg(long)]
        json: bool,
    },

    /// Run the host topology daemon: enumerate on startup and live-track WM_DISPLAYCHANGE events.
    Watch,

    /// Run Section B zero-copy DXGI Desktop Duplication threads across active monitors.
    Capture {
        /// Target active-media frame rate (default 60 FPS).
        #[arg(long, default_value_t = 60)]
        fps: u32,

        /// Optional single monitor_id to capture (omitting captures all active monitors).
        #[arg(long)]
        monitor: Option<u8>,

        /// Keepalive interval in milliseconds for static monitors (code/docs).
        #[arg(long, default_value_t = 1000)]
        keepalive_ms: u64,
    },

    /// Run Section A + B + C (+ optional D) end-to-end pipeline: DXGI VRAM Capture -> D3D11 NV12 ->
    /// ASIC-only HEVC/AV1 Hardware Encode + optional QPC-synced WASAPI Opus audio.
    Encode {
        /// Hardware codec (`hevc` or `av1`).
        #[arg(long, value_enum, default_value_t = CodecArg::Hevc)]
        codec: CodecArg,

        /// Optional bitrate override per monitor in Mbps (clamped to 15..=25 Mbps).
        /// Defaults to 18 Mbps @ 1080p and 24 Mbps @ 1440p.
        #[arg(long)]
        bitrate_mbps: Option<u32>,

        /// Target active-media frame rate (default 60 FPS).
        #[arg(long, default_value_t = 60)]
        fps: u32,

        /// Optional single monitor_id to encode (omitting encodes all active monitors).
        #[arg(long)]
        monitor: Option<u8>,

        /// Also run WASAPI Loopback 48 kHz stereo Opus audio stamped with the same QPC clock.
        #[arg(long, default_value_t = true)]
        with_audio: bool,
    },

    /// Run Section D Windows WASAPI Loopback -> Opus 128 kbps audio capture with QPC sync telemetry.
    Audio {
        /// Opus frame duration in milliseconds (10 or 20, default 10 ms).
        #[arg(long, default_value_t = 10)]
        frame_ms: u32,

        /// Opus target bitrate in kbps (default 128 kbps).
        #[arg(long, default_value_t = 128)]
        bitrate_kbps: i32,
    },

    /// Generate an MttVDD (MikeTheTech Virtual Display Driver) vdd_settings.xml for 3–4 virtual monitors.
    GenerateMttvdd {
        /// Number of virtual displays to configure (1..=4, recommended 3 or 4).
        #[arg(long, default_value_t = 3)]
        monitors: u8,

        /// Width in pixels (e.g. 1920 or 2560).
        #[arg(long, default_value_t = 2560)]
        width: u32,

        /// Height in pixels (e.g. 1080 or 1440).
        #[arg(long, default_value_t = 1440)]
        height: u32,

        /// Refresh rate in Hz (default 60).
        #[arg(long, default_value_t = 60)]
        refresh_hz: u16,

        /// Enable HDR 10-bit (defaults to SDR 8-bit).
        #[arg(long, default_value_t = false)]
        hdr: bool,

        /// Optional GPU friendly name to pin MttVDD to (e.g. "NVIDIA GeForce RTX 4080").
        #[arg(long)]
        gpu: Option<String>,

        /// Optional path to write vdd_settings.xml (e.g. C:\VirtualDisplayDriver\vdd_settings.xml).
        /// Prints to stdout when omitted.
        #[arg(long)]
        output: Option<PathBuf>,
    },

    /// Check for or apply updates from GitHub Releases using stable, prerelease, or draft channel.
    Update {
        /// GitHub repository in owner/repo format (e.g. myorg/quaddesk).
        #[arg(long)]
        repo: String,

        /// Release channel to track: stable, prerelease, or draft.
        #[arg(long, value_enum, default_value_t = UpdateChannelArg::Stable)]
        channel: UpdateChannelArg,

        /// Optional GitHub token (required for draft or private releases; falls back to GITHUB_TOKEN env var).
        #[arg(long)]
        token: Option<String>,

        /// Only check whether a newer release is available without modifying local files.
        #[arg(long, default_value_t = false)]
        check_only: bool,

        /// Force re-install even when already running the latest version on the selected channel.
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// Check for or sideload Meta Quest 3 OpenXR APK updates via ADB (stable, prerelease, or draft).
    UpdateQuest {
        /// GitHub repository in owner/repo format (e.g. myorg/quaddesk).
        #[arg(long)]
        repo: String,

        /// Release channel to track: stable, prerelease, or draft.
        #[arg(long, value_enum, default_value_t = UpdateChannelArg::Stable)]
        channel: UpdateChannelArg,

        /// Optional GitHub token (required for draft or private releases; falls back to GITHUB_TOKEN env var).
        #[arg(long)]
        token: Option<String>,

        /// Optional ADB device serial if multiple Quest/Android devices are attached.
        #[arg(long)]
        serial: Option<String>,

        /// Only check whether a newer Quest 3 APK is available without installing.
        #[arg(long, default_value_t = false)]
        check_only: bool,

        /// Force re-install even when the Quest 3 already runs the latest version.
        #[arg(long, default_value_t = false)]
        force: bool,

        /// Sync update_config.json onto the Quest 3 so the headset tracks the same channel on startup.
        #[arg(long, default_value_t = false)]
        sync_device_config: bool,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Serve {
            codec,
            bitrate_mbps,
            fps,
            hostname,
            audio_frame_ms,
            monitor,
            no_audio,
            pin,
            open_lan,
            usb_only,
        } => {
            run_full_host_daemon(
                codec.into(),
                bitrate_mbps,
                fps,
                hostname,
                if audio_frame_ms == 20 {
                    OpusFrameDurationMs::Ms20
                } else {
                    OpusFrameDurationMs::Ms10
                },
                monitor,
                !no_audio,
                pin,
                !open_lan,
                usb_only,
            )?;
        }

        Commands::Topology { json } => {
            let snapshot = enumerate_display_topology(1)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            } else {
                log_topology_snapshot(&snapshot);
            }
        }

        Commands::Watch => {
            run_watch_daemon()?;
        }

        Commands::Capture {
            fps,
            monitor,
            keepalive_ms,
        } => {
            run_zero_copy_capture_daemon(fps, monitor, keepalive_ms)?;
        }

        Commands::Encode {
            codec,
            bitrate_mbps,
            fps,
            monitor,
            with_audio,
        } => {
            run_asic_encode_daemon(codec.into(), bitrate_mbps, fps, monitor, with_audio)?;
        }

        Commands::Audio {
            frame_ms,
            bitrate_kbps,
        } => {
            let duration = match frame_ms {
                20 => OpusFrameDurationMs::Ms20,
                _ => OpusFrameDurationMs::Ms10,
            };
            run_wasapi_audio_daemon(AudioCaptureConfig {
                bitrate_bps: bitrate_kbps * 1000,
                frame_duration: duration,
                ..Default::default()
            })?;
        }

        Commands::GenerateMttvdd {
            monitors,
            width,
            height,
            refresh_hz,
            hdr,
            gpu,
            output,
        } => {
            let cfg = MttVddConfig {
                monitor_count: monitors,
                width,
                height,
                refresh_hz,
                color_depth: if hdr {
                    ColorDepth::Hdr10Bit
                } else {
                    ColorDepth::Sdr8Bit
                },
                gpu_friendly_name: gpu,
            };

            match output {
                Some(path) => {
                    cfg.write_xml_to(&path)?;
                    info!(
                        path = %path.display(),
                        monitors,
                        resolution = %format!("{width}x{height}@{refresh_hz}Hz"),
                        "Wrote MttVDD vdd_settings.xml"
                    );
                }
                None => {
                    print!("{}", cfg.render_vdd_settings_xml()?);
                }
            }
        }

        Commands::Update {
            repo,
            channel,
            token,
            check_only,
            force,
        } => {
            run_host_updater(&repo, channel, token, check_only, force)?;
        }

        Commands::UpdateQuest {
            repo,
            channel,
            token,
            serial,
            check_only,
            force,
            sync_device_config,
        } => {
            run_quest_updater(
                &repo,
                channel,
                token,
                serial,
                check_only,
                force,
                sync_device_config,
            )?;
        }
    }

    Ok(())
}

fn validate_github_repo_slug(repo: &str) -> Result<String, std::io::Error> {
    let trimmed = repo.trim();
    let mut parts = trimmed.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    let valid_part = |s: &str| {
        !s.is_empty()
            && !s.contains("..")
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    if parts.next().is_some() || !valid_part(owner) || !valid_part(name) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid GitHub repository slug; expected owner/repo format",
        ));
    }
    Ok(trimmed.to_string())
}

fn run_host_updater(
    repo: &str,
    channel: UpdateChannelArg,
    token: Option<String>,
    check_only: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let validated_repo = validate_github_repo_slug(repo)?;
    let exe_path = std::env::current_exe()?;
    let install_dir = exe_path
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Unable to determine quad-desk-host installation directory",
            )
        })?;

    // Only execute updater scripts located alongside the installed executable (never untrusted CWD)
    let script_path = install_dir.join("scripts").join("update-host.ps1");
    if !script_path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "update-host.ps1 not found at trusted install path {}",
                script_path.display()
            ),
        )
        .into());
    }

    let resolved_token = token.or_else(|| std::env::var("GITHUB_TOKEN").ok());
    let mut cmd = std::process::Command::new("powershell");
    cmd.arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script_path)
        .arg("-Repo")
        .arg(&validated_repo)
        .arg("-Channel")
        .arg(channel.as_str())
        .arg("-InstallDir")
        .arg(&install_dir);

    // Pass token via child environment variable rather than CLI argument so it never leaks in process listings
    if let Some(t) = resolved_token.filter(|s| !s.trim().is_empty()) {
        cmd.env("GITHUB_TOKEN", t.trim());
    }
    if check_only {
        cmd.arg("-CheckOnly");
    }
    if force {
        cmd.arg("-Force");
    }

    let status = cmd.status()?;
    if !status.success() {
        return Err(format!("Host updater exited with status {status}").into());
    }
    Ok(())
}

fn run_quest_updater(
    repo: &str,
    channel: UpdateChannelArg,
    token: Option<String>,
    serial: Option<String>,
    check_only: bool,
    force: bool,
    sync_device_config: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let validated_repo = validate_github_repo_slug(repo)?;
    let exe_path = std::env::current_exe()?;
    let install_dir = exe_path
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Unable to determine quad-desk-host installation directory",
            )
        })?;

    // Only execute updater scripts located alongside the installed executable (never untrusted CWD)
    let script_path = install_dir.join("scripts").join("update-quest.ps1");
    if !script_path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "update-quest.ps1 not found at trusted install path {}",
                script_path.display()
            ),
        )
        .into());
    }

    let resolved_token = token.or_else(|| std::env::var("GITHUB_TOKEN").ok());
    let mut cmd = std::process::Command::new("powershell");
    cmd.arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script_path)
        .arg("-Repo")
        .arg(&validated_repo)
        .arg("-Channel")
        .arg(channel.as_str());

    // Pass token via child environment variable rather than CLI argument so it never leaks in process listings
    if let Some(t) = resolved_token.filter(|s| !s.trim().is_empty()) {
        cmd.env("GITHUB_TOKEN", t.trim());
    }
    if let Some(s) = serial.filter(|s| !s.trim().is_empty()) {
        let clean_serial = s.trim();
        if !clean_serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid ADB device serial format",
            )
            .into());
        }
        cmd.arg("-Serial").arg(clean_serial);
    }
    if check_only {
        cmd.arg("-CheckOnly");
    }
    if force {
        cmd.arg("-Force");
    }
    if sync_device_config {
        cmd.arg("-SyncDeviceConfig");
    }

    let status = cmd.status()?;
    if !status.success() {
        return Err(format!("Quest updater exited with status {status}").into());
    }
    Ok(())
}

fn run_watch_daemon() -> Result<(), HostError> {
    let initial = enumerate_display_topology(1)?;
    log_topology_snapshot(&initial);

    let virtual_count = initial.monitors.iter().filter(|m| m.is_virtual_display).count();
    if virtual_count == 0 {
        warn!(
            "No MttVDD virtual displays detected yet. Install MikeTheTech Virtual Display Driver \
             and run `quad-desk-host generate-mttvdd --monitors 3 --output C:\\VirtualDisplayDriver\\vdd_settings.xml`."
        );
    } else {
        info!(virtual_count, "Detected active MttVDD virtual display outputs");
    }

    let (_watcher, rx) = DisplayChangeWatcher::spawn(initial)?;
    info!("Listening for Windows WM_DISPLAYCHANGE topology updates (Ctrl+C to exit)...");

    while let Ok(event) = rx.recv() {
        info!(
            generation = event.snapshot.generation,
            added = event.diff.added.len(),
            removed = event.diff.removed_devices.len(),
            geometry_changed = event.diff.geometry_changed.len(),
            unchanged = event.diff.unchanged_devices.len(),
            "Display topology updated via WM_DISPLAYCHANGE"
        );
        log_topology_snapshot(&event.snapshot);
    }

    Ok(())
}

fn run_zero_copy_capture_daemon(
    fps: u32,
    only_monitor: Option<u8>,
    keepalive_ms: u64,
) -> Result<(), HostError> {
    let initial = enumerate_display_topology(1)?;
    log_topology_snapshot(&initial);

    let (_watcher, topo_rx) = DisplayChangeWatcher::spawn(initial.clone())?;
    let (mut manager, cap_rx) = CaptureManager::new(CaptureConfig {
        target_fps: fps,
        static_keepalive_ms: keepalive_ms,
        cursor_mode: CursorMode::SeparateSprite,
    });
    manager.start_all(&initial, only_monitor)?;

    info!(
        target_fps = fps,
        keepalive_ms,
        "Zero-copy DXGI Desktop Duplication active (VRAM-only ID3D11Texture2D, Ctrl+C to stop)"
    );

    let mut last_report = Instant::now();
    loop {
        while let Ok(topo_event) = topo_rx.try_recv() {
            manager.apply_topology_update(&topo_event.snapshot, &topo_event.diff, only_monitor);
        }

        match cap_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(CaptureEvent::FastRecovered {
                monitor_id,
                recovery_count,
            }) => {
                info!(
                    monitor_id,
                    recovery_count,
                    "Monitor recovered seamlessly from DXGI_ERROR_ACCESS_LOST"
                );
            }
            Ok(CaptureEvent::GeometryChanged {
                monitor_id,
                device_name,
            }) => {
                warn!(
                    monitor_id,
                    device = %device_name,
                    "Monitor geometry changed; waiting for WM_DISPLAYCHANGE topology sync"
                );
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if last_report.elapsed() >= Duration::from_secs(2) {
            for s in manager.stats_snapshot() {
                info!(
                    monitor_id = s.monitor_id,
                    vram_frames_ready = s.frames_encoded,
                    static_skipped = s.frames_skipped_static,
                    cursor_only = s.cursor_only_updates,
                    keepalives = s.keepalives_sent,
                    fast_recoveries = s.access_lost_fast_recoveries,
                    "Zero-copy capture telemetry"
                );
            }
            last_report = Instant::now();
        }
    }

    manager.stop_all();
    Ok(())
}

fn run_asic_encode_daemon(
    codec: VideoCodec,
    override_bitrate_mbps: Option<u32>,
    fps: u32,
    only_monitor: Option<u8>,
    with_audio: bool,
) -> Result<(), HostError> {
    let initial = enumerate_display_topology(1)?;
    log_topology_snapshot(&initial);

    let (_watcher, topo_rx) = DisplayChangeWatcher::spawn(initial.clone())?;
    let (mut capture_mgr, cap_rx) = CaptureManager::new(CaptureConfig {
        target_fps: fps,
        static_keepalive_ms: 1000,
        cursor_mode: CursorMode::SeparateSprite,
    });
    capture_mgr.start_all(&initial, only_monitor)?;

    let mut encode_mgr = EncodePipelineManager::new(codec, fps, override_bitrate_mbps);
    encode_mgr.register_monitors(&initial.monitors);

    let mut audio_session = if with_audio {
        match WasapiLoopbackWorker::spawn(AudioCaptureConfig::default()) {
            Ok((worker, rx)) => Some((worker, rx)),
            Err(e) => {
                warn!("WASAPI audio unavailable ({e}); continuing video-only");
                None
            }
        }
    } else {
        None
    };

    info!(
        codec = ?codec,
        fps,
        audio_enabled = audio_session.is_some(),
        "Zero-copy VRAM Capture -> ID3D11VideoProcessor NV12 -> ASIC Encode (+ QPC WASAPI Opus) active (Ctrl+C to stop)"
    );

    let mut last_report = Instant::now();
    loop {
        while let Ok(topo_event) = topo_rx.try_recv() {
            for changed in &topo_event.diff.geometry_changed {
                encode_mgr.drop_monitor(changed.monitor_id);
            }
            encode_mgr.register_monitors(&topo_event.snapshot.monitors);
            capture_mgr.apply_topology_update(&topo_event.snapshot, &topo_event.diff, only_monitor);
        }

        // Drain QPC-stamped Opus audio packets alongside video frames (forwarded to UDP :9942 in transport layer)
        if let Some((_, ref audio_rx)) = audio_session {
            while let Ok(_opus_pkt) = audio_rx.try_recv() {}
        }

        match cap_rx.recv_timeout(Duration::from_millis(25)) {
            Ok(CaptureEvent::GpuFrame {
                frame, force_idr, ..
            }) => {
                if let Err(e) = encode_mgr.encode_and_packetize(&frame, force_idr) {
                    error!(
                        monitor_id = frame.meta.monitor_id,
                        "ASIC hardware encode failed: {e}"
                    );
                }
            }
            Ok(CaptureEvent::FastRecovered { monitor_id, .. }) => {
                encode_mgr.request_keyframe(monitor_id);
            }
            Ok(CaptureEvent::GeometryChanged { monitor_id, .. }) => {
                encode_mgr.drop_monitor(monitor_id);
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if last_report.elapsed() >= Duration::from_secs(2) {
            for stat in encode_mgr.telemetry_snapshot() {
                info!(
                    monitor_id = stat.monitor_id,
                    encoded_frames = stat.frames_encoded,
                    idr_keyframes = stat.idr_keyframes,
                    udp_packets = stat.udp_packets_emitted,
                    last_encode_us = stat.last_encode_time_us,
                    total_mb = format!("{:.2}", stat.bytes_encoded as f64 / 1_000_000.0),
                    "ASIC hardware encoder telemetry"
                );
            }
            if let Some((ref worker, _)) = audio_session {
                let a = worker.stats_snapshot();
                info!(
                    opus_packets = a.packets_encoded,
                    opus_kb = format!("{:.1}", a.bytes_encoded as f64 / 1000.0),
                    last_qpc_us = a.last_qpc_us,
                    device_recoveries = a.device_recoveries,
                    "WASAPI Opus QPC-synced audio telemetry"
                );
            }
            last_report = Instant::now();
        }
    }

    if let Some((mut worker, _)) = audio_session {
        worker.stop();
    }
    capture_mgr.stop_all();
    Ok(())
}

fn run_wasapi_audio_daemon(config: AudioCaptureConfig) -> Result<(), HostError> {
    let (mut worker, audio_rx) = WasapiLoopbackWorker::spawn(config)?;
    info!(
        sample_rate_hz = config.sample_rate_hz,
        channels = config.channels,
        frame_ms = config.frame_duration.as_ms(),
        bitrate_kbps = config.bitrate_bps / 1000,
        "WASAPI Loopback -> Opus 128 kbps QPC capture active (Ctrl+C to stop)"
    );

    let mut last_report = Instant::now();
    loop {
        match audio_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(_pkt) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if last_report.elapsed() >= Duration::from_secs(2) {
            let s = worker.stats_snapshot();
            info!(
                opus_packets = s.packets_encoded,
                opus_kb = format!("{:.1}", s.bytes_encoded as f64 / 1000.0),
                silent_buffers = s.silent_buffers,
                device_recoveries = s.device_recoveries,
                last_qpc_us = s.last_qpc_us,
                "WASAPI Loopback Opus telemetry"
            );
            last_report = Instant::now();
        }
    }

    worker.stop();
    Ok(())
}

fn filter_topology_for_monitor(
    snapshot: &DisplayTopologySnapshot,
    only_monitor: Option<u8>,
) -> DisplayTopologySnapshot {
    let Some(target_id) = only_monitor else {
        return snapshot.clone();
    };
    let mut filtered = snapshot.clone();
    filtered.monitors.retain(|m| m.monitor_id == target_id);
    filtered
}

#[cfg(windows)]
fn sample_process_cpu_time_us() -> u64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok.is_ok() {
        let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
        let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
        // FILETIME is in 100-ns units -> divide by 10 for microseconds
        (k + u) / 10
    } else {
        0
    }
}

#[cfg(not(windows))]
fn sample_process_cpu_time_us() -> u64 {
    0
}

fn run_full_host_daemon(
    codec: VideoCodec,
    override_bitrate_mbps: Option<u32>,
    fps: u32,
    hostname: String,
    audio_frame_duration: OpusFrameDurationMs,
    only_monitor: Option<u8>,
    enable_audio: bool,
    custom_pin: Option<String>,
    require_pairing: bool,
    usb_only: bool,
) -> Result<(), HostError> {
    let initial_raw = enumerate_display_topology(1)?;
    let initial = filter_topology_for_monitor(&initial_raw, only_monitor);
    log_topology_snapshot(&initial);

    let pairing = Arc::new(HostPairingManager::new(
        hostname.clone(),
        require_pairing,
        custom_pin,
    ));
    if pairing.require_pairing() {
        info!(
            pairing_pin = %pairing.active_pin(),
            trusted_devices = pairing.trusted_client_count(),
            "PIN Pairing ACTIVE — enter this 6-digit PIN on Quest 3 / Android to pair"
        );
    } else {
        warn!("Open LAN mode enabled (--open-lan); PIN authentication is bypassed");
    }

    let shared = Arc::new(HostSessionShared::new(initial.clone(), codec, pairing));
    let mut net_server = HostNetworkServer::start(hostname, Arc::clone(&shared), usb_only)?;

    let (_watcher, topo_rx) = DisplayChangeWatcher::spawn(initial_raw)?;
    let (mut capture_mgr, cap_rx) = CaptureManager::new(CaptureConfig {
        target_fps: fps,
        static_keepalive_ms: 1000,
        cursor_mode: CursorMode::SeparateSprite,
    });
    capture_mgr.start_all(&initial, only_monitor)?;

    let mut encode_mgr = EncodePipelineManager::new(codec, fps, override_bitrate_mbps);
    encode_mgr.register_monitors(&initial.monitors);

    let mut audio_session = if enable_audio {
        match WasapiLoopbackWorker::spawn(AudioCaptureConfig {
            frame_duration: audio_frame_duration,
            ..Default::default()
        }) {
            Ok((worker, rx)) => Some((worker, rx)),
            Err(e) => {
                warn!("WASAPI audio unavailable ({e}); streaming video-only");
                None
            }
        }
    } else {
        None
    };

    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as f64)
        .unwrap_or(1.0);

    info!(
        codec = ?codec,
        fps,
        only_monitor = ?only_monitor,
        audio_enabled = audio_session.is_some(),
        usb_only,
        "QuadDesk Windows 11 Host Daemon LIVE (AES-256-GCM encrypted) — Control TCP:9941 | Media UDP:9942"
    );

    let mut last_report = Instant::now();
    let mut last_cpu_us = sample_process_cpu_time_us();
    let mut interval_per_monitor: std::collections::HashMap<u8, (u64, u64)> =
        std::collections::HashMap::new();
    let mut interval_audio_packets: u64 = 0;
    let mut interval_audio_bytes: u64 = 0;

    loop {
        // 1. Live WM_DISPLAYCHANGE topology sync
        while let Ok(topo_event) = topo_rx.try_recv() {
            let filtered = filter_topology_for_monitor(&topo_event.snapshot, only_monitor);
            shared.update_topology(filtered.clone());
            for changed in &topo_event.diff.geometry_changed {
                encode_mgr.drop_monitor(changed.monitor_id);
            }
            encode_mgr.register_monitors(&filtered.monitors);
            capture_mgr.apply_topology_update(&filtered, &topo_event.diff, only_monitor);
        }

        // 2. Service immediate IDR keyframe requests received over TCP :9941
        for mon_id in shared.take_pending_idr_requests() {
            capture_mgr.request_idr(mon_id);
            encode_mgr.request_keyframe(mon_id);
        }

        let client_connected = shared.client_udp_target().is_some();

        // 3. Stream QPC-stamped WASAPI Opus audio packets over UDP :9942 (pre-capture drain)
        if let Some((_, ref audio_rx)) = audio_session {
            while let Ok(audio_pkt) = audio_rx.try_recv() {
                if client_connected {
                    net_server.send_media_datagram(&audio_pkt.udp_datagram);
                    interval_audio_packets += 1;
                    interval_audio_bytes += audio_pkt.opus_bytes_len as u64;
                }
            }
        }

        // 4. Encode zero-copy VRAM frames on ASIC and stream MTU-safe UDP :9942 video chunks
        match cap_rx.recv_timeout(Duration::from_millis(4)) {
            Ok(CaptureEvent::GpuFrame {
                frame, force_idr, ..
            }) => {
                if !client_connected {
                    continue;
                }
                let mon_id = frame.meta.monitor_id;
                match encode_mgr.encode_and_packetize(&frame, force_idr) {
                    Ok(Some((unit, datagrams))) => {
                        let entry = interval_per_monitor.entry(mon_id).or_insert((0, 0));
                        entry.0 += 1;
                        entry.1 += unit.nal_bytes.len() as u64;
                        for pkt in &datagrams {
                            net_server.send_media_datagram(pkt);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        error!(monitor_id = mon_id, "ASIC encode error: {e}");
                    }
                }
            }
            Ok(CaptureEvent::FastRecovered { monitor_id, .. }) => {
                encode_mgr.request_keyframe(monitor_id);
            }
            Ok(CaptureEvent::GeometryChanged { monitor_id, .. }) => {
                encode_mgr.drop_monitor(monitor_id);
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // 5. Post-capture audio drain keeps 10 ms Opus UDP pacing jitter <= 4 ms
        if let Some((_, ref audio_rx)) = audio_session {
            while let Ok(audio_pkt) = audio_rx.try_recv() {
                if client_connected {
                    net_server.send_media_datagram(&audio_pkt.udp_datagram);
                    interval_audio_packets += 1;
                    interval_audio_bytes += audio_pkt.opus_bytes_len as u64;
                }
            }
        }

        let elapsed = last_report.elapsed();
        if elapsed >= Duration::from_secs(5) {
            let secs = elapsed.as_secs_f64().max(0.001);
            let now_cpu_us = sample_process_cpu_time_us();
            let cpu_pct = ((now_cpu_us.saturating_sub(last_cpu_us) as f64)
                / (secs * 1_000_000.0 * logical_cpus))
                * 100.0;

            let mut total_bytes: u64 = 0;
            let mut per_mon_summary: Vec<(u8, String)> = interval_per_monitor
                .iter()
                .map(|(&id, &(frames, bytes))| {
                    total_bytes += bytes;
                    let m_fps = (frames as f64) / secs;
                    let m_mbps = ((bytes as f64) * 8.0) / (secs * 1_000_000.0);
                    (id, format!("m{id}={m_fps:.1}fps/{m_mbps:.1}Mbps"))
                })
                .collect();
            per_mon_summary.sort_by_key(|(id, _)| *id);
            let breakdown = if per_mon_summary.is_empty() {
                "idle".to_string()
            } else {
                per_mon_summary
                    .into_iter()
                    .map(|(_, s)| s)
                    .collect::<Vec<_>>()
                    .join(" ")
            };

            let total_mbps = ((total_bytes as f64) * 8.0) / (secs * 1_000_000.0);
            let audio_pps = (interval_audio_packets as f64) / secs;
            let audio_kbps = ((interval_audio_bytes as f64) * 8.0) / (secs * 1_000.0);
            let audio_qpc_us = audio_session
                .as_ref()
                .map(|(w, _)| w.stats_snapshot().last_qpc_us)
                .unwrap_or(0);
            let cap_stats = capture_mgr.stats_snapshot();
            let total_static_skipped: u64 =
                cap_stats.iter().map(|s| s.frames_skipped_static).sum();
            let total_dxgi_recoveries: u64 =
                cap_stats.iter().map(|s| s.access_lost_fast_recoveries).sum();
            let client_str = shared
                .client_udp_target()
                .map(|a| a.to_string())
                .unwrap_or_else(|| "waiting for Quest/Android client".to_string());
            info!(
                client = %client_str,
                active_monitors = capture_mgr.active_monitor_count(),
                total_bitrate_mbps = format!("{total_mbps:.2}"),
                audio_pps = format!("{audio_pps:.1}"),
                audio_kbps = format!("{audio_kbps:.1}"),
                audio_qpc_us,
                static_skipped = total_static_skipped,
                dxgi_recoveries = total_dxgi_recoveries,
                host_cpu_pct = format!("{cpu_pct:.2}%"),
                monitors = %breakdown,
                "QuadDesk multi-monitor + WASAPI Opus host status"
            );
            last_report = Instant::now();
            last_cpu_us = now_cpu_us;
            interval_per_monitor.clear();
            interval_audio_packets = 0;
            interval_audio_bytes = 0;
        }
    }

    if let Some((mut worker, _)) = audio_session {
        worker.stop();
    }
    capture_mgr.stop_all();
    net_server.stop();
    Ok(())
}

fn log_topology_snapshot(snapshot: &DisplayTopologySnapshot) {
    let vd = snapshot.virtual_desktop;
    info!(
        generation = snapshot.generation,
        virtual_desktop = %format!("origin=({}, {}) size={}x{}", vd.x, vd.y, vd.width, vd.height),
        active_monitors = snapshot.monitors.len(),
        "DXGI display topology snapshot"
    );

    for mon in &snapshot.monitors {
        let color = match mon.color_depth {
            ColorDepth::Sdr8Bit => "SDR-8bit",
            ColorDepth::Hdr10Bit => "HDR-10bit",
        };
        let kind = if mon.is_virtual_display { "VIRTUAL/MttVDD" } else { "PHYSICAL" };
        let primary = if mon.is_primary { " [PRIMARY]" } else { "" };
        info!(
            id = mon.monitor_id,
            device = %mon.device_name,
            rect = %format!("x={} y={} {}x{} @ {}Hz", mon.rect.x, mon.rect.y, mon.rect.width, mon.rect.height, mon.refresh_hz),
            color,
            kind,
            adapter = %mon.adapter_name,
            "  Monitor #{}{}",
            mon.monitor_id,
            primary
        );
    }
}
