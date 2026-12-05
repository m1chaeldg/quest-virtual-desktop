<#
.SYNOPSIS
    Checks for and sideloads QuadDesk Meta Quest 3 OpenXR APK updates via ADB from GitHub Releases.

.DESCRIPTION
    Supports three release channels:
      - stable     : Published GitHub Releases only (default)
      - prerelease : Published releases including pre-releases
      - draft      : Includes main-branch Draft Releases (requires GitHub PAT with contents:read)

    Reads the installed com.quaddesk.quest version via ADB, compares against GitHub Releases,
    verifies SHA-256 against SHA256SUMS.txt when present, and installs via `adb install -r`.
    Optionally syncs update_config.json onto the Quest 3 so the on-device updater tracks the same channel.

.EXAMPLE
    .\scripts\update-quest.ps1 -Repo "myorg/quaddesk" -Channel stable
    .\scripts\update-quest.ps1 -Repo "myorg/quaddesk" -Channel prerelease -CheckOnly
    .\scripts\update-quest.ps1 -Repo "myorg/quaddesk" -Channel draft -Token $env:GITHUB_TOKEN -SyncDeviceConfig
#>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$')]
    [string]$Repo,

    [Parameter(Mandatory = $false)]
    [ValidateSet('stable', 'prerelease', 'draft')]
    [string]$Channel = 'stable',

    [Parameter(Mandatory = $false)]
    [string]$Token = $env:GITHUB_TOKEN,

    [Parameter(Mandatory = $false)]
    [string]$Serial = '',

    [Parameter(Mandatory = $false)]
    [switch]$CheckOnly,

    [Parameter(Mandatory = $false)]
    [switch]$Force,

    [Parameter(Mandatory = $false)]
    [switch]$SyncDeviceConfig,

    [Parameter(Mandatory = $false)]
    [switch]$AllowUnverified
)

$ErrorActionPreference = 'Stop'

if ($Channel -eq 'draft' -and [string]::IsNullOrWhiteSpace($Token)) {
    throw "GitHub only exposes Draft Releases to authenticated requests. Pass -Token <PAT> or set `$env:GITHUB_TOKEN (with contents:read scope), or choose -Channel stable / prerelease."
}

$adbBaseArgs = @()
if (-not [string]::IsNullOrWhiteSpace($Serial)) {
    $adbBaseArgs += @('-s', $Serial)
}

function Invoke-Adb {
    param([string[]]$AdbArgs)
    $allArgs = $adbBaseArgs + $AdbArgs
    & adb @allArgs
}

function Parse-SemVer {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) { return $null }
    $m = [regex]::Match($Raw.Trim(), '^[vV]?(\d+)\.(\d+)(?:\.(\d+))?(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$')
    if (-not $m.Success) { return $null }
    $pre = @()
    if ($m.Groups[4].Success -and -not [string]::IsNullOrWhiteSpace($m.Groups[4].Value)) {
        $pre = $m.Groups[4].Value.Split('.')
    }
    return [pscustomobject]@{
        Major = [int]$m.Groups[1].Value
        Minor = [int]$m.Groups[2].Value
        Patch = if ($m.Groups[3].Success -and $m.Groups[3].Value) { [int]$m.Groups[3].Value } else { 0 }
        Pre   = $pre
    }
}

function Compare-SemVer {
    param($A, $B)
    if ($null -eq $A -or $null -eq $B) { return 0 }
    foreach ($field in @('Major', 'Minor', 'Patch')) {
        if ($A.$field -ne $B.$field) { return $A.$field.CompareTo($B.$field) }
    }
    $aStable = $A.Pre.Count -eq 0
    $bStable = $B.Pre.Count -eq 0
    if ($aStable -and $bStable) { return 0 }
    if ($aStable) { return 1 }
    if ($bStable) { return -1 }

    $maxLen = [math]::Max($A.Pre.Count, $B.Pre.Count)
    for ($i = 0; $i -lt $maxLen; $i++) {
        if ($i -ge $A.Pre.Count) { return -1 }
        if ($i -ge $B.Pre.Count) { return 1 }
        $pa = $A.Pre[$i]
        $pb = $B.Pre[$i]
        if ($pa -eq $pb) { continue }
        $aNum = 0L; $bNum = 0L
        $aIsNum = [long]::TryParse($pa, [ref]$aNum)
        $bIsNum = [long]::TryParse($pb, [ref]$bNum)
        if ($aIsNum -and $bIsNum) { return $aNum.CompareTo($bNum) }
        if ($aIsNum) { return -1 }
        if ($bIsNum) { return 1 }
        return [string]::CompareOrdinal($pa, $pb)
    }
    return 0
}

