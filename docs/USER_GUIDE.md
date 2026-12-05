# QuadDesk User Guide

Learn how to connect your devices, pair securely, navigate virtual monitors in mixed reality on Meta Quest 3, use the Android Companion App, and configure the Windows 11 Host CLI.

---

## Table of Contents

1. [Connecting Over Wi-Fi (Auto-Discovery & Manual IP)](#1-connecting-over-wi-fi-auto-discovery--manual-ip)
2. [Connecting Over USB-C Wired Tunnel Mode](#2-connecting-over-usb-c-wired-tunnel-mode)
3. [6-Digit PIN Pairing & Security](#3-6-digit-pin-pairing--security)
4. [Meta Quest 3 Controls & Spatial Desk Guide](#4-meta-quest-3-controls--spatial-desk-guide)
5. [Android Companion App Guide](#5-android-companion-app-guide)
6. [Windows 11 Host CLI Reference](#6-windows-11-host-cli-reference)
7. [Performance & Quality Best Practices](#7-performance--quality-best-practices)

---

## 1. Connecting Over Wi-Fi (Auto-Discovery & Manual IP)

1. Start the Windows 11 host daemon on your PC:
   ```powershell
   .\quad-desk-host.exe serve --codec hevc --fps 60
   ```
2. By default, the host broadcasts a `QUAD_DESK_HELLO` discovery beacon on **UDP port `9940`** (and supports `_quaddesk._udp.local.`).
3. **On Meta Quest 3:** Launch **QuadDesk** from *Library → Unknown Sources*. The native OpenXR client automatically listens on UDP `9940`, discovers your Windows 11 host, negotiates HEVC/AV1 monitors over TCP `9941`, and spawns your virtual monitor arc in full-color passthrough.
4. **On Android Companion:** Open the **Hosts** tab. Your Windows 11 PC appears automatically under discovered hosts.
   - If your router blocks UDP broadcasts, scroll down to **Connect to Windows 11 Host**, enter your PC's local IPv4 address (find it on Windows via `ipconfig`), keep ports `9941` (TCP) and `9942` (UDP), choose your preferred codec (`HEVC` or `AV1`), and tap **Connect Stream**.

---

## 2. Connecting Over USB-C Wired Tunnel Mode

If you are on congested hotel/office Wi-Fi or a network with client isolation, you can tunnel QuadDesk directly over a **USB-C cable**:

1. Connect your Meta Quest 3 or Android device to your Windows 11 PC via USB-C (with USB Debugging enabled).
2. Run the USB-C tunnel helper script on Windows 11:
   ```powershell
   .\scripts\start-usbc-tunnel.ps1
   ```
   *(Under the hood, this runs `adb reverse tcp:9941 tcp:9941`.)*
3. Make sure `quad-desk-host.exe serve` is running on Windows 11.
4. In the QuadDesk Android Companion **Hosts** tab, tap **Connect USB-C** inside the **USB-C Wired Tunnel Mode** card (connects directly to `127.0.0.1:9941`), then enter your 6-digit Pairing PIN.

---

## 3. 6-Digit PIN Pairing & Security

QuadDesk protects remote screen streaming and Win32 `SendInput` mouse/keyboard injection with **RFC 2104 HMAC-SHA256** challenge-response authentication:

- **First-Time Pairing:** When `quad-desk-host.exe serve` starts, it generates a random **6-digit Pairing PIN** and prints it in the terminal. Enter that PIN on your client when prompted.
- **Remembered Devices:** Once verified, the host issues a persisted **32-byte pairing token**, so future reconnects happen automatically without re-entering the PIN.
- **Fixed PIN (Optional):** Pass `--pin 123456` when launching `serve` if you want a deterministic PIN for headless setups.
- **Trusted Lab Mode (Optional):** On isolated private networks only, you can disable PIN pairing with `--open-lan`.

---

## 4. Meta Quest 3 Controls & Spatial Desk Guide

When QuadDesk runs on Meta Quest 3, **Layer 0** renders full-room color passthrough (`XR_FB_passthrough`) so your real keyboard, mouse, desk, and coffee stay visible while 1–4 crisp virtual displays float in front of you.

### Default Ergonomic Monitor Arc
QuadDesk automatically places your displays at a comfortable **1.30 m** viewing distance (`1.20 m × 0.675 m` for 16:9 screens):

| Monitor Count | Default Yaw Angles |
| :--- | :--- |
| **1 Monitor** | `0°` (centered) |
| **2 Monitors** | `-22°`, `+22°` |
| **3 Monitors** | `-34°`, `0°`, `+34°` |
| **4 Monitors** | `-46°`, `-15°`, `+15°`, `+46°` |

### Meta Quest Touch Controller Mapping

| Controller Input | Action in QuadDesk |
| :--- | :--- |
| **Point Controller (Aim Ray)** | Moves the Windows mouse cursor onto the targeted monitor (`SendInput`) |
| **Index Trigger** | Left Mouse Click / Drag |
| **B Button** | Right Mouse Click |
| **Thumbstick Click** | Middle Mouse Click |
| **Thumbstick Up / Down** *(not holding Grip)* | Vertical Mouse Wheel Scroll |
| **Hold Grip Button** *(pointing at a monitor)* | **6-DoF Grab & Move:** Locks the virtual monitor to your hand so you can drag it closer, farther, higher, or anywhere around your room. Releasing Grip locks the new pose and syncs `LayoutUpdate`. |
| **Hold Grip + Thumbstick Up / Down** | **Resize Monitor:** Smoothly scales the virtual monitor larger or smaller while preserving its native aspect ratio. |
| **A Button** *(pointing at or gripping a monitor)* | **Flat ↔ Curved Toggle:** Switches that monitor live between a flat plane (`XrCompositionLayerQuad`) and a curved wraparound display (`XrCompositionLayerCylinderKHR`), automatically updating raycast hit-testing. |

### Physical Keyboard & Mouse Usage
- **Option 1 — PC Keyboard & Mouse (Zero Latency):** Because Quest passthrough shows your real desk clearly, you can type and mouse directly on your Windows PC as normal while viewing your 3–4 virtual monitors in mixed reality.
- **Option 2 — Quest-Paired Bluetooth / USB Keyboard:** Pair a Bluetooth keyboard directly to your Quest 3 (or use the Horizon OS soft keyboard). QuadDesk captures key events and forwards shortcuts (`Ctrl+C`, `Ctrl+L`, `Alt+Tab`, `Win+D`) via Win32 `wVk` and international printable text via layout-independent `KEYEVENTF_UNICODE`.

---

## 5. Android Companion App Guide

The Android Companion App adapts automatically between a **bottom Navigation Bar** (phones) and a **side Navigation Rail** (tablets/foldables >= 700 dp), with a top toolbar offering **Light/Dark theme toggle** and **Auto-Update & Channels**.

### 1. Hosts Tab
- **Live LAN Scanner:** Listens on UDP `9940` for `QUAD_DESK_HELLO` beacons and lists available Windows 11 hosts with monitor count and supported codecs.
- **USB-C Wired Tunnel Card:** One-tap connect to `127.0.0.1:9941`.
- **Manual Connect & Saved Hosts:** Enter any IPv4 address, TCP/UDP port, and preferred codec (`HEVC` or `AV1`), and save hosts for quick reconnection.
- **6-Digit PIN Dialog:** Prompts automatically when connecting to an unpaired host.

### 2. Spatial Desk Tab
- **Virtual Monitor Selector & Arc Presets:** Switch between connected virtual displays, toggle **Flat Quad** vs **Curved Cylinder**, toggle **MR Passthrough Grid**, and toggle the live **Telemetry HUD**.
- **Layout Controls:** **Save Layout**, **Recenter**, or **Reset** your custom monitor arrangement.
- **Remote Input & IDR Recovery:** Touch/pointer interaction, keyboard input field for Win32 `SendInput`, audio mute toggle, and **Request IDR** button to force an instant fresh video keyframe.
- **Bidirectional Clipboard Sync:** View incoming Windows 11 clipboard text or tap **Push Clipboard to PC** to send UTF-8 text from Android to Windows over TCP `9941`.

### 3. Hardware Tab (Diagnostics)
- Inspects your Android/Quest device's real hardware capabilities via `MediaCodecList` and system features:
  - Hardware **HEVC (`video/hevc`)** and **AV1 (`video/av01`)** low-latency decoder availability
  - **AAudio / Low-Latency Audio** capability
  - **OpenXR / Passthrough / Head-tracking** feature flags
  - Live stream telemetry (FPS, bitrate, RTT, A/V sync drift, frame drops)
  - Built-in **Windows 11 + Quest 3 Readiness Checklist** with copyable PowerShell/ADB commands

### 4. Protocol Tab
- Interactive wire-protocol reference showing exact port assignments, packet framing, and Rust struct definitions with **Copy Rust Protocol** and **Share Wire Spec** actions.

---

## 6. Windows 11 Host CLI Reference

Run `quad-desk-host.exe --help` or `quad-desk-host.exe <subcommand> --help` anytime to see all options.

### Primary Streaming Command (`serve`)
```powershell
quad-desk-host.exe serve [OPTIONS]
```

| Flag | Default | Description |
| :--- | :--- | :--- |
| `--codec <hevc\|av1>` | `hevc` | Hardware ASIC video encoder codec |
| `--bitrate-mbps <15..25>` | Auto (`18` @ 1080p, `24` @ 1440p) | Per-monitor target bitrate in Mbps |
| `--fps <N>` | `60` | Target active-media capture/encode frame rate |
| `--hostname <NAME>` | `WIN11-QUADDESK` | Display name broadcast on UDP `9940` |
| `--audio-frame-ms <10\|20>` | `10` | Opus audio packet frame duration in ms |
| `--monitor <ID>` | All active monitors | Restrict streaming to a single monitor (e.g., `--monitor 0`) |
| `--no-audio` | `false` | Disable WASAPI loopback audio (video-only mode) |
| `--pin <6-DIGITS>` | Random | Set a fixed 6-digit pairing PIN |
| `--open-lan` | `false` | Disable PIN pairing on trusted private LANs |

### Diagnostic, Virtual Display & Update Subcommands

| Command | Purpose | Example |
| :--- | :--- | :--- |
| `generate-mttvdd` | Generate `vdd_settings.xml` for 1–4 virtual monitors (1080p/1440p, SDR/HDR, optional `--gpu`) | `quad-desk-host.exe generate-mttvdd --monitors 4 --width 2560 --height 1440 --refresh-hz 60 --output C:\VirtualDisplayDriver\vdd_settings.xml` |
| `topology` | List active `IDXGIOutput` monitors and virtual screen bounding rectangles (`--json` for machine-readable output) | `quad-desk-host.exe topology --json` |
| `watch` | Live-monitor Windows `WM_DISPLAYCHANGE` display hot-plug events | `quad-desk-host.exe watch` |
| `capture` | Benchmark zero-copy DXGI Desktop Duplication threads (`--fps`, `--monitor`, `--keepalive-ms`) | `quad-desk-host.exe capture --fps 60` |
| `encode` | Benchmark end-to-end DXGI → NV12 → ASIC encode + optional WASAPI Opus (`--codec`, `--bitrate-mbps`, `--fps`, `--monitor`, `--with-audio`) | `quad-desk-host.exe encode --codec hevc --bitrate-mbps 20 --fps 60` |
| `audio` | Benchmark WASAPI Loopback → Opus capture with QPC sync telemetry (`--frame-ms`, `--bitrate-kbps`) | `quad-desk-host.exe audio --frame-ms 10 --bitrate-kbps 128` |
| `update` | Self-update Windows host from GitHub Releases (`--repo`, `--channel`, `--token`, `--check-only`, `--force`) | `quad-desk-host.exe update --repo owner/quaddesk --channel stable` |
| `update-quest` | Sideload Quest 3 APK updates via ADB (`--repo`, `--channel`, `--token`, `--serial`, `--check-only`, `--force`, `--sync-device-config`) | `quad-desk-host.exe update-quest --repo owner/quaddesk --channel stable --sync-device-config` |

---

## 7. Performance & Quality Best Practices

- **HEVC vs. AV1:** Use **`--codec hevc`** (default) for maximum compatibility and lowest encode latency across NVIDIA/AMD/Intel GPUs. Switch to **`--codec av1`** if you have an NVIDIA RTX 40-series, AMD RX 7000+, or Intel Arc GPU and want cleaner compression at lower bitrates.
- **Resolution & Text Clarity:** For coding and reading docs on Meta Quest 3, **2560×1440 @ 60 Hz** with Windows display scaling at **125%–150%** provides razor-sharp text. If streaming 4 simultaneous active monitors on Wi-Fi 5/6, **1920×1080 @ 60 Hz** reduces bandwidth pressure.
- **Power & Thermal Efficiency:** Keep static reference monitors (docs, chat, Slack) untouched when watching video on another monitor—QuadDesk's `DirtyRectThrottle` drops idle screens to `0%` encoder load automatically.
- **Audio Sync for YouTube / Movies:** Keep `--audio-frame-ms 10` (default) for tightest `±25 ms` lipsync; switch to `--audio-frame-ms 20` on noisy Wi-Fi networks for extra packet-loss resilience.
