<#
.SYNOPSIS
    Checks for and applies QuadDesk Windows 11 Host updates from GitHub Releases.

.DESCRIPTION
    Supports three release channels:
      - stable     : Published GitHub Releases only (default)
      - prerelease : Published releases including pre-releases
      - draft      : Includes main-branch Draft Releases (requires GitHub PAT with contents:read)

    Verifies SHA-256 against SHA256SUMS.txt when present, downloads the Windows x64 ZIP,
    and updates quad-desk-host.exe and helper scripts in-place.

.EXAMPLE
    .\scripts\update-host.ps1 -Repo "myorg/quaddesk" -Channel stable
    .\scripts\update-host.ps1 -Repo "myorg/quaddesk" -Channel prerelease -CheckOnly
    .\scripts\update-host.ps1 -Repo "myorg/quaddesk" -Channel draft -Token $env:GITHUB_TOKEN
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
    [string]$InstallDir = '',

    [Parameter(Mandatory = $false)]
    [switch]$CheckOnly,

    [Parameter(Mandatory = $false)]
    [switch]$Force,

    [Parameter(Mandatory = $false)]
    [switch]$AllowUnverified
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $scriptParent = Split-Path -Parent $PSScriptRoot
    if (Test-Path (Join-Path $scriptParent 'quad-desk-host.exe')) {
        $InstallDir = $scriptParent
    } else {
        $InstallDir = (Get-Location).Path
    }
}

