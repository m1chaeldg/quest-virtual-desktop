# QuadDesk — Rust Workspace (`quad-desk/`)

> **Looking for installation, user, or build guides?** See the **[Project README](../README.md)**, **[Installation Guide](../docs/INSTALL.md)**, **[User Guide](../docs/USER_GUIDE.md)**, **[Developer & Build Guide](../docs/DEVELOPER_GUIDE.md)**, **[Architecture & Protocol](../docs/ARCHITECTURE_AND_PROTOCOL.md)**, and **[Troubleshooting](../docs/TROUBLESHOOTING.md)**.

Single Cargo workspace sharing identical wire-protocol types between the Windows 11 host (`host-windows`) and the Meta Quest 3 client (`client-quest`).

## Workspace Layout

```text
quad-desk/
├── Cargo.toml                  # Workspace root
├── crates/
│   ├── protocol/               # Shared 20-byte MediaPacketHeader, ControlMessage, DisplayTopologySnapshot
│   ├── host-windows/           # Windows 11 daemon: MttVDD config + DXGI IDXGIOutput topology + WM_DISPLAYCHANGE watcher
│   └── client-quest/           # Android cdylib sharing identical protocol types
└── android/                    # Quest 3 NativeActivity AndroidManifest.xml
```

## Windows 11 Host — Step A: Virtual Display Layer (MttVDD + DXGI Topology)

1. Install **Virtual Display Driver (MttVDD / MikeTheTech)** on Windows 11.
2. Generate a `vdd_settings.xml` for 3–4 virtual monitors (1080p or 1440p @ 60 Hz, SDR 8-bit or HDR 10-bit):
   ```powershell
   cargo run -p quad-desk-host-windows -- generate-mttvdd --monitors 3 --width 2560 --height 1440 --refresh-hz 60 --output C:\VirtualDisplayDriver\vdd_settings.xml
   ```
3. Enumerate active `IDXGIOutput` monitors and virtual desktop bounding rectangles `(x, y, width, height)`:
   ```powershell
   cargo run -p quad-desk-host-windows -- topology
   ```
4. Run the live `WM_DISPLAYCHANGE` hot-plug watcher daemon:
   ```powershell
   cargo run -p quad-desk-host-windows -- watch
   ```

## Windows 11 Host — Step B: Zero-Copy DXGI Desktop Duplication

Run dedicated per-monitor `IDXGIOutputDuplication` capture threads (VRAM-only `ID3D11Texture2D`, dirty-rect idle throttling, hardware cursor sprite extraction, and fast `DXGI_ERROR_ACCESS_LOST` recovery):

```powershell
cargo run -p quad-desk-host-windows -- capture --fps 60
```

## Windows 11 Host — Step C: ASIC-Only Hardware Video Encoding

Run zero-copy `BGRA8` → `NV12` (`ID3D11VideoProcessor`) + fixed-function ASIC encoding (`NVENC` / `AMF` / `QuickSync`, Ultra-Low Latency, 0 B-frames, Intra-Refresh, 15–25 Mbps, Keyframe-on-Demand) + MTU-safe (`<= 1200B`) packetization:

```powershell
cargo run -p quad-desk-host-windows -- encode --codec hevc --bitrate-mbps 20 --fps 60 --with-audio
```

## Windows 11 Host — Step D: WASAPI Loopback & Opus 128 kbps QPC Sync

Capture default Windows playback audio (YouTube / browser) at 48 kHz stereo via `IAudioClient` (`AUDCLNT_STREAMFLAGS_LOOPBACK`), encode 10 ms or 20 ms frames with Opus (`OPUS_APPLICATION_AUDIO` @ 128 kbps), and stamp every packet with the shared `QueryPerformanceCounter` microsecond clock:

```powershell
cargo run -p quad-desk-host-windows -- audio --frame-ms 10 --bitrate-kbps 128
```

## Windows 11 Host — Step E: OS Input Injection (`SendInput`) & Full Daemon

