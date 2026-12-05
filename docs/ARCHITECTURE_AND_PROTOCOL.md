# QuadDesk Architecture & Wire Protocol Specification

Technical reference for the zero-copy video/audio pipelines, OpenXR compositor layer architecture, and cross-platform network wire protocol shared across Windows 11, Meta Quest 3, and Android.

---

## 1. Zero-Copy End-to-End Video Pipeline

QuadDesk eliminates CPU frame copies and redundant GPU blit passes on both host and client:

```text
[Windows 11 Host — GPU VRAM]
  MttVDD Virtual Display (IDXGIOutput)
       │
       ▼
  IDXGIOutputDuplication (Zero-Copy ID3D11Texture2D in VRAM)
       │  • DirtyRectThrottle skips static monitors (0% encode load)
       │  • Clones cached VRAM texture on instant IDR keyframe request
       │  • Auto-recovers from DXGI_ERROR_ACCESS_LOST (UAC / Win+L)
       ▼
  ID3D11VideoProcessor (GPU BGRA8 -> NV12 color conversion)
       │
       ▼
  Hardware ASIC Encoder (NVENC / AMD AMF / Intel QuickSync)
       │  • HEVC (H.265) or AV1, 15–25 Mbps, Ultra-Low Latency, 0 B-frames, Intra-Refresh
       ▼
  MTU-Safe Fragmenter (<= 1200B payload + 20B MediaPacketHeader -> UDP :9942)
       │
       │  ~~~~~~~~~~ 5 GHz / 6 GHz LAN or USB-C Tunnel ~~~~~~~~~~
       ▼
[Meta Quest 3 Client — Snapdragon XR2 Gen 2]
  UDP :9942 Demux Thread -> FrameReassembler (per monitor_id)
       │  • Signals RequestKeyframe(monitor_id) over TCP :9941 on packet loss
       ▼
  Android NDK AMediaCodec (video/hevc or video/av01, low-latency realtime priority)
       │  • Output configured directly to ANativeWindow from ANativeWindow_fromSurface()
       ▼
  AMediaCodec_releaseOutputBuffer(codec, idx, true)
       │  • Renders directly into XR_KHR_android_surface_swapchain (0 GPU copies)
       ▼
  OpenXR Compositor Layer (XrCompositionLayerQuad / XrCompositionLayerCylinderKHR)
```

---

## 2. Meta Quest 3 OpenXR Compositor Stack

`quad-desk-client-quest` is built as a native Rust Android `cdylib` (`openxr 0.22+`, `ash`, `ndk`, `android-activity`) with no Unity or Unreal runtime.

### Negotiated OpenXR Extensions
- **Required:**
  - `XR_KHR_android_create_instance`
  - `XR_KHR_vulkan_enable2` *(with `XR_KHR_opengl_es_enable` fallback)*
  - `XR_FB_passthrough`
  - `XR_KHR_android_surface_swapchain`
- **Optional (auto-enabled when supported by runtime):**
  - `XR_KHR_composition_layer_cylinder` (curved wraparound monitors)
  - `XR_EXT_hand_tracking`

### Layer Submission Order (Painter's Algorithm — Back to Front)
Each `xrWaitFrame → xrBeginFrame → xrEndFrame` cycle submits:

| Layer Index | OpenXR Layer Type | Purpose |
| :--- | :--- | :--- |
| **Layer 0** | `XrCompositionLayerPassthroughFB` | Full-room color passthrough (`XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB`) showing your physical desk, keyboard, and mouse. |
| **Layers 1..N** | `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR` | One dedicated zero-copy swapchain per active `monitor_id` (clamped to `max_layer_count - 1` to guarantee Layer 0 passthrough). |
| **Layer N+1** *(optional)* | `XrCompositionLayerProjection` | Ultra-lightweight 2-triangle laser pointer ray & grab handle overlay (omitted completely when idle). |

---

## 3. Low-Latency Audio & A/V Lipsync Architecture

- **Host Capture (`WASAPI Loopback`):** Captures default Windows playback audio at **48 kHz stereo** via `IAudioClient` (`AUDCLNT_STREAMFLAGS_LOOPBACK`).
- **Opus Encoding:** Encodes **10 ms** (default) or **20 ms** frames at **128 kbps** (`OPUS_APPLICATION_AUDIO`), stamping every packet with the shared Windows `QueryPerformanceCounter` (QPC) microsecond clock (`timestamp_us`) used by video frames.
- **Quest Playback (`oboe` / `AAudio`):** Runs a dedicated non-blocking real-time callback thread in `PerformanceMode::LowLatency` + `SharingMode::Exclusive` (48 kHz stereo `f32`).
- **Jitter Buffer & Clock Sync:**
  - Maintains a **20–40 ms** jitter buffer (`target = 30 ms`).
  - Synthesizes **Opus Packet Loss Concealment (PLC)** on transient Wi-Fi drops.
  - Compares audio playout timestamps against the lock-free `AvClockAnchor` updated by rendered video frames; smoothly drift-corrects playback rate (`1.0 ± 0.8%`) whenever A/V drift exceeds **±25 ms**.

---

## 4. Network Ports Overview

