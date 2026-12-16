# Fetches the pinned libmpv Windows development archive and extracts the runtime DLL + headers.
# Usage: .\scripts\fetch-libmpv.ps1 [-Force]
[CmdletBinding()]
param(
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$ArchiveName = 'mpv-dev-lgpl-x86_64-20261216-git-9880c3f7a5.7z'
$ArchiveUrl = 'https://github.com/zhongfly/mpv-winbuild/releases/download/2026-12-16-9880c3f7a5/' + $ArchiveName
$ArchiveSha256 = 'c03114b621ffa2704042014060fab1c8c6418fa1afa27667b59f16d95ea0c46d'
$SevenZipUrl = 'https://www.7-zip.org/a/7zr.exe'

function Get-Sha256([string]$Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$vendorDir = Join-Path $repoRoot 'vendor\libmpv'
$dllPath = Join-Path $vendorDir 'libmpv-2.dll'
$cacheDir = Join-Path ([System.IO.Path]::GetTempPath()) 'ely-video-player-deps'

if ((Test-Path -LiteralPath $dllPath) -and -not $Force) {
    Write-Host "libmpv already present at $dllPath"
    Write-Host 'Use -Force to re-download.'
    exit 0
}

New-Item -ItemType Directory -Force -Path $vendorDir, $cacheDir | Out-Null

$archivePath = Join-Path $cacheDir $ArchiveName
$needDownload = $true
if (Test-Path -LiteralPath $archivePath) {
    if ((Get-Sha256 $archivePath) -eq $ArchiveSha256) {
        $needDownload = $false
    }
}

if ($needDownload) {
    Write-Host "Downloading $ArchiveName ..."
    & curl.exe -L --fail --silent --show-error -o $archivePath $ArchiveUrl
    if ($LASTEXITCODE -ne 0) { throw "curl failed with exit code $LASTEXITCODE" }
}

$actualSha = Get-Sha256 $archivePath
if ($actualSha -ne $ArchiveSha256) {
    Remove-Item -LiteralPath $archivePath -Force -ErrorAction SilentlyContinue
    throw "Checksum mismatch for $ArchiveName (got $actualSha)"
}

$sevenZip = Join-Path $cacheDir '7zr.exe'
if (-not (Test-Path -LiteralPath $sevenZip)) {
    Write-Host 'Downloading 7zr extractor ...'
    & curl.exe -L --fail --silent --show-error -o $sevenZip $SevenZipUrl
    if ($LASTEXITCODE -ne 0) { throw "curl failed with exit code $LASTEXITCODE" }
}

Write-Host "Extracting libmpv into $vendorDir ..."
& $sevenZip x "-o$vendorDir" -y $archivePath 'include\*' 'libmpv-2.dll' | Out-Null
if ($LASTEXITCODE -ne 0) { throw "7zr failed with exit code $LASTEXITCODE" }

if (-not (Test-Path -LiteralPath $dllPath)) {
    throw "libmpv-2.dll was not extracted into $vendorDir"
}

Write-Host 'libmpv is ready:'
Write-Host "  $dllPath"
Write-Host "  $(Join-Path $vendorDir 'include\mpv\client.h')"