Run the complete Windows 11 host daemon (MttVDD DXGI Topology + Zero-Copy Capture + ASIC HEVC/AV1 Encode + WASAPI Opus QPC Audio + Win32 `SendInput` `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` over LAN ports `9940–9942`):

```powershell
cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60
```

## Section 3 — Shared Network Protocol (`crates/protocol`)

`quad-desk-protocol` is the single wire-protocol source of truth shared across `host-windows`, `client-quest`, and the Android Kotlin client:

- **Discovery (`discovery.rs`, UDP port `9940` / mDNS `_quaddesk._udp.local.`):** Broadcasts `QUAD_DESK_HELLO|<hostname>|9941|9942|<monitor_count>|<codecs>|<host_ip>` and answers `QUAD_DESK_PROBE`.
- **Control & Input (`control.rs`, TCP port `9941`):** Length-prefixed binary framing (`CompactControlPacket`) for codec/monitor/initial-quad-layout handshake, `PointerEvent`, `KeyEvent`, `RequestKeyframe(monitor_id)`, `LayoutUpdate`, and QPC RTT `Ping`/`Pong` (plus `serde` + `bincode` `ControlMessage`).
- **Video & Audio Streams (`media.rs`, UDP port `9942`):** Exact 20-byte `#[repr(C, packed)] MediaPacketHeader`, MTU-safe NAL fragmenter (`fragment_video_nal`, `<= 1200` bytes payload), Opus packer (`pack_audio_opus`), and out-of-order `FrameReassembler` with automatic IDR keyframe loss signaling.

```powershell
cargo test -p quad-desk-protocol
```

## Section 4 — Meta Quest 3 Native OpenXR Client (`crates/client-quest`)

Built as a native Android Rust `cdylib` (`openxr 0.22+`, `ndk`, `android-activity`) with zero Unity/Unreal overhead.

### Step A — Required & Optional OpenXR Extensions (`src/xr/`)

`QuestXrInstance::create` initializes the Android OpenXR loader (`xrInitializeLoaderKHR`), negotiates extensions, calls `xrCreateInstance`, probes HMD layer/passthrough/hand-tracking capabilities, and resolves function pointers:

- **Required:** `XR_KHR_android_create_instance`, `XR_KHR_vulkan_enable2` (or `XR_KHR_opengl_es_enable` fallback), `XR_FB_passthrough`, `XR_KHR_android_surface_swapchain`
- **Optional (auto-enabled when supported):** `XR_KHR_composition_layer_cylinder`, `XR_EXT_hand_tracking`

### Step B — Zero-Copy Hardware Video Decode → OpenXR Swapchain (`src/video/`)

For each active `monitor_id`, `ZeroCopyMonitorSurface::create` runs the zero-copy Snapdragon XR2 Gen 2 decode pipeline:

1. Calls `xrCreateSwapchainAndroidSurfaceKHR` (`format = 0`, `SAMPLED | COLOR_ATTACHMENT`) to obtain `(XrSwapchain, jobject Surface)`.
2. Bridges the JNI `Surface` to an owned `ANativeWindow` via `ANativeWindow_fromSurface`.
3. Configures Android NDK `AMediaCodec` (`video/hevc` or `video/av01` with `low-latency`, realtime `priority`, and Qualcomm XR2 low-latency flags) directly against that `ANativeWindow`.
4. Routes UDP `:9942` fragments through `quad_desk_protocol::FrameReassembler`, feeds reassembled NAL units into `AMediaCodec`, and calls `AMediaCodec_releaseOutputBuffer(codec, idx, true)` so decoded frames render directly into the OpenXR swapchain surface with zero Adreno GPU shader copies (dropping stale queued frames and signaling `RequestIdrKeyframe` on packet loss).

### Step C — OpenXR Compositor Layer Stack (`src/compositor/`)

`CompositorFrameLoop::tick_frame` executes `xrWaitFrame → xrBeginFrame → xrEndFrame` submitting layers in back-to-front Painter's Algorithm order (`XR_ENVIRONMENT_BLEND_MODE_OPAQUE` or `ALPHA_BLEND` for rounded corners):