# Detect currently installed Quest 3 package version via ADB
$installedVersion = ''
$adbAvailable = $null -ne (Get-Command adb -ErrorAction SilentlyContinue)
if ($adbAvailable) {
    try {
        $dump = Invoke-Adb @('shell', 'dumpsys', 'package', 'com.quaddesk.quest') 2>$null
        $verMatch = ($dump | Select-String -Pattern 'versionName=([^\s]+)' | Select-Object -First 1)
        if ($verMatch) {
            $installedVersion = $verMatch.Matches[0].Groups[1].Value.Trim()
        }
    } catch {
        $installedVersion = ''
    }
} elseif (-not $CheckOnly) {
    throw "adb was not found on PATH. Install Android Platform-Tools to sideload Quest 3 APK updates."
}

$apiHeaders = @{
    'Accept'               = 'application/vnd.github+json'
    'X-GitHub-Api-Version' = '2022-11-28'
    'User-Agent'           = 'QuadDesk-Quest-Updater/1.0'
}
if (-not [string]::IsNullOrWhiteSpace($Token)) {
    $apiHeaders['Authorization'] = "Bearer $($Token.Trim())"
}

Write-Host "==> Checking GitHub Releases for $Repo (Quest 3 channel: $Channel)..." -ForegroundColor Cyan
$releases = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=30" -Headers $apiHeaders -Method Get

$filtered = switch ($Channel) {
    'stable'     { $releases | Where-Object { -not $_.draft -and -not $_.prerelease } }
    'prerelease' { $releases | Where-Object { -not $_.draft } }
    'draft'      { $releases }
}

if (-not $filtered) {
    Write-Warning "No matching releases found in $Repo for channel '$Channel'."
    exit 0
}

$latest = $filtered | Select-Object -First 1
$latestVer = Parse-SemVer $latest.tag_name
foreach ($cand in $filtered) {
    $candVer = Parse-SemVer $cand.tag_name
    if ($null -ne $candVer -and $null -ne $latestVer) {
        if ((Compare-SemVer $candVer $latestVer) -gt 0) {
            $latest = $cand
            $latestVer = $candVer
        }
    }
}

$releaseKind = if ($latest.draft) { 'Draft' } elseif ($latest.prerelease) { 'Pre-release' } else { 'Stable' }
Write-Host "    Installed (Quest 3) : $(if ($installedVersion) { "v$installedVersion" } else { 'not installed / no ADB device' })"
Write-Host "    Latest              : $($latest.tag_name) [$releaseKind]"

$currentVer = Parse-SemVer $installedVersion
$isNewer = $true
if ($null -ne $currentVer -and $null -ne $latestVer) {
    $cmp = Compare-SemVer $latestVer $currentVer
    $isNewer = ($cmp -gt 0) -or ($cmp -eq 0 -and $Channel -eq 'draft' -and $latest.draft)
}

if (-not $isNewer -and -not $Force) {
    Write-Host "==> Quest 3 client is already up to date." -ForegroundColor Green
    exit 0
}

$questAsset = $latest.assets | Where-Object { $_.name -like 'QuadDesk-Quest3-*.apk' } | Select-Object -First 1
if (-not $questAsset) {
    throw "Release $($latest.tag_name) does not contain a QuadDesk-Quest3-*.apk asset."
}

if ($CheckOnly) {
    Write-Host "==> Quest 3 update available: $($latest.tag_name) [$releaseKind]" -ForegroundColor Yellow
    Write-Host "    APK : $($questAsset.name)"
    Write-Host "    URL : $($latest.html_url)"
    exit 0
}

