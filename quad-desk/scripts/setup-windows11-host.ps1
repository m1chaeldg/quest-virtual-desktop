<#
.SYNOPSIS
    Prepares a Windows 11 PC to host QuadDesk for Meta Quest 3.
.DESCRIPTION
    1. Verifies Windows 11, GPU hardware encoder readiness, and MttVDD virtual display driver status.
    2. Creates Windows Defender Firewall inbound rules for QuadDesk LAN ports:
       - UDP 9940 (Discovery Beacon)
       - TCP 9941 (PIN Pairing, Control, SendInput, Clipboard)
       - UDP 9942 (HEVC/AV1 Video & Opus Audio Stream)
    3. Generates vdd_settings.xml for 3 or 4 virtual displays (1080p or 1440p @ 60 Hz).
.EXAMPLE
    .\scripts\setup-windows11-host.ps1 -Monitors 3 -Width 2560 -Height 1440
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 4)]
    [int]$Monitors = 3,
    [int]$Width = 2560,
    [int]$Height = 1440,
    [int]$RefreshHz = 60,
    [string]$VddConfigPath = "C:\VirtualDisplayDriver\vdd_settings.xml",
    [switch]$SkipFirewall
)

$ErrorActionPreference = "Stop"

Write-Host "`n=== QuadDesk Windows 11 Host Setup ===" -ForegroundColor Cyan

# 1. Check GPU Adapters (NVENC / AMF / QuickSync)
Write-Host "`n[1/4] Checking GPU hardware adapters..." -ForegroundColor Yellow
$gpus = Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion, Status
foreach ($gpu in $gpus) {
    Write-Host ("  - {0} (Driver {1}, Status: {2})" -f $gpu.Name, $gpu.DriverVersion, $gpu.Status)
}

# 2. Check MttVDD Virtual Display Driver presence
Write-Host "`n[2/4] Checking Virtual Display Driver (MttVDD)..." -ForegroundColor Yellow
$vddDevice = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue |
    Where-Object { $_.FriendlyName -match "Virtual Display|MttVDD|IddSampleDriver" }

if ($vddDevice) {
    Write-Host ("  OK: Detected virtual display adapter: {0} ({1})" -f $vddDevice.FriendlyName, $vddDevice.Status) -ForegroundColor Green
} else {
    Write-Warning "MttVDD (MikeTheTech Virtual Display Driver) was not detected yet."
    Write-Host "  Install it from https://github.com/VirtualDrivers/Virtual-Display-Driver/releases before streaming 3-4 virtual displays."
}

# 3. Configure Windows Defender Firewall for ports 9940-9942
if (-not $SkipFirewall) {
    Write-Host "`n[3/4] Configuring Windows Firewall rules (Ports 9940-9942)..." -ForegroundColor Yellow
    $isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator
    )
    if (-not $isAdmin) {
        Write-Warning "Run PowerShell as Administrator to add Windows Firewall rules automatically (or re-run with -SkipFirewall)."
    } else {
        $rules = @(
            @{ Name = "QuadDesk Discovery (UDP 9940)"; Protocol = "UDP"; Port = 9940 },
            @{ Name = "QuadDesk Control & Pairing (TCP 9941)"; Protocol = "TCP"; Port = 9941 },
            @{ Name = "QuadDesk Media Stream (UDP 9942)"; Protocol = "UDP"; Port = 9942 }
        )
        foreach ($r in $rules) {
            $existing = Get-NetFirewallRule -DisplayName $r.Name -ErrorAction SilentlyContinue
            if ($null -eq $existing) {
                New-NetFirewallRule `
                    -DisplayName $r.Name `
                    -Direction Inbound `
                    -Action Allow `
                    -Protocol $r.Protocol `
                    -LocalPort $r.Port `
                    -Profile Private | Out-Null
                Write-Host ("  Added firewall rule: {0}" -f $r.Name) -ForegroundColor Green
            } else {
                Write-Host ("  Firewall rule already exists: {0}" -f $r.Name) -ForegroundColor DarkGray
            }
        }
    }
}

# 4. Generate MttVDD vdd_settings.xml using host-windows CLI
Write-Host "`n[4/4] Generating MttVDD vdd_settings.xml ($Monitors monitors @ ${Width}x${Height} ${RefreshHz}Hz)..." -ForegroundColor Yellow
$workspaceRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$vddDir = Split-Path -Parent $VddConfigPath
if (-not (Test-Path $vddDir)) {
    New-Item -ItemType Directory -Path $vddDir -Force | Out-Null
}

Push-Location $workspaceRoot
try {
    cargo run --release -p quad-desk-host-windows -- generate-mttvdd `
        --monitors $Monitors `
        --width $Width `
        --height $Height `
        --refresh-hz $RefreshHz `
        --output $VddConfigPath
    Write-Host "  Wrote $VddConfigPath" -ForegroundColor Green
} finally {
    Pop-Location
}

Write-Host "`nSetup complete! Launch the Windows 11 host daemon with:" -ForegroundColor Cyan
Write-Host "  cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60" -ForegroundColor White
Write-Host "Watch the startup log for your 6-digit Pairing PIN to enter on Quest 3 or Android.`n" -ForegroundColor Gray