- **Layer 0 (`passthrough.rs`):** `XrCompositionLayerPassthroughFB` (`XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB`) for full-room color passthrough of your physical keyboard, mouse, and desk.
- **Layers 1..N (`monitor_layers.rs`):** One `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR` per `monitor_id` pointing directly at that monitor's zero-copy `XrSwapchain`, posed in a comfortable arc (`1.2m × 0.675m` at `1.3m` distance).
- **Layer N+1 (`overlay.rs`, optional):** Ultra-lightweight `XrCompositionLayerProjection` generating 2 untextured triangles per laser ray and monitor grab handle (omitted completely when idle).

### Step D — Audio Playback (`AAudio` / `oboe`, `src/audio/`)

- **Dedicated Low-Latency Output (`oboe_player.rs`):** Runs a dedicated `oboe` (`AAudio`) thread in `PerformanceMode::LowLatency` + `SharingMode::Exclusive` (48 kHz stereo `f32`) with a zero-allocation, non-blocking real-time callback.
- **Opus Decode + PLC (`opus_decoder.rs`):** Decodes incoming UDP `:9942` Opus packets into a **20–40 ms** jitter buffer (`target = 30 ms`), synthesizing Opus Packet Loss Concealment on transient Wi-Fi drops.
- **±25 ms A/V Lipsync (`jitter_buffer.rs`):** Shares the host QPC timestamp anchor (`AvClockAnchor`) with Section 4B rendered video frames and subtly drift-corrects playback rate (`1.0 ± 0.8%`) whenever audio drifts more than **±25 ms** from video.

### Step E — Spatial Interaction & Window Management (`src/interaction/`)

- **Aim Raycasting (`openxr_actions.rs`, `raycast.rs`):** Queries the Quest Touch Plus controller aim pose (`XrSpaceLocation`) each frame and intersects its `-Z` forward ray with every monitor's 3D quad plane.
- **TCP `PointerEvent` Dispatch (`window_manager.rs`, `tcp_control.rs`):** Hits inside `[0.0..1.0]` UV bounds send `PointerEvent(monitor_id, u, v, buttons, scroll)` immediately over `TCP_NODELAY` port `9941` to Windows `SendInput`.
- **Grip 6-DoF Repositioning & Thumbstick Scaling:** Holding **Grip** while pointing at a monitor locks its `XrPosef` to the controller delta so you can drag displays closer/farther or rearrange them around your desk; **thumbstick up/down** smoothly scales `XrExtent2Df` while preserving aspect ratio.

```bash
# Run host-side extension, UDP video, compositor, audio & raycast/window-manager tests
cargo test -p quad-desk-client-quest
```

## Section 5 — Android / Quest 3 Packaging (`android/`)

- **Build Target:** `cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release -p quad-desk-client-quest`
- **OpenXR Loader:**
  - **Dynamic (default):** Copy `libopenxr_loader.so` from the Meta OpenXR Mobile SDK into `android/app/src/main/jniLibs/arm64-v8a/`.
  - **Static alternative:** Build with `--no-default-features --features openxr-static` (no `.so` file required).
- **`AndroidManifest.xml` (`android/app/src/main/AndroidManifest.xml`):** Includes `INTERNET`, `com.oculus.permission.USE_SCENE`, `com.oculus.feature.PASSTHROUGH` (`required="true"`), and `android.hardware.vr.headtracking` (`required="true"`, `version="1"`).
- **One-Command Packaging:**
  - Windows PowerShell: `.\android\build-quest-apk.ps1` (or `.\android\build-quest-apk.ps1 -StaticLoader`)
  - Linux / macOS: `./android/build-quest-apk.sh` (or `./android/build-quest-apk.sh --static`)

## Milestone 1 — Single-Monitor Zero-Copy Video Pipeline Verification

1. **Start Windows 11 Host (Monitor 0, ASIC HEVC, 60 FPS, zero-copy VRAM):**
   ```powershell
   cargo run --release -p quad-desk-host-windows -- serve --monitor 0 --codec hevc --fps 60 --no-audio
   ```
   Logs live `fps`, `bitrate_mbps`, and `host_cpu_pct` every 5 seconds (target: `60.0 FPS` at `< 3%` host CPU).
