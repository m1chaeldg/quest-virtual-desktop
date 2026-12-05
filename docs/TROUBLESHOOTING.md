# QuadDesk Troubleshooting & FAQ

Quick solutions for common networking, Windows virtual display, Meta Quest 3 sideloading, audio sync, and build issues.

---

## Networking & Discovery Issues

### Quest 3 or Android cannot discover my Windows 11 Host
1. **Check Windows Network Profile:** Go to **Windows Settings → Network & internet** and verify your Ethernet/Wi-Fi connection is set to **Private network** (not *Public network*). The default firewall rules apply to the `Private` profile.
2. **Verify Windows Firewall Rules:** Open PowerShell as Administrator and check that inbound rules exist for **UDP `9940`**, **TCP `9941`**, and **UDP `9942`**:
   ```powershell
   Get-NetFirewallRule -DisplayName "QuadDesk*" | Format-Table DisplayName, Enabled, Action, Profile
   ```
3. **Check Same Subnet / Client Isolation:** Confirm your PC and Quest/Android are on the same router subnet (e.g., `192.168.1.x`) and **AP / Client Isolation** or Guest Wi-Fi is **disabled**.
4. **Try Manual IPv4 Connect:** Run `ipconfig` on Windows to get your IPv4 address and enter it directly in the Android Companion **Hosts** tab.
5. **Bypass Wi-Fi via USB-C:** Run `.\scripts\start-usbc-tunnel.ps1` on Windows and connect to `127.0.0.1:9941`.

### Pairing PIN rejected or Locked Out
- Make sure you are entering the **current 6-digit PIN** printed in the running `quad-desk-host.exe serve` console (a fresh random PIN is generated on every restart unless `--pin <6-digits>` is passed).
- If you hit too many failed attempts (`LockedOut`), restart `quad-desk-host.exe serve` to reset the lockout window.

---

## Windows 11 Host & Virtual Displays (MttVDD)

### Virtual monitors do not appear in `quad-desk-host.exe topology`
1. Confirm **Virtual Display Driver (MttVDD)** is installed and listed under **Device Manager → Display adapters**.
2. Verify `vdd_settings.xml` exists at `C:\VirtualDisplayDriver\vdd_settings.xml`:
   ```powershell
   .\quad-desk-host.exe generate-mttvdd --monitors 3 --width 2560 --height 1440 --refresh-hz 60 --output C:\VirtualDisplayDriver\vdd_settings.xml
   ```
3. Toggle the MttVDD adapter in **Device Manager** (*Disable device → Enable device*) or reboot Windows so MttVDD reloads `vdd_settings.xml`.
4. Open **Windows Settings → System → Display** and make sure the virtual monitors are set to **Extend desktop to this display** (not Disconnected).
5. On laptops with hybrid graphics (iGPU + dGPU), regenerate `vdd_settings.xml` with `--gpu "<Exact GPU Name>"` matching the GPU shown in Task Manager.

### Screen freezes on UAC prompts, `Win+L` lock screen, or resolution change
- Windows blocks DXGI Desktop Duplication on secure desktops (UAC / lock screen) with `DXGI_ERROR_ACCESS_LOST`.
- QuadDesk's `AccessLostRecoveryPolicy` automatically retries (`25 ms → 100 ms → full D3D11 rebuild`) and emits an immediate IDR keyframe once you dismiss the UAC prompt or unlock Windows. Check `dxgi_recoveries` in the host log.
- If a monitor ever stays frozen after a manual display change, tap **Request IDR** in the Android Companion app or restart `serve`.

### High latency, stuttering, or blurry text
- **Wire the PC to Ethernet:** Streaming 3–4 monitors over PC Wi-Fi → Router → Quest Wi-Fi doubles wireless airtime contention. Always connect the Windows PC via Gigabit Ethernet when possible.
- **Use 5 GHz / 6 GHz Wi-Fi:** Avoid 2.4 GHz Wi-Fi entirely.
- **Tune Bitrate or Codec:**
  - Try lowering per-monitor bitrate: `--bitrate-mbps 15`
  - Try switching codec: `--codec hevc` (fastest encode across most GPUs) vs `--codec av1` (RTX 40 / RX 7000 / Intel Arc).
  - Try 1080p virtual monitors (`--width 1920 --height 1080`) if streaming 4 active 60 FPS monitors simultaneously.
- **Test with Single Monitor:** Isolate Wi-Fi vs multi-monitor load using:
  ```powershell
  .\quad-desk-host.exe serve --monitor 0 --codec hevc --fps 60 --no-audio
  ```

---