$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("quaddesk-quest-update-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tempDir | Out-Null

try {
    $apkPath = Join-Path $tempDir $questAsset.name
    Write-Host "==> Downloading $($questAsset.name)..." -ForegroundColor Cyan

    if (-not [string]::IsNullOrWhiteSpace($Token)) {
        $dlHeaders = @{
            'Accept'               = 'application/octet-stream'
            'X-GitHub-Api-Version' = '2022-11-28'
            'User-Agent'           = 'QuadDesk-Quest-Updater/1.0'
            'Authorization'        = "Bearer $($Token.Trim())"
        }
        Invoke-WebRequest -Uri $questAsset.url -Headers $dlHeaders -OutFile $apkPath
    } else {
        Invoke-WebRequest -Uri $questAsset.browser_download_url -OutFile $apkPath
    }

    # Require SHA-256 verification against SHA256SUMS.txt unless explicitly overridden
    $sumsAsset = $latest.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
    if ($sumsAsset) {
        $sumsPath = Join-Path $tempDir 'SHA256SUMS.txt'
        if (-not [string]::IsNullOrWhiteSpace($Token)) {
            Invoke-WebRequest -Uri $sumsAsset.url -Headers $dlHeaders -OutFile $sumsPath
        } else {
            Invoke-WebRequest -Uri $sumsAsset.browser_download_url -OutFile $sumsPath
        }
        $exactPattern = '^[0-9a-fA-F]{64}\s+\*?' + [regex]::Escape($questAsset.name) + '$'
        $expectedLine = Get-Content -Path $sumsPath | Where-Object { $_.Trim() -match $exactPattern } | Select-Object -First 1
        if (-not $expectedLine) {
            if (-not $AllowUnverified) {
                throw "SHA256SUMS.txt does not contain an exact entry for $($questAsset.name). Aborting sideload (pass -AllowUnverified to override)."
            }
            Write-Warning "Skipping missing SHA256SUMS.txt entry because -AllowUnverified was set."
        } else {
            $expectedHash = ($expectedLine.Trim() -split '\s+')[0].ToLowerInvariant()
            $actualHash = (Get-FileHash -Path $apkPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actualHash -ne $expectedHash) {
                throw "SHA-256 verification failed! Expected $expectedHash but got $actualHash."
            }
            Write-Host "    SHA-256 verified: $actualHash" -ForegroundColor Green
        }
    } elseif (-not $AllowUnverified) {
        throw "Release $($latest.tag_name) is missing SHA256SUMS.txt. Aborting unverified sideload (pass -AllowUnverified to override)."
    } else {
        Write-Warning "Release is missing SHA256SUMS.txt; proceeding because -AllowUnverified was set."
    }

    Write-Host "==> Sideloading $($questAsset.name) onto Meta Quest 3 via ADB..." -ForegroundColor Cyan
    Invoke-Adb @('install', '-r', $apkPath)
    if ($LASTEXITCODE -ne 0) {
        throw "adb install -r failed with exit code $LASTEXITCODE"
    }

    if ($SyncDeviceConfig) {
        # Security: never write plaintext GitHub PATs onto shared /sdcard external storage.
        $cfgObj = [ordered]@{
            repo                   = $Repo
            channel                = $Channel
            auto_check             = $true
            github_token           = ''
            open_browser_on_update = $false
        }
        $cfgPath = Join-Path $tempDir 'update_config.json'
        $cfgObj | ConvertTo-Json -Depth 3 | Set-Content -Path $cfgPath -Encoding UTF8
        $remoteDir = '/sdcard/Android/data/com.quaddesk.quest/files'
        Invoke-Adb @('shell', 'mkdir', '-p', $remoteDir) | Out-Null
        Invoke-Adb @('push', $cfgPath, "$remoteDir/update_config.json") | Out-Null
        if ($Channel -eq 'draft' -and -not [string]::IsNullOrWhiteSpace($Token)) {
            Write-Warning "Omitted github_token from /sdcard/Android/data/.../update_config.json to avoid storing credentials on shared external storage."
        }
        Write-Host "    Synced on-device Quest 3 update_config.json ($Channel channel)" -ForegroundColor Green
    }

    Write-Host "==> Updated Meta Quest 3 QuadDesk to $($latest.tag_name) [$releaseKind]" -ForegroundColor Green
} finally {
    Remove-Item -Path $tempDir -Recurse -Force -ErrorAction SilentlyContinue
}
