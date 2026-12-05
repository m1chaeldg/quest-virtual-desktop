# QuadDesk — Rust Workspace (`quad-desk/`)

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