## Audio & Lipsync Issues

### No sound on Quest 3 / Android
- Confirm you did **not** start the host with `--no-audio`.
- QuadDesk captures the **default Windows playback device** via WASAPI Loopback. Ensure your browser/YouTube/media player is outputting to Windows' default playback device and Windows volume is not muted.
- Verify audio capture standalone on Windows:
  ```powershell
  .\quad-desk-host.exe audio --frame-ms 10 --bitrate-kbps 128
  ```

### Audio crackling or A/V lipsync drift
- Check `adb logcat -s QuadDeskQuest` for `av_drift_ms` and `audio_underruns`.
- On congested Wi-Fi, increase Opus frame size from `10 ms` to `20 ms`:
  ```powershell
  .\quad-desk-host.exe serve --codec hevc --fps 60 --audio-frame-ms 20
  ```
- Switching to **USB-C Wired Tunnel Mode** eliminates Wi-Fi jitter completely.

---

## Meta Quest 3 Sideloading & Runtime Issues

### `adb devices` shows nothing or `unauthorized`
- Confirm **Developer Mode** is turned ON in the Meta Horizon mobile app and reboot the headset.
- Use a **USB-C data cable** (many charging-only cables lack data wires).
- Put the headset on and accept the **"Allow USB debugging?"** prompt.
- Restart ADB server on PC:
  ```powershell
  adb kill-server
  adb start-server
  adb devices
  ```

### `INSTALL_FAILED_UPDATE_INCOMPATIBLE` during `adb install -r`
You are switching between a debug-signed APK (`-debug.apk`) and a release-signed APK (`.apk`). Uninstall the existing package first:
```powershell
adb uninstall com.quaddesk.quest
adb install QuadDesk-Quest3-arm64-<version>.apk
```

### Passthrough is black or app exits immediately on Quest 3
- Verify your headset is a **Meta Quest 3, Quest 3S, or Quest Pro** running up-to-date Horizon OS.
- When launching QuadDesk for the first time, grant the **Spatial Data / Scene** permission (`com.oculus.permission.USE_SCENE`). If previously denied, re-enable it under **Quest Settings → Apps → Permissions → Spatial Data → QuadDesk**.
- Check `adb logcat -s QuadDeskQuest` for OpenXR loader errors. If you built from source without `-StaticLoader` / `--static`, make sure `libopenxr_loader.so` was placed in `quad-desk/android/app/src/main/jniLibs/arm64-v8a/`.

---

## Developer Build Issues

### `cargo-ndk` cannot find Android NDK
Set `ANDROID_NDK_HOME` (and `ANDROID_NDK_ROOT`) explicitly to your installed NDK folder (e.g., `C:\Users\<You>\AppData\Local\Android\Sdk\ndk\27.2.12479018` or `$ANDROID_HOME/ndk/<version>`).

### Gradle fails with Java version mismatch
The two Gradle projects use different JDK baselines:
- **`quad-desk/android` (Quest 3 APK):** Use **JDK 17** with Gradle 8.11.1.
- **Root `app/` (Android Companion APK):** Use **JDK 21** with `./gradlew`.

### Missing `debug.keystore` when building Android Companion debug APK
Decode the included base64 keystore from the repository root:
```bash
base64 --decode debug.keystore.base64 > debug.keystore
```

### Linux build fails compiling `openxr-static` or `opus`
Install the required native build packages:
```bash
sudo apt-get install -y cmake ninja-build pkg-config autoconf automake libtool
```

---

## Frequently Asked Questions (FAQ)

**Q: Does QuadDesk work without a physical monitor plugged into my Windows PC?**
Yes! Install **MttVDD** (`Virtual Display Driver`) and generate `vdd_settings.xml` for 1–4 virtual monitors. Windows will render full hardware-accelerated virtual displays headless.

**Q: Can I use my real physical keyboard and mouse connected to my Windows PC?**
Yes—this is the lowest-latency workflow. Quest 3 Layer 0 full-color passthrough lets you see your real desk, keyboard, and mouse clearly while floating 3–4 virtual monitors above your desk. You can also pair a Bluetooth keyboard directly to Quest 3 if you are away from your desk.

**Q: Does QuadDesk require an internet connection or cloud account?**
No. All discovery, pairing, video/audio streaming, input, and clipboard sync stay 100% on your local LAN (or USB-C cable). Internet access is only used if you explicitly check for updates from GitHub Releases.

**Q: How do I switch between flat and curved monitors on Meta Quest 3?**
Point your Touch controller at any virtual monitor (or hold Grip on it) and press the **A** button.
