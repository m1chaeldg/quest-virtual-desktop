# QuadDesk

**Zero-copy multi-monitor mixed-reality desktop streamer for Windows 11, Meta Quest 3 / 3S / Pro, and Android.**

QuadDesk streams **3 to 4 virtual Windows 11 displays** (1080p or 1440p @ 60 FPS) directly into a full-color mixed-reality workspace on **Meta Quest 3** (native Rust OpenXR client with zero Unity/Unreal overhead) and **Android** devices (Jetpack Compose companion client). Every video frame stays in GPU VRAM on the host and decodes directly into hardware surfaces on the headset for ultra-low latency, crisp text, and minimal CPU usage.

---

## Documentation Index

| Document | Audience | What It Covers |
| :--- | :--- | :--- |
| **[Installation Guide](docs/INSTALL.md)** | Users | Step-by-step installation for **Windows 11**, **Meta Quest 3**, and **Android** (pre-built releases, MttVDD, ADB sideloading, checksums, and auto-updates). |
| **[User Guide](docs/USER_GUIDE.md)** | Users | Connecting via Wi-Fi or USB-C, 6-digit PIN pairing, Quest 3 controller & keyboard controls, Android companion walkthrough, and Windows CLI reference. |
| **[Developer & Build Guide](docs/DEVELOPER_GUIDE.md)** | Developers | Toolchains, building all 3 targets from source, running unit tests, debugging (`adb logcat` / `RUST_LOG`), CI/CD, and release signing. |
| **[Architecture & Wire Protocol](docs/ARCHITECTURE_AND_PROTOCOL.md)** | Developers | Zero-copy VRAM/MediaCodec pipeline, OpenXR compositor layer stack, and binary wire specification for ports `9940–9942`. |
| **[Troubleshooting & FAQ](docs/TROUBLESHOOTING.md)** | Users & Devs | Fixes for LAN discovery, firewall, MttVDD virtual monitors, ADB sideloading, audio sync, video latency, and build errors. |
| **[Rust Workspace Notes](quad-desk/README.md)** | Developers | Crate-level engineering milestones and Cargo workspace layout inside `quad-desk/`. |

---

## Key Features

### Multi-Monitor Zero-Copy Video Pipeline
- **3–4 Virtual Displays (MttVDD):** Generates `vdd_settings.xml` for up to 4 virtual monitors (1080p or 1440p @ 60 Hz, SDR 8-bit or HDR 10-bit) and tracks live `WM_DISPLAYCHANGE` hot-plug topology.
- **Zero-Copy Host Capture & Encode:** Dedicated per-monitor `IDXGIOutputDuplication` threads keep frames in VRAM (`ID3D11Texture2D`), convert `BGRA8 → NV12` on GPU (`ID3D11VideoProcessor`), and encode using fixed-function hardware ASICs (**NVENC**, **AMD AMF**, or **Intel QuickSync**) with **HEVC (H.265)** or **AV1** at 15–25 Mbps (0 B-frames, Intra-Refresh, IDR-on-demand).
- **Zero-Copy Quest 3 Hardware Decode:** Decodes directly via Android NDK `AMediaCodec` into `XR_KHR_android_surface_swapchain` (`ANativeWindow`) with zero Adreno GPU shader copies.
- **Dirty-Rect Power Saving & Auto-Recovery:** Automatically skips encoding on static screens (`0%` ASIC load on idle monitors) and recovers seamlessly from `DXGI_ERROR_ACCESS_LOST` (UAC prompts, `Win+L`, resolution changes).

### Mixed-Reality Spatial Workspace (Meta Quest 3)
- **Native Rust OpenXR Client (`arm64-v8a`):** Zero game-engine overhead with full-room color passthrough (`XR_FB_passthrough` Layer 0) so you can see your physical keyboard, mouse, and desk.
- **Ergonomic Multi-Monitor Arc:** Automatically arranges 1–4 monitors in a curved arc (`1.2m × 0.675m` at `1.3m` radius) with per-monitor **Flat Quad** (`XrCompositionLayerQuad`) ↔ **Curved Cylinder** (`XrCompositionLayerCylinderKHR`) toggle via the **A** button.
- **6-DoF Manipulation & Remote Input:** Point-and-click raycasting into Windows `SendInput`, **Grip** to grab/reposition displays in 3D space, **Grip + Thumbstick** to resize while preserving aspect ratio, and Bluetooth/USB keyboard forwarding.