| Port | Transport | Direction | Purpose |
| :--- | :--- | :--- | :--- |
| **`9940`** | UDP | Bidirectional (LAN Broadcast / Unicast) | Discovery Beacon (`QUAD_DESK_HELLO`), Probe (`QUAD_DESK_PROBE`), mDNS `_quaddesk._udp.local.` |
| **`9941`** | TCP (`TCP_NODELAY`) | Bidirectional | Pairing (`HMAC-SHA256`), Codec/Monitor Handshake, Pointer/Keyboard Input, Keyframe Requests, Layout Sync, Clipboard Sync, RTT Ping/Pong |
| **`9942`** | UDP | Host → Client | Fragmented HEVC/AV1 Video NALs & Opus Audio Packets (20-byte `MediaPacketHeader`) |

---

## 5. Wire Protocol Specification

### 5.1 Discovery Protocol (UDP Port `9940`)
UTF-8 pipe-delimited messages for zero-dependency cross-language parsing:

- **Client Probe:**
  ```text
  QUAD_DESK_PROBE
  ```
- **Host Beacon:**
  ```text
  QUAD_DESK_HELLO|<hostname>|<control_port>|<media_port>|<monitor_count>|<codecs>[|<host_ip>]
  ```
  *Example:* `QUAD_DESK_HELLO|WIN11-QUADDESK|9941|9942|3|HEVC,AV1|192.168.1.42`
- **mDNS Service Type:** `_quaddesk._udp.local.`

---

### 5.2 Control & Input Channel (TCP Port `9941`)
All control frames use compact little-endian length-prefixed binary framing (`PROTOCOL_VERSION = 1`, `MAX_CONTROL_FRAME_BYTES = 96 KB`):

```text
+-------------------+------------+----------------------+
| body_len (u32 LE) | opcode(u8) | payload (body_len-1) |
+-------------------+------------+----------------------+
```

| Opcode | Name | Direction | Summary |
| :--- | :--- | :--- | :--- |
| `0x01` | `HandshakeRequest` | Client → Host | Requests `preferred_codec` (`HEVC`/`AV1`), `client_udp_port`, `max_monitors`, `audio_opus_enabled` |
| `0x02` | `HandshakeResponse` | Host → Client | Returns `negotiated_codec`, `audio_sample_rate_hz`, monitor descriptors `(monitor_id, width, height, refresh_hz, virtual_x, virtual_y, is_primary)`, and initial ergonomic arc `SpatialQuadLayout` |
| `0x03` | `PairChallenge` | Host → Client | Sends 16-byte random `nonce` and pairing requirement status |
| `0x04` | `PairAuth` | Client → Host | Sends 32-byte `HMAC-SHA256` proof derived from `QUADDESK-PIN:<6-digit-pin>` or persisted 32-byte pairing token |
| `0x05` | `PairResult` | Host → Client | Returns `PairStatus` (`0 = Ok`, `1 = InvalidPin`, `2 = InvalidToken`, `3 = LockedOut`) + persisted 32-byte token on first success |
| `0x10` | `PointerEvent` | Client → Host | `(monitor_id, u [0..1], v [0..1], buttons_mask, scroll_delta_y)` mapped to Win32 `SendInput` (`MOUSEEVENTF_ABSOLUTE \| MOUSEEVENTF_VIRTUALDESK`) |
| `0x11` | `KeyEvent` | Client → Host | Virtual keycodes (`wVk`) for shortcuts/control keys and layout-independent `KEYEVENTF_UNICODE` for text |
| `0x12` | `RequestKeyframe` | Client → Host | Requests immediate IDR keyframe for `monitor_id` (on connect or UDP packet loss) |
| `0x13` | `LayoutUpdate` | Client → Host | Syncs updated spatial pose (`distance_m`, `yaw_deg`, `width_m`, `height_m`, `curved_cylinder`) |
| `0x14` | `ClipboardUpdate` | Bidirectional | UTF-8 clipboard text sync (up to `64 KB`) |
| `0x20` | `Ping` | Client → Host | QPC RTT / keepalive probe |
| `0x21` | `Pong` | Host → Client | QPC RTT / keepalive reply |

---

### 5.3 Media Streaming Framing (UDP Port `9942`)
Every UDP datagram begins with an exact **20-byte packed little-endian header** (`MediaPacketHeader`), followed by `<= 1200` bytes of payload (`<= 1220` bytes total to stay well below standard 1500-byte Ethernet/Wi-Fi MTU without IP fragmentation):

| Byte Offset | Size | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0` | 1 B | `stream_type` | `u8` | `0` = Video (HEVC/AV1 NAL), `1` = Audio (Opus) |
| `1` | 1 B | `monitor_id` | `u8` | `0..5` for virtual monitors, `255` for audio |
| `2` | 1 B | `flags` | `u8` | Bit 0 (`0x01`): IDR keyframe; Bit 1 (`0x02`): End-of-frame |
| `3` | 1 B | `reserved` | `u8` | Reserved (`0`) |
| `4..7` | 4 B | `frame_id` | `u32 LE` | Monotonic frame sequence counter |
| `8..9` | 2 B | `chunk_idx` | `u16 LE` | 0-based fragment index within frame |
| `10..11` | 2 B | `chunk_total` | `u16 LE` | Total fragments in frame |
| `12..19` | 8 B | `timestamp_us` | `u64 LE` | Host QPC microsecond timestamp for A/V lipsync |
| `20..` | `<= 1200 B` | `payload` | `[u8]` | Encoded NAL fragment or Opus frame |