2. **Build & Sideload Quest 3 APK:**
   ```powershell
   .\android\build-quest-apk.ps1
   adb install -r .\android\app\build\outputs\apk\release\app-release.apk
   ```
3. **Launch QuadDesk on Quest 3:**
   `android_main` starts headless Vulkan2 OpenXR (`XR_FB_passthrough` Layer 0), auto-discovers the Windows host on UDP `9940`, negotiates HEVC Monitor 0 on TCP `9941`, binds 1 `XrCompositionLayerQuad` directly to `XR_KHR_android_surface_swapchain` + `AMediaCodec`, and logs `monitor0_decoded_fps` via `adb logcat -s QuadDeskQuest`.

## Milestone 2 — Multi-Monitor Scaling (3–4 Virtual Displays in an Arc)

1. **Install MttVDD & Provision 3–4 Virtual Displays on Windows 11:**
   Install **Virtual Display Driver (MttVDD / MikeTheTech)**, then generate `vdd_settings.xml` for 3 or 4 virtual displays (1080p or 1440p @ 60 Hz):
   ```powershell
   cargo run --release -p quad-desk-host-windows -- generate-mttvdd --monitors 4 --width 2560 --height 1440 --refresh-hz 60 --output C:\VirtualDisplayDriver\vdd_settings.xml
   ```
   Restart the MttVDD adapter (or toggle it in Device Manager) and verify Windows detects all virtual displays with:
   ```powershell
   cargo run --release -p quad-desk-host-windows -- topology
   ```
2. **Start Multi-Monitor Windows 11 Host Daemon (`HashMap<u8, MonitorStreamWorker>` + `HashMap<u8, MonitorEncodeSlot>`):**
   ```powershell
   cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60
   ```
   Every virtual display runs its own VRAM-only DXGI Desktop Duplication thread and hardware NVENC/AMF/QSV encode slot with dirty-rect idle throttling. Live 5-second telemetry logs per-monitor throughput (`m0=60.0fps/18.2Mbps m1=0.0fps/0.0Mbps m2=...`), `active_monitors`, and `host_cpu_pct`.
3. **Launch Quest 3 Multi-Monitor Client (`HashMap<u8, MonitorStream>`):**
   Build and install the APK (`.\android\build-quest-apk.ps1`), then open QuadDesk on Quest 3:
   - `MultiMonitorQuestRuntime` negotiates up to 4 displays over TCP `9941` (automatically clamped to `max_layer_count - 1` so Layer 0 `XR_FB_passthrough` is preserved).
   - Allocates one independent zero-copy `(XrSwapchain, ANativeWindow, AMediaCodec)` + `XrCompositionLayerQuad` inside `HashMap<u8, MonitorStream>` per display.
   - Floats all 3–4 monitors in a comfortable curved arc (`-34° / 0° / +34°` for 3 monitors, `-46° / -15° / +15° / +46°` for 4 monitors at `1.30m` radius) and logs per-monitor decoded FPS (`m0=... m1=... m2=... m3=...`) in `adb logcat -s QuadDeskQuest`.

## Milestone 3 — YouTube & Media Audio Sync

1. **Start Windows 11 Host with WASAPI Loopback → Opus 128 kbps → UDP `:9942` Enabled (default):**
   ```powershell
   cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60 --audio-frame-ms 10
   ```
   WASAPI Loopback captures default Windows playback audio at 48 kHz stereo, stamps every 10 ms Opus packet with the shared Windows `QueryPerformanceCounter` clock, and drains UDP `:9942` within `<= 4 ms` pacing jitter. Live telemetry reports `audio_pps` (`~100.0`), `audio_kbps` (`~128.0`), `audio_qpc_us`, and per-monitor video FPS.