if ($Channel -eq 'draft' -and [string]::IsNullOrWhiteSpace($Token)) {
    throw "GitHub only exposes Draft Releases to authenticated requests. Pass -Token <PAT> or set `$env:GITHUB_TOKEN (with contents:read scope), or choose -Channel stable / prerelease."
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

# Detect currently installed version
$currentExe = Join-Path $InstallDir 'quad-desk-host.exe'
$currentVersionRaw = ''
if (Test-Path $currentExe) {
    try {
        $verLine = (& $currentExe --version 2>$null | Select-Object -First 1)
        if ($verLine) {
            $parts = $verLine.Trim().Split(' ')
            $currentVersionRaw = $parts[$parts.Length - 1]
        }
    } catch {
        $currentVersionRaw = ''
    }
}

$apiHeaders = @{
    'Accept'               = 'application/vnd.github+json'
    'X-GitHub-Api-Version' = '2022-11-28'
    'User-Agent'           = 'QuadDesk-Host-Updater/1.0'
}
if (-not [string]::IsNullOrWhiteSpace($Token)) {
    $apiHeaders['Authorization'] = "Bearer $($Token.Trim())"
}

Write-Host "==> Checking GitHub Releases for $Repo (channel: $Channel)..." -ForegroundColor Cyan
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

# Pick newest release by SemVer (falling back to creation timestamp)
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
Write-Host "    Installed : $(if ($currentVersionRaw) { "v$currentVersionRaw" } else { 'not found' })"
Write-Host "    Latest    : $($latest.tag_name) [$releaseKind]"

$currentVer = Parse-SemVer $currentVersionRaw
$isNewer = $true
if ($null -ne $currentVer -and $null -ne $latestVer) {
    $cmp = Compare-SemVer $latestVer $currentVer
    $isNewer = ($cmp -gt 0) -or ($cmp -eq 0 -and $Channel -eq 'draft' -and $latest.draft)
}

if (-not $isNewer -and -not $Force) {
    Write-Host "==> QuadDesk Host is already up to date." -ForegroundColor Green
    exit 0
}

$hostAsset = $latest.assets | Where-Object { $_.name -like 'QuadDesk-Host-Windows-x64-*.zip' } | Select-Object -First 1
if (-not $hostAsset) {
    throw "Release $($latest.tag_name) does not contain a QuadDesk-Host-Windows-x64-*.zip asset."
}

if ($CheckOnly) {
    Write-Host "==> Update available: $($latest.tag_name) [$releaseKind]" -ForegroundColor Yellow
    Write-Host "    Asset: $($hostAsset.name)"
    Write-Host "    URL  : $($latest.html_url)"
    exit 0
}

$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("quaddesk-update-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tempDir | Out-Null

try {
    $zipPath = Join-Path $tempDir $hostAsset.name
    Write-Host "==> Downloading $($hostAsset.name)..." -ForegroundColor Cyan

    if (-not [string]::IsNullOrWhiteSpace($Token)) {
        # Authenticated API asset download (required for Draft / private releases)
        $dlHeaders = @{
            'Accept'               = 'application/octet-stream'
            'X-GitHub-Api-Version' = '2022-11-28'
            'User-Agent'           = 'QuadDesk-Host-Updater/1.0'
            'Authorization'        = "Bearer $($Token.Trim())"
        }
        Invoke-WebRequest -Uri $hostAsset.url -Headers $dlHeaders -OutFile $zipPath
    } else {
        Invoke-WebRequest -Uri $hostAsset.browser_download_url -OutFile $zipPath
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
        $exactPattern = '^[0-9a-fA-F]{64}\s+\*?' + [regex]::Escape($hostAsset.name) + '$'
        $expectedLine = Get-Content -Path $sumsPath | Where-Object { $_.Trim() -match $exactPattern } | Select-Object -First 1
        if (-not $expectedLine) {
            if (-not $AllowUnverified) {
                throw "SHA256SUMS.txt does not contain an exact entry for $($hostAsset.name). Aborting update (pass -AllowUnverified to override)."
            }
            Write-Warning "Skipping missing SHA256SUMS.txt entry because -AllowUnverified was set."
        } else {
            $expectedHash = ($expectedLine.Trim() -split '\s+')[0].ToLowerInvariant()
            $actualHash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actualHash -ne $expectedHash) {
                throw "SHA-256 verification failed! Expected $expectedHash but got $actualHash."
            }
            Write-Host "    SHA-256 verified: $actualHash" -ForegroundColor Green
        }
    } elseif (-not $AllowUnverified) {
        throw "Release $($latest.tag_name) is missing SHA256SUMS.txt. Aborting unverified update (pass -AllowUnverified to override)."
    } else {
        Write-Warning "Release is missing SHA256SUMS.txt; proceeding because -AllowUnverified was set."
    }

    $extractDir = Join-Path $tempDir 'extracted'
    New-Item -ItemType Directory -Force -Path $extractDir | Out-Null

    # Guard against Zip Slip path traversal before extraction
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $canonicalExtractDir = [System.IO.Path]::GetFullPath($extractDir).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
    $zipArchive = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        foreach ($entry in $zipArchive.Entries) {
            $destPath = [System.IO.Path]::GetFullPath((Join-Path $extractDir $entry.FullName))
            if (-not $destPath.StartsWith($canonicalExtractDir, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Blocked unsafe archive entry outside extraction directory: $($entry.FullName)"
            }
        }
    } finally {
        $zipArchive.Dispose()
    }

    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

    New-Item -ItemType Directory -Force -Path $InstallDir, (Join-Path $InstallDir 'scripts') | Out-Null

    $newExe = Join-Path $extractDir 'quad-desk-host.exe'
    if (-not (Test-Path $newExe)) {
        throw "Downloaded archive did not contain quad-desk-host.exe."
    }

    if (Test-Path $currentExe) {
        $backupExe = "$currentExe.old"
        if (Test-Path $backupExe) { Remove-Item $backupExe -Force -ErrorAction SilentlyContinue }
        Move-Item -Path $currentExe -Destination $backupExe -Force
    }
    Copy-Item -Path $newExe -Destination $currentExe -Force

    if (Test-Path (Join-Path $extractDir 'scripts')) {
        Copy-Item -Path (Join-Path $extractDir 'scripts\*') -Destination (Join-Path $InstallDir 'scripts') -Force
    }
    foreach ($doc in @('README.md', 'VERSION.txt')) {
        $docSrc = Join-Path $extractDir $doc
        if (Test-Path $docSrc) {
            Copy-Item -Path $docSrc -Destination (Join-Path $InstallDir $doc) -Force
        }
    }

    Write-Host "==> Updated QuadDesk Host to $($latest.tag_name) [$releaseKind] in $InstallDir" -ForegroundColor Green
} finally {
    Remove-Item -Path $tempDir -Recurse -Force -ErrorAction SilentlyContinue
}
