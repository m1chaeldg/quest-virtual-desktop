# QuadDesk Step-by-Step Installation Guide

This guide walks you through installing QuadDesk on **Windows 11 (Host)**, **Meta Quest 3 / 3S / Pro (OpenXR Client)**, and **Android (Companion App)** using pre-built GitHub Releases.

> **Want to compile from source instead?** See the [Developer & Build Guide](DEVELOPER_GUIDE.md).

---

## Table of Contents

1. [Before You Begin: Requirements Checklist](#1-before-you-begin-requirements-checklist)
2. [Download & Verify Release Files (SHA-256)](#2-download--verify-release-files-sha-256)
3. [Install on Windows 11 (Host PC)](#3-install-on-windows-11-host-pc)
4. [Install on Meta Quest 3 / 3S / Pro](#4-install-on-meta-quest-3--3s--pro)
5. [Install on Android Phones & Tablets](#5-install-on-android-phones--tablets)
6. [Keeping QuadDesk Updated (Auto-Update Channels)](#6-keeping-quaddesk-updated-auto-update-channels)

---

## 1. Before You Begin: Requirements Checklist

### Hardware & OS
- **Windows 11 PC (x64):**
  - 64-bit Windows 11.
  - Hardware video encoder GPU:
    - **NVIDIA:** GTX 10-series or newer (RTX 40-series for AV1; GTX 10/16/RTX 20/30/40 for HEVC).
    - **AMD:** RX 5000 series or newer (RX 7000+ for AV1).
    - **Intel:** 11th Gen+ iGPU or Intel Arc (Arc for AV1).
  - Up-to-date GPU drivers.
- **Meta Quest Headset:**
  - **Meta Quest 3**, **Meta Quest 3S**, or **Meta Quest Pro** (`arm64-v8a`, Horizon OS / Android 10+).
  - USB-C data cable for initial ADB sideloading (and optional wired USB-C streaming).
- **Android Device (Optional Companion):**
  - Android 7.0+ (API 24+) with hardware HEVC/AV1 video decoding.

### Network Setup (Critical for Smooth 60 FPS)
- Connect your **Windows 11 PC via Ethernet** to your router whenever possible.
- Connect your **Meta Quest 3 / Android device to a 5 GHz (Wi-Fi 6) or 6 GHz (Wi-Fi 6E)** SSID on the **same local network subnet**.
- Ensure **AP / Client Isolation** is **disabled** on your router and your Windows network profile is set to **Private** (not Public).
- Required LAN ports on Windows Firewall (inbound):
  - **UDP `9940`** — Host Discovery Beacon (`QUAD_DESK_HELLO`)
  - **TCP `9941`** — 6-Digit PIN Pairing, Control, Mouse/Keyboard Input, Clipboard
  - **UDP `9942`** — HEVC/AV1 Video & 48 kHz Opus Audio Media Stream

---

## 2. Download & Verify Release Files (SHA-256)

Go to the project's **GitHub Releases** page and download the files for your platforms:

| Target Platform | Release Asset Filename |
| :--- | :--- |
| **Windows 11 Host** | `QuadDesk-Host-Windows-x64-<version>.zip` |
| **Meta Quest 3 / 3S / Pro** | `QuadDesk-Quest3-arm64-<version>.apk` *(or `-debug.apk`)* |
| **Android Phone / Tablet** | `QuadDesk-Android-<version>.apk` *(or `-debug.apk`)* |
| **Integrity Checksums** | `SHA256SUMS.txt` |

### Optional: Verify File Integrity

**On Windows (PowerShell):**
```powershell
Get-FileHash .\QuadDesk-Host-Windows-x64-*.zip -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```
Confirm that the hash output matches the corresponding line in `SHA256SUMS.txt`.

**On Linux / macOS:**
```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
```

---

## 3. Install on Windows 11 (Host PC)

### Step 3.1: Install the Virtual Display Driver (MttVDD)
To stream **3 or 4 independent virtual monitors** (even if your PC only has 1 physical monitor or none):

1. Download the latest release of **Virtual Display Driver (MttVDD / MikeTheTech)** from:
   <https://github.com/VirtualDrivers/Virtual-Display-Driver/releases>
2. Run the MttVDD installer and verify it installs to `C:\VirtualDisplayDriver\` (default path).
3. *(Optional)* Open **Device Manager → Display adapters** to verify the Virtual Display adapter appears.

> **Note:** You can still test QuadDesk with a single physical monitor (`--monitor 0`) without installing MttVDD first.

### Step 3.2: Extract the QuadDesk Host Bundle
1. Extract `QuadDesk-Host-Windows-x64-<version>.zip` to a permanent folder, for example:
   ```text
   C:\QuadDesk\
   ```
2. Inside `C:\QuadDesk\`, you will find:
   - `quad-desk-host.exe` — The Windows 11 host daemon
   - `scripts\setup-windows11-host.ps1` — Firewall & MttVDD setup helper
   - `scripts\start-usbc-tunnel.ps1` — Wired USB-C ADB reverse tunnel helper
   - `scripts\update-host.ps1` — Windows host auto-updater
   - `scripts\update-quest.ps1` — Quest 3 ADB auto-updater
   - `VERSION.txt` & `README.md`

### Step 3.3: Configure Windows Firewall & Virtual Monitors
Open **PowerShell as Administrator** and navigate to your install folder:

```powershell
cd C:\QuadDesk
```

**Option A — Configure Firewall Rules (Recommended):**
```powershell
New-NetFirewallRule -DisplayName "QuadDesk Discovery (UDP 9940)" -Direction Inbound -Action Allow -Protocol UDP -LocalPort 9940 -Profile Private
New-NetFirewallRule -DisplayName "QuadDesk Control & Pairing (TCP 9941)" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 9941 -Profile Private
New-NetFirewallRule -DisplayName "QuadDesk Media Stream (UDP 9942)" -Direction Inbound -Action Allow -Protocol UDP -LocalPort 9942 -Profile Private
```

**Generate `vdd_settings.xml` for 3 or 4 virtual monitors:**
```powershell
# Example: 3 virtual monitors at 2560x1440 @ 60 Hz (SDR)
.\quad-desk-host.exe generate-mttvdd --monitors 3 --width 2560 --height 1440 --refresh-hz 60 --output C:\VirtualDisplayDriver\vdd_settings.xml
```
*(For 4 monitors at 1080p, change `--monitors 4 --width 1920 --height 1080`. Add `--hdr` for 10-bit HDR, or `--gpu "NVIDIA GeForce RTX 4080"` to pin to a specific GPU.)*

> **If running from a cloned Git repo with Cargo installed**, you can instead run the all-in-one helper script as Administrator:
> ```powershell
> .\quad-desk\scripts\setup-windows11-host.ps1 -Monitors 3 -Width 2560 -Height 1440
> ```

### Step 3.4: Activate Virtual Displays & Verify Topology
1. Restart the MttVDD adapter in **Device Manager → Display adapters** (right-click **Virtual Display Driver → Disable device**, wait 2 seconds, then **Enable device**), or reboot Windows.
2. Open **Windows Settings → System → Display** and confirm your virtual monitors are arranged cleanly (Extend desktop).
3. Verify QuadDesk detects all monitors:
   ```powershell
   .\quad-desk-host.exe topology
   ```

### Step 3.5: Start the Windows 11 Host Daemon
Run the host daemon from PowerShell:
```powershell
.\quad-desk-host.exe serve --codec hevc --fps 60
```
Watch the startup log for:
- Detected monitors (`monitor_id 0..N`)
- LAN discovery broadcast on UDP `9940`
- Your **6-digit Pairing PIN** (needed the first time you connect a Quest or Android device)

---

## 4. Install on Meta Quest 3 / 3S / Pro

Because QuadDesk's Quest 3 client is a native OpenXR APK distributed via GitHub Releases, you install it via **ADB sideloading** (or SideQuest).

### Step 4.1: Enable Developer Mode on Meta Quest
1. Create or join a free Meta Horizon Developer Organization at <https://developer.oculus.com/manage/organizations/create/>.
2. Open the **Meta Horizon** mobile app on your phone.
3. Go to **Menu → Devices → [Your Quest 3] → Headset Settings → Developer Mode**.
4. Toggle **Developer Mode** **ON** and reboot your headset.

### Step 4.2: Install Android Platform-Tools (`adb`) on Your PC
1. Download **Android SDK Platform-Tools** from Google:
   <https://developer.android.com/tools/releases/platform-tools>
2. Extract it (e.g., to `C:\platform-tools\`) and add `C:\platform-tools` to your system `PATH` (or run `.\adb.exe` directly from that folder).
3. Verify ADB works:
   ```powershell
   adb version
   ```

### Step 4.3: Connect Quest 3 via USB-C & Authorize Debugging
1. Plug your Quest 3 into your PC with a USB-C data cable.
2. Put on the headset and click **Allow** on the **"Allow USB debugging?"** prompt (check **"Always allow from this computer"**).
3. Verify your PC sees the headset:
   ```powershell
   adb devices
   ```
   You should see your headset's serial number followed by `device` (not `unauthorized`).

### Step 4.4: Sideload the QuadDesk Quest 3 APK
Run:
```powershell
adb install -r QuadDesk-Quest3-arm64-<version>.apk
```
Wait for `Success`.

> **Alternative (GUI):** You can also install the APK using **SideQuest** (Advanced Installer) by dragging and dropping `QuadDesk-Quest3-arm64-<version>.apk` onto the SideQuest window.

> **Signing Notice:** If you previously installed a `-debug.apk` build and switch to a release-signed `.apk` (or vice versa), uninstall the old build first:
> ```powershell
> adb uninstall com.quaddesk.quest
> adb install QuadDesk-Quest3-arm64-<version>.apk
> ```

### Step 4.5: Launch QuadDesk on Meta Quest 3
1. Put on your Meta Quest 3.
2. Open the **App Library** (grid icon on the universal menu bar).
3. Click the category filter dropdown at the top-right and select **Unknown Sources**.
4. Click **QuadDesk**.
5. When prompted, grant **Spatial Data / Scene (Passthrough)** permission so full-color desk passthrough can render behind your virtual monitors.

---

## 5. Install on Android Phones & Tablets

The Android Companion App (`com.aistudio.quaddesk.vxrkmt`) lets you discover hosts, pair via PIN, view/control your spatial desk, sync clipboards, inspect hardware codecs, and manage updates from any Android 7.0+ phone or tablet.

### Option A: Direct On-Device Installation (No PC Required)
1. On your Android device, open the **GitHub Releases** page in your browser and download `QuadDesk-Android-<version>.apk`.
2. Open your **Files / Downloads** app and tap the downloaded `.apk`.
3. If prompted with *"For your security, your phone currently isn't allowed to install unknown apps from this source"*, tap **Settings** and enable **Allow from this source** for your browser or file manager.
4. Tap **Install**, then **Open**.

### Option B: Install via ADB from PC
1. Enable **Developer Options** on Android (*Settings → About phone → tap Build number 7 times*).
2. Enable **USB Debugging** (*Settings → System → Developer options → USB debugging*).
3. Connect your Android device via USB and run:
   ```powershell
   adb install -r QuadDesk-Android-<version>.apk
   ```

---

## 6. Keeping QuadDesk Updated (Auto-Update Channels)

QuadDesk supports three GitHub Release channels across all platforms:
- **`stable`** *(default)* — Published official `v*` releases.
- **`prerelease`** — Published releases including beta/RC pre-releases.
- **`draft`** — Main-branch CI Draft Releases (requires a GitHub Personal Access Token with `contents:read`).

### Update Windows 11 Host
Using the built-in CLI command (or `scripts\update-host.ps1`):
```powershell
# Stable channel
.\quad-desk-host.exe update --repo <owner>/<repo> --channel stable

# Check only without installing
.\quad-desk-host.exe update --repo <owner>/<repo> --channel prerelease --check-only

# Draft channel (requires GitHub PAT)
$env:GITHUB_TOKEN = "ghp_your_token_here"
.\quad-desk-host.exe update --repo <owner>/<repo> --channel draft
```

### Update Meta Quest 3 (One-Command ADB Updater)
Connect your Quest 3 via USB-C (or wireless ADB) and run from Windows:
```powershell
.\quad-desk-host.exe update-quest --repo <owner>/<repo> --channel stable --sync-device-config
```
Passing `--sync-device-config` also writes `/sdcard/Android/data/com.quaddesk.quest/files/update_config.json` onto the Quest 3 so the headset automatically checks for updates on startup and writes status to `latest_update_status.json` (visible in `adb logcat -s QuadDeskQuest`).

### Update Android Companion App
1. Open **QuadDesk** on Android.
2. Tap the **Updates** icon in the top-right toolbar.
3. Enter the GitHub repository (`owner/repo`), select your channel (`Stable`, `Pre-release`, or `Draft`), and tap **Check for Updates**.
4. Tap **Android APK**, **Quest 3 APK**, or **Windows Host ZIP** to open the verified release download in your browser.

---

**Next Step:** Read the **[User Guide](USER_GUIDE.md)** to pair your devices, customize your virtual monitor arc, and master Quest 3 spatial controls.