2. **Play a 60 FPS YouTube Video on Monitor 1 in Quest 3:**
   - The Quest UDP `:9942` demux thread routes `stream_type == 1` Opus packets lock-free into the dedicated `OboeAudioPlayer` (`AAudio` `PerformanceMode::LowLatency` + `OpusUdpDecoder` with PLC + 20–40 ms `AudioJitterBuffer`).
   - Every decoded video frame on Monitor 1 (or any active virtual display) updates the shared lock-free `AvClockAnchor`. If A/V drift exceeds `±25 ms`, `AudioJitterBuffer` smoothly drift-corrects playback rate (`1.0 ± 0.8%`) without audible pitch steps.
   - Verify live sync in `adb logcat -s QuadDeskQuest`: `m1=60.0fps`, `audio_buf_ms=25..35`, `av_drift_ms` within `±25 ms`, and `audio_underruns=0`.

## Milestone 4 — Pointer, Keyboard & Quad Manipulation

1. **Ray-Quad Intersection → Windows `SendInput` (Point, Click & Scroll):**
   - `QuestControllerActions` binds the Meta Quest Touch controller aim pose (`XrSpaceLocation`), Trigger (left click), `B` (right click), thumbstick click (middle click), and thumbstick Y (vertical scroll).
   - Every frame inside `CompositorFrameLoop::tick_frame_dynamic`, `SpatialWindowManager` intersects the controller `-Z` aim ray against all 3–4 virtual monitors in 3D space and sends `PointerEvent(monitor_id, u, v, buttons_mask, scroll_delta_y)` over `TCP_NODELAY` port `9941`.
   - `host-windows` maps `(monitor_id, u, v)` into Windows virtual desktop coordinates `(0..=65535)` via `SM_XVIRTUALSCREEN` / `SM_CXVIRTUALSCREEN` and injects atomic events using `SendInput` (`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`).
2. **Keyboard Forwarding (`KeyEvent` → Windows `SendInput`):**
   - Paired Bluetooth/USB keyboards and Horizon OS soft-keyboard events on Quest 3 are drained from `AndroidApp::input_events_iter()`, mapped by `interaction::keyboard::build_key_event_packet`, and sent over TCP `9941`.
   - `host-windows` dispatches control/navigation keys and `Ctrl`/`Alt`/`Win` shortcuts (e.g., `Ctrl+C`, `Ctrl+L`, `Alt+Tab`, `Win+D`) via Win32 `wVk`, and printable text via layout-independent `KEYEVENTF_UNICODE`.
3. **Grip-to-Move & Thumbstick-to-Resize Quads:**
   - Hold **Grip** while pointing at any monitor quad to lock its `XrPosef` to the controller delta in full 6-DoF and drag it closer, farther, or anywhere around your physical desk with zero 1-frame compositor lag.
   - While holding **Grip**, push the **thumbstick up/down** to smoothly scale `XrExtent2Df` while preserving the monitor's native aspect ratio; releasing **Grip** sends `LayoutUpdate` over TCP `9941` and locks the quad at its new pose.

## Milestone 5 — Polish & Power Optimization

1. **Dirty-Rect Frame Skipping for Static Monitors (`host-windows`):**
   - `DirtyRectThrottle` skips hardware encode calls whenever `DXGI_OUTDUPL_FRAME_INFO` reports zero dirty/move rectangles and zero pixel updates, escalating idle monitors to deep `DXGI_ERROR_WAIT_TIMEOUT` sleep (`150 ms` wait intervals) to drop NVENC/AMF/QSV ASIC load to `0%` on static screens.
   - When a Quest client connects or sends `RequestKeyframe(monitor_id)` while a monitor is completely static, `MonitorDuplicator::clone_last_vram_frame()` immediately re-emits the cached VRAM `ID3D11Texture2D` to the hardware encoder for an instant zero-copy IDR frame without waiting for screen movement.
   - Live 5-second `serve` telemetry reports `static_skipped` alongside per-monitor FPS and `host_cpu_pct`.