### Synchronized Low-Latency Audio
- **WASAPI Loopback + Opus 128 kbps:** Captures Windows system playback audio at 48 kHz stereo (10 ms or 20 ms frames) stamped with the shared Windows `QueryPerformanceCounter` (QPC) microsecond clock.
- **AAudio / Oboe Playback + ±25 ms A/V Lipsync:** Dedicated low-latency audio thread with a 20–40 ms jitter buffer, Opus Packet Loss Concealment (PLC), and smooth drift correction (`1.0 ± 0.8%`).

### Security, Connectivity & Companion App
- **6-Digit PIN & HMAC-SHA256 Pairing:** Challenge-response pairing on TCP `9941` with persisted 32-byte pairing tokens (optional `--pin` or `--open-lan` for trusted lab setups).
- **Auto-Discovery & USB-C Wired Tunnel:** Instant LAN discovery over UDP `9940` (`QUAD_DESK_HELLO` / `_quaddesk._udp.local.`), manual IPv4 connection, or **USB-C ADB reverse tunnel** (`127.0.0.1:9941`) to bypass congested Wi-Fi.
- **Bidirectional Clipboard Sync:** Syncs UTF-8 clipboard text (up to 64 KB) between Windows 11 and Android/Quest over TCP `9941`.
- **Android Companion App (Jetpack Compose):** Includes **Hosts** (LAN scanner, USB-C connect, PIN pairing), **Spatial Desk** (touch/keyboard input, arc presets, clipboard, IDR trigger), **Hardware Diagnostics** (codec & XR capability inspector), **Protocol Spec** viewer, and **Auto-Update** channel manager.
- **Multi-Channel Auto-Updates:** Supports `stable`, `prerelease`, and `draft` GitHub Release channels with SHA-256 verification across Windows, Quest 3, and Android.

---

## System Architecture

```text
+--------------------------------------------------+
|             Windows 11 Host (x64)                |
|  quad-desk-host.exe (Rust + Win32/DXGI/WASAPI)   |
|                                                  |
|  MttVDD Virtual Monitors (1–4 displays)          |
|    -> DXGI Desktop Duplication (VRAM Texture)    |
|    -> D3D11 NV12 + Hardware ASIC (HEVC / AV1)    |
|    -> WASAPI Loopback -> Opus 128 kbps (QPC)     |
|    <- Win32 SendInput + Bidirectional Clipboard  |
+-------------------------+------------------------+
                          |
       LAN (Wi-Fi 6/6E + PC Ethernet) or USB-C Tunnel
        • UDP 9940 : Discovery Beacon (QUAD_DESK_HELLO)
        • TCP 9941 : PIN Auth, Handshake, Input, Clipboard
        • UDP 9942 : MTU-safe (<=1200B) Video + Opus Audio
                          |
         +----------------+----------------+
         v                                 v
+--------------------------+   +---------------------------+
| Meta Quest 3 / 3S / Pro  |   |   Android Companion App   |
|  com.quaddesk.quest      |   | com.aistudio.quaddesk...  |
|  Native Rust OpenXR APK  |   |  Kotlin + Jetpack Compose |
|  • XR_FB_passthrough     |   |  • Hosts & LAN Scanner    |
|  • AMediaCodec Zero-Copy |   |  • Spatial Desk & Input   |
|  • Oboe/AAudio Opus Sync |   |  • Hardware Diagnostics   |
|  • 6-DoF Touch Controls  |   |  • Protocol & Auto-Update |
+--------------------------+   +---------------------------+
```

---

## Requirements at a Glance

### For End Users

| Platform | Minimum Requirements | Recommended |
| :--- | :--- | :--- |
| **Windows 11 Host** | Windows 11 (64-bit x64), GPU with hardware HEVC or AV1 encoder (NVIDIA GTX 10-series+, AMD RX 5000+, Intel Arc / 11th-gen+), [MttVDD](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases) for virtual monitors | Windows 11 23H2+, Gigabit **Ethernet** to router, NVIDIA RTX 30/40 series (NVENC HEVC/AV1), 16 GB+ RAM |
| **Meta Quest** | Meta Quest 3, Quest 3S, or Quest Pro (`arm64-v8a`, Horizon OS / Android 10+ API 29+), Developer Mode enabled for sideloading | Meta Quest 3 on dedicated **5 GHz Wi-Fi 6 / 6 GHz Wi-Fi 6E** (or USB-C cable with `adb`) |
| **Android Device** | Android 7.0+ (API 24+) with hardware HEVC (`video/hevc`) or AV1 (`video/av01`) decoder | Android 12+ tablet or phone on 5 GHz / 6 GHz Wi-Fi |
| **Network** | Local LAN with inbound ports **UDP 9940**, **TCP 9941**, **UDP 9942** allowed on Windows Private firewall | PC wired via Ethernet + headset on same 5 GHz / 6 GHz subnet (no AP client isolation) |

