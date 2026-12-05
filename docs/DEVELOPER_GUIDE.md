# QuadDesk Developer & Build Guide

Everything developers need to set up toolchains, compile all three targets from source, run automated tests, debug live streams, and configure CI/CD releases.

---

## Table of Contents

1. [Prerequisites & Toolchain Matrix](#1-prerequisites--toolchain-matrix)
2. [Building the Windows 11 Host (`quad-desk-host`)](#2-building-the-windows-11-host-quad-desk-host)
3. [Building the Meta Quest 3 OpenXR APK (`quad-desk/android`)](#3-building-the-meta-quest-3-openxr-apk-quad-deskandroid)
4. [Building the Android Companion App (`app/`)](#4-building-the-android-companion-app-app)
5. [Running Automated Tests](#5-running-automated-tests)
6. [Debugging & Live Telemetry](#6-debugging--live-telemetry)
7. [CI/CD, Versioning & Release Signing](#7-cicd-versioning--release-signing)
8. [Contributing & Code Conventions](#8-contributing--code-conventions)

---

## 1. Prerequisites & Toolchain Matrix

QuadDesk is a multi-target monorepo consisting of a **Rust Cargo workspace** (`quad-desk/`), a **Quest 3 NativeActivity Gradle project** (`quad-desk/android/`), and a **root Android Jetpack Compose Gradle project** (`app/`).

| Target | Host OS | Required Tools & Versions |
| :--- | :--- | :--- |
| **Windows 11 Host** | Windows 11 (x64) | Rust stable (`rustup`), Visual Studio Build Tools (Desktop development with C++), Windows 11 SDK, Git |
| **Meta Quest 3 APK** | Windows, Linux, or macOS | Rust stable + target `aarch64-linux-android`, `cargo-ndk`, Android SDK (API 34) + Android NDK, **JDK 17**, **Gradle 8.11.1**, CMake, Ninja *(+ `pkg-config`, `autoconf`, `automake`, `libtool` on Linux for `openxr-static` / `opus`)* |
| **Android Companion APK** | Windows, Linux, or macOS | **JDK 21**, Android SDK (compileSdk 36), Gradle Wrapper (`./gradlew`) |

### One-Time Rust & NDK Setup
```bash
# Install Android ARM64 target for Meta Quest 3
rustup target add aarch64-linux-android

# Install cargo-ndk for Android cross-compilation
cargo install cargo-ndk
```

Make sure these environment variables are set for Android/Quest builds:
- `ANDROID_HOME` (or `ANDROID_SDK_ROOT`) — Path to your Android SDK
- `ANDROID_NDK_HOME` (or `ANDROID_NDK_ROOT`) — Path to your Android NDK (e.g., `$ANDROID_HOME/ndk/<version>`)

**Linux native build dependencies (Ubuntu / Debian):**
```bash
sudo apt-get update
sudo apt-get install -y cmake ninja-build pkg-config autoconf automake libtool
```

---

## 2. Building the Windows 11 Host (`quad-desk-host`)

All Rust crates live under `quad-desk/`.

```powershell
cd quad-desk

# Debug build (fast compile for iteration)
cargo build -p quad-desk-host-windows

# Release build (optimized — required for 60 FPS zero-copy streaming)
cargo build --release -p quad-desk-host-windows

# Verify binary version
.\target\release\quad-desk-host.exe --version
```

The release binary is written to:
```text
quad-desk\target\release\quad-desk-host.exe
```

### Run Directly via Cargo
```powershell
# Full Windows 11 host daemon (HEVC, 60 FPS, WASAPI Opus audio)
cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60

# Single-monitor Milestone 1 verification (Monitor 0, video-only)
cargo run --release -p quad-desk-host-windows -- serve --monitor 0 --codec hevc --fps 60 --no-audio
```

---

## 3. Building the Meta Quest 3 OpenXR APK (`quad-desk/android`)

The Meta Quest 3 client (`quad-desk-client-quest`) compiles to a native `arm64-v8a` shared library (`libquad_desk_client_quest.so`) loaded by `android.app.NativeActivity` (`applicationId = "com.quaddesk.quest"`, `minSdk = 29`, `targetSdk = 32`, `compileSdk = 34`).

### OpenXR Loader Modes: Static vs. Dynamic

| Mode | Cargo Feature | When to Use |
| :--- | :--- | :--- |
| **Static Loader *(Recommended)*** | `--no-default-features --features openxr-static` | Links OpenXR loader directly into `libquad_desk_client_quest.so`. **No external `.so` download required** (used by GitHub Actions CI). |
| **Dynamic Loader *(Default)*** | `openxr-loaded` (default) | Requires copying `libopenxr_loader.so` from the Meta OpenXR Mobile SDK into `quad-desk/android/app/src/main/jniLibs/arm64-v8a/`. |

### Option A: One-Command Build Scripts *(Recommended)*

**Windows (PowerShell):**
```powershell
cd quad-desk

# Recommended: Static OpenXR loader (zero manual SDK files)
.\android\build-quest-apk.ps1 -StaticLoader

# Or dynamic loader (requires libopenxr_loader.so in jniLibs/arm64-v8a/)
.\android\build-quest-apk.ps1
```

**Linux / macOS:**
```bash
cd quad-desk

# Recommended: Static OpenXR loader
./android/build-quest-apk.sh --static

# Or dynamic loader
./android/build-quest-apk.sh
```

### Option B: Manual Two-Step Build
1. **Cross-compile Rust native library (`arm64-v8a`):**
   ```bash
   cd quad-desk
   cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release \
     -p quad-desk-client-quest \
     --no-default-features \
     --features openxr-static
   ```
2. **Package APK with Gradle (requires JDK 17):**
   ```bash
   cd quad-desk/android
   gradle :app:assembleRelease
   ```
   *(You can also invoke the built-in Gradle task `gradle :app:buildRustQuestNative -PopenxrStatic=true` to trigger `cargo-ndk` from Gradle.)*

### Output APK & Sideload
```text
quad-desk/android/app/build/outputs/apk/release/app-release.apk
```
Sideload onto a connected Meta Quest 3:
```bash
adb install -r quad-desk/android/app/build/outputs/apk/release/app-release.apk
```

---

## 4. Building the Android Companion App (`app/`)

The root Gradle project builds the Kotlin + Jetpack Compose companion app (`applicationId = "com.aistudio.quaddesk.vxrkmt"`, `minSdk = 24`, `targetSdk = 36`, `compileSdk = 36`).

Ensure **JDK 21** is active (`JAVA_HOME`), then run from the **repository root**:

### Debug Build
```bash
# Linux / macOS
./gradlew :app:assembleDebug

# Windows PowerShell
.\gradlew :app:assembleDebug
```
Output: `app/build/outputs/apk/debug/app-debug.apk`

> **Note:** If `debug.keystore` is missing locally, decode it from the repository's `debug.keystore.base64` before building debug APKs:
> ```bash
> base64 --decode debug.keystore.base64 > debug.keystore
> ```

### Release Build (Signed)
Provide your keystore environment variables and assemble the release APK:
```bash
export KEYSTORE_PATH="/path/to/my-upload-key.jks"
export STORE_PASSWORD="your_store_password"
export KEY_PASSWORD="your_key_password"

./gradlew :app:assembleRelease -PversionName="0.1.0" -PversionCode="10000"
```
Output: `app/build/outputs/apk/release/app-release.apk`

---

## 5. Running Automated Tests

### Rust Workspace Tests (`protocol`, `host-windows`, `client-quest`)
```bash
cd quad-desk

# Wire protocol unit tests (packet framing, fragmentation, reassembly, HMAC-SHA256)
cargo test -p quad-desk-protocol

# Quest 3 client host-side unit tests (OpenXR extensions, compositor, audio jitter, raycast, updater)
cargo test -p quad-desk-client-quest

# Windows 11 host tests (run on Windows for full Win32/DXGI coverage)
cargo test -p quad-desk-host-windows
```

### Android Companion Unit & Robolectric Tests
From the repository root:
```bash
./gradlew :app:testDebugUnitTest
```

---

## 6. Debugging & Live Telemetry

### Windows 11 Host Logging
`quad-desk-host` uses `tracing` with `RUST_LOG` filtering (defaults to `info`). Every 5 seconds while running `serve`, it prints live telemetry including:
- Per-monitor throughput (`m0=60.0fps/18.2Mbps`, `m1=0.0fps/0.0Mbps`, etc.)
- `active_monitors`, `static_skipped` (dirty-rect power savings), `dxgi_recoveries`
- `audio_pps` (`~100.0`), `audio_kbps` (`~128.0`), `audio_qpc_us`
- `host_cpu_pct` (target `< 3%`)

Enable verbose debug tracing:
```powershell
$env:RUST_LOG = "debug"
.\quad-desk-host.exe serve --codec hevc --fps 60
```

### Meta Quest 3 Logcat Telemetry
Stream real-time logs from the Quest 3 OpenXR client via ADB:
```bash
adb logcat -s QuadDeskQuest
```
Look for key health metrics:
- `m0=60.0fps m1=60.0fps ...` — Per-monitor hardware decode FPS
- `audio_buf_ms=25..35` — Jitter buffer fill level (target `30 ms`)
- `av_drift_ms` — Lipsync drift relative to host QPC clock (target within `±25 ms`)
- `audio_underruns=0` — Audio glitches / buffer underruns
- Update status from `/sdcard/Android/data/com.quaddesk.quest/files/latest_update_status.json`

---

## 7. CI/CD, Versioning & Release Signing

### Unified Versioning (`version.json` + Nerdbank.GitVersioning)
All three targets share a single semantic version computed automatically by **Nerdbank.GitVersioning (NBGV)** from `/version.json`:
- Rust workspace `[workspace.package] version` is stamped with NBGV `SemVer2`.
- Android & Quest `versionName` uses `SemVer2`; `versionCode` is computed monotonically as `MAJOR * 1_000_000 + MINOR * 10_000 + VERSION_HEIGHT`.

### GitHub Actions Workflow (`.github/workflows/build-and-release.yml`)

| Trigger | Behavior |
| :--- | :--- |
| **Pull Request to `main`** | Runs unit tests and builds all 3 targets (no GitHub Release created). |
| **Push to `main`** | Runs tests, builds all 3 targets, and creates/updates a **Draft GitHub Release**. |
| **Push `v*` tag** (e.g., `v0.2.0`) | Builds all 3 targets and publishes a **Public GitHub Release**. |
| **Manual `workflow_dispatch`** | Builds all 3 targets with selectable `draft` and `prerelease` booleans. |

### Release Artifacts Published
1. `QuadDesk-Host-Windows-x64-<version>.zip` (`quad-desk-host.exe` + `scripts/*.ps1` + `README.md` + `VERSION.txt`)
2. `QuadDesk-Quest3-arm64-<version>.apk` (or `-debug.apk` if signing secrets are unset)
3. `QuadDesk-Android-<version>.apk` (or `-debug.apk` if signing secrets are unset)
4. `SHA256SUMS.txt`

### Configuring Release Signing Secrets in GitHub
In your GitHub repository, go to **Settings → Secrets and variables → Actions** and add:

| Secret Name | Required? | Description |
| :--- | :--- | :--- |
| `ANDROID_KEYSTORE_BASE64` | Optional | Base64-encoded `.jks` upload keystore file |
| `ANDROID_STORE_PASSWORD` | Optional | Keystore password |
| `ANDROID_KEY_PASSWORD` | Optional | Key password |
| `ANDROID_KEY_ALIAS` | Optional | Key alias (defaults to `upload`) |

If these secrets are omitted, CI automatically falls back to debug signing and appends `-debug.apk` to the APK filenames.

---

## 8. Contributing & Code Conventions

- **Single Wire-Protocol Source of Truth:** Any changes to opcodes, packet headers, or authentication in `quad-desk/crates/protocol` **must** stay wire-compatible with the Kotlin implementation in `app/src/main/java/com/example/quaddesk/protocol/`.
- **Zero-Copy Discipline:** Never introduce CPU readbacks (`Staging` texture copies) in the Windows capture/encode path or GPU shader copies in the Quest 3 `AMediaCodec → XrSwapchain` decode path.
- **Verify Before Opening a PR:**
  1. Run `cargo test -p quad-desk-protocol` and `cargo test -p quad-desk-client-quest`.
  2. Run `cargo test -p quad-desk-host-windows` on Windows.
  3. Run `./gradlew :app:testDebugUnitTest` and `./gradlew :app:assembleDebug`.
