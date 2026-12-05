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