### For Developers Building From Source

| Component | Required Toolchain |
| :--- | :--- |
| **Windows 11 Host (`quad-desk-host`)** | Rust stable (`x86_64-pc-windows-msvc`), Visual Studio Build Tools (C++ workload), Windows 11 SDK |
| **Meta Quest 3 APK (`quad-desk/android`)** | Rust stable + `aarch64-linux-android` target, `cargo-ndk`, Android SDK & NDK, **JDK 17**, Gradle 8.11.1, CMake & Ninja (+ Autotools on Linux) |
| **Android Companion APK (`app/`)** | **JDK 21**, Android SDK (compileSdk 36), Gradle Wrapper (`./gradlew`) |

---

## Quick Start (Pre-Built Releases)

1. **Download the latest release** from the repository's **GitHub Releases** page:
   - `QuadDesk-Host-Windows-x64-<version>.zip` (Windows 11 PC)
   - `QuadDesk-Quest3-arm64-<version>.apk` (Meta Quest 3 / 3S / Pro)
   - `QuadDesk-Android-<version>.apk` (Android phone/tablet)
2. **Prepare Windows 11:**
   - Install [Virtual Display Driver (MttVDD)](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases).
   - Extract the Windows host ZIP and open **PowerShell as Administrator** in the extracted folder:
     ```powershell
     .\scripts\setup-windows11-host.ps1 -Monitors 3 -Width 2560 -Height 1440
     .\quad-desk-host.exe serve --codec hevc --fps 60
     ```
   - Note the **6-digit Pairing PIN** displayed in the console.
3. **Install on Meta Quest 3:**
   - Connect Quest 3 via USB-C (with Developer Mode + USB Debugging enabled) and run:
     ```powershell
     adb install -r QuadDesk-Quest3-arm64-<version>.apk
     ```
   - Launch **QuadDesk** from **Library → Unknown Sources**.
4. **Install on Android (optional):**
   - Copy `QuadDesk-Android-<version>.apk` to your phone/tablet and tap to install (or run `adb install -r QuadDesk-Android-<version>.apk`).
   - Open **QuadDesk**, tap your discovered Windows PC under **Hosts**, and enter the **6-digit Pairing PIN**.

For full step-by-step instructions (including Driver setup, Firewall rules, Quest Developer Mode, and USB-C streaming), see **[docs/INSTALL.md](docs/INSTALL.md)**.

---

## Repository Structure

```text
.
├── app/                          # Android Jetpack Compose Companion App (Kotlin, minSdk 24)
│   ├── build.gradle.kts
│   └── src/main/java/com/example/quaddesk/
│       ├── data/                 # DataStore preferences & saved layouts
│       ├── media/                # ZeroCopyVideoDecoder, LowLatencyAudioEngine, DeviceCapabilitiesInspector
│       ├── network/              # HostDiscoveryClient (UDP 9940), QuadDeskSessionClient (TCP 9941 / UDP 9942)
│       ├── protocol/             # Kotlin wire-protocol bindings matching Rust crates/protocol
│       ├── ui/                   # QuadDeskApp, QuadDeskViewModel, 5 Material 3 screens
│       └── update/               # GitHub Releases multi-channel updater
├── quad-desk/                    # Rust Multi-Platform Workspace
│   ├── Cargo.toml
│   ├── crates/
│   │   ├── protocol/             # Shared wire protocol (discovery, control, media, HMAC-SHA256 auth)
│   │   ├── host-windows/         # Windows 11 daemon (MttVDD, DXGI, NVENC/AMF/QSV, WASAPI Opus, SendInput)
│   │   └── client-quest/         # Native Meta Quest 3 OpenXR cdylib (Vulkan2, Passthrough, AMediaCodec, Oboe)
│   ├── android/                  # Gradle wrapper & NativeActivity packaging for Quest 3 APK
│   └── scripts/                  # PowerShell setup, USB-C tunnel, and host/Quest update scripts
├── docs/                         # User, Installation, Developer, Architecture, and Troubleshooting guides
├── .github/workflows/
│   └── build-and-release.yml     # Automated CI/CD builds & GitHub Releases for all 3 targets
├── version.json                  # Nerdbank.GitVersioning (NBGV) unified semantic versioning
└── settings.gradle.kts           # Root Android Companion Gradle project
```

---

## License

Dual-licensed under **MIT** or **Apache-2.0** (see `quad-desk/Cargo.toml`).