2. **Automatic `DXGI_ERROR_ACCESS_LOST` Recovery (`host-windows`):**
   - `AccessLostRecoveryPolicy` handles UAC prompts, Win+L lock screens, resolution/HDR changes, and MttVDD topology resets automatically: attempts 1–2 perform a fast `IDXGIOutputDuplication` reopen (`25 ms` / `100 ms`), and persistent losses escalate to a full `ID3D11Device` + `IDXGIOutputDuplication` rebuild (`200 ms` / `500 ms` capped backoff) followed by an immediate IDR keyframe so Quest 3 resumes seamlessly.
   - Live telemetry tracks recovery counts via `dxgi_recoveries`.
3. **Flat (`XrCompositionLayerQuad`) ↔ Curved (`XrCompositionLayerCylinderKHR`) Layer Toggle (`client-quest`):**
   - Point at any virtual monitor (or hold Grip on it) and press the **A** button (`/user/hand/right/input/a/click`) on the Quest Touch controller to toggle that display on the fly between a flat `XrCompositionLayerQuad` and a curved `XrCompositionLayerCylinderKHR` (gracefully falling back to `Quad` if the runtime lacks `XR_KHR_composition_layer_cylinder`).
   - `SpatialWindowManager` switches hit-testing automatically to exact ray-cylinder intersection (`intersect_ray_with_cylinder`) when a monitor is curved so pointer clicks remain millimeter-accurate across the arc, and syncs the updated `curved_cylinder` state over TCP `9941` via `LayoutUpdate`.

## CI/CD & Versioning (GitHub Actions + Nerdbank.GitVersioning)

The repository uses **Nerdbank.GitVersioning** (`version.json` at the repo root) and `.github/workflows/build-and-release.yml` to build, version, and publish all three targets together:

- **Windows 11 Host (`x64`):** `QuadDesk-Host-Windows-x64-<version>.zip` (`quad-desk-host.exe` + PowerShell scripts + docs)
- **Meta Quest 3 OpenXR (`arm64-v8a`):** `QuadDesk-Quest3-arm64-<version>.apk` (built with `openxr-static`)
- **Android Companion App:** `QuadDesk-Android-<version>.apk`
- **Checksums:** `SHA256SUMS.txt`

### Release Triggers

- **Pull Requests to `main`:** Runs tests and builds all three targets without creating a release.
- **Push to `main`:** Builds all targets and creates/updates a **Draft GitHub Release**.
- **Push `v*` tag or manual `workflow_dispatch`:** Builds all targets and publishes a live GitHub Release.

### Optional Android / Quest Release Signing Secrets

Configure these repository secrets in GitHub (**Settings → Secrets and variables → Actions**) to enable release-signed APKs. If omitted, CI automatically falls back to debug signing (`-debug.apk`):

- `ANDROID_KEYSTORE_BASE64`: Base64-encoded `.jks` keystore file
- `ANDROID_STORE_PASSWORD`: Keystore password
- `ANDROID_KEY_PASSWORD`: Key password
- `ANDROID_KEY_ALIAS` *(optional)*: Key alias (defaults to `upload`)

### Auto-Update (`stable`, `prerelease`, `draft`)

- **Windows 11 Host:**
  ```powershell
  quad-desk-host update --repo owner/quaddesk --channel stable
  quad-desk-host update --repo owner/quaddesk --channel prerelease
  quad-desk-host update --repo owner/quaddesk --channel draft --token $env:GITHUB_TOKEN
  ```
- **Meta Quest 3 (One-Command ADB Sideload + Channel Sync):**
  ```powershell
  quad-desk-host update-quest --repo owner/quaddesk --channel stable --sync-device-config
  quad-desk-host update-quest --repo owner/quaddesk --channel prerelease
  quad-desk-host update-quest --repo owner/quaddesk --channel draft --token $env:GITHUB_TOKEN
  ```
- **Meta Quest 3 (On-Device Startup Checker):**
  `client-quest` reads `/sdcard/Android/data/com.quaddesk.quest/files/update_config.json` (`repo`, `channel`: `stable`/`prerelease`/`draft`, `auto_check`, `github_token`, `open_browser_on_update`) on startup, checks GitHub Releases asynchronously via JNI HTTPS, writes `latest_update_status.json`, and logs status to `adb logcat -s QuadDeskQuest`.





