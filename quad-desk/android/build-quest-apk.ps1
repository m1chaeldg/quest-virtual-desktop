param(
    [switch]$StaticLoader
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$WorkspaceDir = Split-Path -Parent $ScriptDir
$JniLibsDir = Join-Path $ScriptDir "app\src\main\jniLibs"
$Arm64Dir = Join-Path $JniLibsDir "arm64-v8a"

Write-Host "==> [1/3] Building quad-desk-client-quest for arm64-v8a (release)..." -ForegroundColor Cyan
Push-Location $WorkspaceDir
try {
    if ($StaticLoader) {
        cargo ndk -t arm64-v8a -o $JniLibsDir build --release -p quad-desk-client-quest --no-default-features --features openxr-static
    } else {
        cargo ndk -t arm64-v8a -o $JniLibsDir build --release -p quad-desk-client-quest
        $LoaderSo = Join-Path $Arm64Dir "libopenxr_loader.so"
        if (-not (Test-Path $LoaderSo)) {
            Write-Warning "libopenxr_loader.so not found at $LoaderSo."
            Write-Warning "Copy libopenxr_loader.so from Meta OpenXR Mobile SDK into $Arm64Dir or re-run with -StaticLoader."
        }
    }
} finally {
    Pop-Location
}

Write-Host "==> [2/3] Packaging Quest 3 APK with Gradle..." -ForegroundColor Cyan
Push-Location $ScriptDir
try {
    gradle :app:assembleRelease
} finally {
    Pop-Location
}

$ApkPath = Join-Path $ScriptDir "app\build\outputs\apk\release\app-release.apk"
Write-Host "==> [3/3] Done! APK built at: $ApkPath" -ForegroundColor Green
Write-Host "Sideload onto Meta Quest 3:"
Write-Host "  adb install -r `"$ApkPath`""
