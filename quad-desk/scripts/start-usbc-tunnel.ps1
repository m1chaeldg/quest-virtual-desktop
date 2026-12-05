<#
.SYNOPSIS
    Enables wired USB-C streaming mode between Windows 11 and Meta Quest 3 / Android.
.DESCRIPTION
    Sets up an ADB TCP reverse tunnel on port 9941 so Quest 3 / Android can connect to
    127.0.0.1:9941 over USB-C even on congested or isolated Wi-Fi networks.
.EXAMPLE
    .\scripts\start-usbc-tunnel.ps1
#>
[CmdletBinding()]
param(
    [int]$ControlPort = 9941
)

$ErrorActionPreference = "Stop"

Write-Host "`n=== QuadDesk USB-C Wired Tunnel Helper ===" -ForegroundColor Cyan

$adb = Get-Command adb -ErrorAction SilentlyContinue
if ($null -eq $adb) {
    Write-Error "Android Platform-Tools (adb) not found in PATH. Install Android SDK Platform-Tools first."
}

$devices = & adb devices | Select-String "\tdevice$"
if (-not $devices) {
    Write-Error "No Quest 3 or Android device detected over USB-C. Enable Developer Mode and accept USB Debugging inside Quest 3."
}

Write-Host "Detected connected USB-C device(s):" -ForegroundColor Green
$devices | ForEach-Object { Write-Host "  $_" }

& adb reverse "tcp:$ControlPort" "tcp:$ControlPort"
Write-Host "`nTunnel active: Quest/Android 127.0.0.1:$ControlPort -> Windows 11 localhost:$ControlPort" -ForegroundColor Green
Write-Host "Recommended: Start the Windows host with --usb-only so it binds strictly to 127.0.0.1 and disables LAN broadcasts:" -ForegroundColor Yellow
Write-Host "  quad-desk-host-windows.exe serve --usb-only" -ForegroundColor Gray
Write-Host "In QuadDesk on Quest 3 / Android, tap 'USB-C Quick Connect (127.0.0.1)' and enter the 6-digit Pairing PIN." -ForegroundColor Cyan
