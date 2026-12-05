#!/usr/bin/env bash
set -euo pipefail

# Packages QuadDesk native Rust Quest 3 client into an arm64-v8a APK.
# Usage:
#   ./build-quest-apk.sh            # Uses libopenxr_loader.so in jniLibs/arm64-v8a/
#   ./build-quest-apk.sh --static   # Links OpenXR loader statically via openxr-static

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
JNILIBS_DIR="${SCRIPT_DIR}/app/src/main/jniLibs"
ARM64_DIR="${JNILIBS_DIR}/arm64-v8a"

STATIC_LOADER=false
if [[ "${1:-}" == "--static" ]]; then
  STATIC_LOADER=true
fi

echo "==> [1/3] Building quad-desk-client-quest for arm64-v8a (release)..."
cd "${WORKSPACE_DIR}"
if [[ "${STATIC_LOADER}" == "true" ]]; then
  cargo ndk -t arm64-v8a -o "${JNILIBS_DIR}" build --release \
    -p quad-desk-client-quest --no-default-features --features openxr-static
else
  cargo ndk -t arm64-v8a -o "${JNILIBS_DIR}" build --release \
    -p quad-desk-client-quest
  if [[ ! -f "${ARM64_DIR}/libopenxr_loader.so" ]]; then
    echo "WARNING: ${ARM64_DIR}/libopenxr_loader.so not found!"
    echo "Copy libopenxr_loader.so from the Meta OpenXR Mobile SDK into ${ARM64_DIR}/"
    echo "or re-run with: ./build-quest-apk.sh --static"
  fi
fi

echo "==> [2/3] Packaging Quest 3 APK with Gradle..."
cd "${SCRIPT_DIR}"
gradle :app:assembleRelease

APK_PATH="${SCRIPT_DIR}/app/build/outputs/apk/release/app-release.apk"
echo "==> [3/3] Done! APK built at: ${APK_PATH}"
echo "Sideload onto Meta Quest 3 via USB/Wi-Fi ADB:"
echo "  adb install -r \"${APK_PATH}\""
