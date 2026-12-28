<#
.SYNOPSIS
    Assembles the portable Windows x64 ZIP distribution for PUBGAutoRec.

.DESCRIPTION
    Bundles the compiled PUBGAutoRec release executable, a slimmed portable
    OBS Studio 30.2.3 runtime with pre-seeded PUBGAutoRec templates, and a
    single-file Gyan FFmpeg binary into PUBGAutoRec-<Version>-win-x64-portable.zip.
#>

param(
    [string]$Version = "alpha0.1",
    [string]$OutputZip = "",
    [string]$ExePath = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$ObsVersion = "30.2.3"
$ObsUrl = "https://github.com/obsproject/obs-studio/releases/download/$ObsVersion/OBS-Studio-$ObsVersion-Windows.zip"
$FfmpegUrl = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip"
$MaxZipSizeMB = 180

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistDir = Join-Path $RepoRoot "dist-portable"
$ObsDir = Join-Path $DistDir "obs-portable"
$TemplatesDir = Join-Path $RepoRoot "obs-templates"
$BinDir = Join-Path $DistDir "bin"

if ([string]::IsNullOrWhiteSpace($OutputZip)) {
    $OutputZip = Join-Path $RepoRoot "PUBGAutoRec-$Version-win-x64-portable.zip"
} elseif (-not [System.IO.Path]::IsPathRooted($OutputZip)) {
    $OutputZip = Join-Path (Get-Location).Path $OutputZip
}

function Invoke-CachedDownload {
    param(
        [Parameter(Mandatory = $true)][string]$Url,
        [Parameter(Mandatory = $true)][string]$Destination,
        [long]$MinBytes = 1048576
    )

    if (Test-Path -LiteralPath $Destination) {
        $existingSize = (Get-Item -LiteralPath $Destination).Length
        if ($existingSize -ge $MinBytes) {
            Write-Host "[cache] Using cached archive: $Destination ($([math]::Round($existingSize / 1MB, 2)) MB)"
            return
        }
        Remove-Item -LiteralPath $Destination -Force
    }

    $parentDir = Split-Path -Parent $Destination
    if (-not [string]::IsNullOrWhiteSpace($parentDir) -and -not (Test-Path -LiteralPath $parentDir)) {
        New-Item -ItemType Directory -Path $parentDir -Force | Out-Null
    }

    $partFile = "$Destination.part"
    $maxAttempts = 3
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        try {
            if (Test-Path -LiteralPath $partFile) {
                Remove-Item -LiteralPath $partFile -Force
            }
            Write-Host "[download] ($attempt/$maxAttempts) $Url"
            Invoke-WebRequest -Uri $Url -OutFile $partFile -UseBasicParsing
            $size = (Get-Item -LiteralPath $partFile).Length
            if ($size -lt $MinBytes) {
                throw "Downloaded file too small ($size bytes < $MinBytes bytes): $Url"
            }
            Move-Item -LiteralPath $partFile -Destination $Destination -Force
            Write-Host "[download] Saved $Destination ($([math]::Round($size / 1MB, 2)) MB)"
            return
        } catch {
            if (Test-Path -LiteralPath $partFile) {
                Remove-Item -LiteralPath $partFile -Force -ErrorAction SilentlyContinue
            }
            if ($attempt -eq $maxAttempts) {
                throw "Failed to download $Url after $maxAttempts attempts: $_"
            }
            Write-Warning "Download attempt $attempt failed ($_). Retrying in 3s..."
            Start-Sleep -Seconds 3
        }
    }
}

function Remove-MatchingPaths {
    param(
        [Parameter(Mandatory = $true)][string]$BaseDir,
        [Parameter(Mandatory = $true)][string[]]$Patterns
    )

    if (-not (Test-Path -LiteralPath $BaseDir)) {
        return
    }
    foreach ($pattern in $Patterns) {
        $fullPattern = Join-Path $BaseDir $pattern
        $matchedItems = @(Get-Item -Path $fullPattern -ErrorAction SilentlyContinue)
        foreach ($item in $matchedItems) {
            Remove-Item -LiteralPath $item.FullName -Recurse -Force
        }
    }
}

# 1. Locate compiled PUBGAutoRec release executable
if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $candidates = @(
        (Join-Path $RepoRoot "target\release\pubgautorec.exe"),
        (Join-Path $RepoRoot "src-tauri\target\release\pubgautorec.exe"),
        (Join-Path $RepoRoot "target\release\PUBGAutoRec.exe"),
        (Join-Path $RepoRoot "src-tauri\target\release\PUBGAutoRec.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            $ExePath = $candidate
            break
        }
    }
}

if ([string]::IsNullOrWhiteSpace($ExePath) -or -not (Test-Path -LiteralPath $ExePath)) {
    throw "Could not find compiled PUBGAutoRec release executable. Checked target/release/pubgautorec.exe and src-tauri/target/release/pubgautorec.exe. Build first with: pnpm exec tauri build --no-bundle"
}

Write-Host "[packager] Version:    $Version"
Write-Host "[packager] Executable: $ExePath"
Write-Host "[packager] Output ZIP: $OutputZip"

# 2. Prepare clean staging directory
if (Test-Path -LiteralPath $DistDir) {
    Remove-Item -LiteralPath $DistDir -Recurse -Force
}
New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
New-Item -ItemType Directory -Path $ObsDir -Force | Out-Null
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $DistDir "cache") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $DistDir "clips") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $DistDir "exports") -Force | Out-Null

Copy-Item -LiteralPath $ExePath -Destination (Join-Path $DistDir "PUBGAutoRec.exe") -Force

# 3. Download and extract official OBS Studio 30.2.3 Windows ZIP
$tempDir = if (-not [string]::IsNullOrWhiteSpace($env:TEMP)) { $env:TEMP } else { [System.IO.Path]::GetTempPath() }
$obsZipCache = Join-Path $tempDir "OBS-Studio-$ObsVersion-Windows.zip"
Invoke-CachedDownload -Url $ObsUrl -Destination $obsZipCache -MinBytes 50MB

Write-Host "[obs] Extracting OBS Studio $ObsVersion into $ObsDir..."
Expand-Archive -LiteralPath $obsZipCache -DestinationPath $ObsDir -Force

# Handle archive with an unexpected single top-level wrapper folder
$obsExeCheck = Join-Path $ObsDir "bin\64bit\obs64.exe"
if (-not (Test-Path -LiteralPath $obsExeCheck)) {
    $subDirs = @(Get-ChildItem -LiteralPath $ObsDir -Directory)
    if ($subDirs.Count -eq 1 -and (Test-Path -LiteralPath (Join-Path $subDirs[0].FullName "bin\64bit\obs64.exe"))) {
        $nestedRoot = $subDirs[0].FullName
        foreach ($entry in @(Get-ChildItem -LiteralPath $nestedRoot -Force)) {
            Move-Item -LiteralPath $entry.FullName -Destination $ObsDir -Force
        }
        Remove-Item -LiteralPath $nestedRoot -Recurse -Force
    }
}

# 4. Strip heavy unused OBS components (CEF browser, virtualcam, dshow, vst, text, unused locales)
# Note: obs-transitions.dll MUST be retained because OBS 30.2.3 renders the active scene through
# output channel 0's transition (Cut/Fade); removing it causes a permanent black screen / no audio.
Write-Host "[obs] Stripping heavy unneeded plugins, CEF browser runtime, and extra locales..."
$obsPlugins64 = Join-Path $ObsDir "obs-plugins\64bit"
$obsDataPlugins = Join-Path $ObsDir "data\obs-plugins"

Remove-MatchingPaths -BaseDir $obsPlugins64 -Patterns @(
    "obs-browser*",
    "libcef.dll",
    "chrome_elf.dll",
    "icudtl.dat",
    "v8_context_snapshot.bin",
    "snapshot_blob.bin",
    "cef*.pak",
    "chrome_*.pak",
    "resources.pak",
    "vk_swiftshader*",
    "locales",
    "obs-virtualcam*",
    "win-dshow*",
    "obs-vst*",
    "obs-text*",
    "text-freetype2*",
    "decklink*",
    "aja*",
    "vlc-video*",
    "frontend-tools*"
)

Remove-MatchingPaths -BaseDir $obsDataPlugins -Patterns @(
    "obs-browser*",
    "obs-virtualcam*",
    "win-dshow*",
    "obs-vst*",
    "obs-text*",
    "text-freetype2*",
    "decklink*",
    "aja*",
    "vlc-video*",
    "frontend-tools*"
)

# Defensive sweep for heavy CEF binaries anywhere under obs-portable
$cefFiles = @("libcef.dll", "chrome_elf.dll", "icudtl.dat", "v8_context_snapshot.bin")
foreach ($cefName in $cefFiles) {
    $found = @(Get-ChildItem -LiteralPath $ObsDir -Filter $cefName -File -Recurse -ErrorAction SilentlyContinue)
    foreach ($f in $found) {
        Remove-Item -LiteralPath $f.FullName -Force
    }
}

# Keep only en-US.ini and zh-CN.ini locales across OBS data directories
$keepLocales = @("en-US.ini", "zh-CN.ini")
$obsDataDir = Join-Path $ObsDir "data"
if (Test-Path -LiteralPath $obsDataDir) {
    $localeDirs = @(Get-ChildItem -LiteralPath $obsDataDir -Directory -Recurse -ErrorAction SilentlyContinue | Where-Object { $_.Name -ieq "locale" })
    foreach ($locDir in $localeDirs) {
        $iniFiles = @(Get-ChildItem -LiteralPath $locDir.FullName -Filter "*.ini" -File -ErrorAction SilentlyContinue)
        foreach ($ini in $iniFiles) {
            if ($keepLocales -notcontains $ini.Name) {
                Remove-Item -LiteralPath $ini.FullName -Force
            }
        }
    }
}

# Verify critical OBS binaries & plugins remain intact
$requiredObsFiles = @(
    "bin\64bit\obs64.exe",
    "obs-plugins\64bit\obs-transitions.dll",
    "obs-plugins\64bit\obs-websocket.dll",
    "obs-plugins\64bit\win-capture.dll",
    "obs-plugins\64bit\win-wasapi.dll",
    "obs-plugins\64bit\obs-ffmpeg.dll",
    "obs-plugins\64bit\obs-x264.dll"
)
foreach ($relPath in $requiredObsFiles) {
    $full = Join-Path $ObsDir $relPath
    if (-not (Test-Path -LiteralPath $full)) {
        throw "Required OBS component missing after extraction/stripping: $full"
    }
}

# 5. Copy OBS portable templates into obs-portable/config/obs-studio/
Write-Host "[obs] Applying portable configuration templates..."
$templateMap = @(
    @{ Src = "portable_mode.txt";         Dst = "portable_mode.txt" },
    @{ Src = "global.ini";                Dst = "config\obs-studio\global.ini" },
    @{ Src = "scene-template.json";       Dst = "config\obs-studio\basic\scenes\PUBGAutoRec.json" },
    @{ Src = "obs-websocket-config.json"; Dst = "config\obs-studio\plugin_config\obs-websocket\config.json" }
)

New-Item -ItemType Directory -Path (Join-Path $ObsDir "config\obs-studio\basic\profiles\PUBGAutoRec") -Force | Out-Null

foreach ($entry in $templateMap) {
    $srcPath = Join-Path $TemplatesDir $entry.Src
    $dstPath = Join-Path $ObsDir $entry.Dst
    if (-not (Test-Path -LiteralPath $srcPath)) {
        throw "Missing OBS template file: $srcPath"
    }
    $dstParent = Split-Path -Parent $dstPath
    if (-not (Test-Path -LiteralPath $dstParent)) {
        New-Item -ItemType Directory -Path $dstParent -Force | Out-Null
    }
    Copy-Item -LiteralPath $srcPath -Destination $dstPath -Force
}

# 6. Download Gyan FFmpeg essentials and extract ONLY bin/ffmpeg.exe
$ffmpegZipCache = Join-Path $tempDir "ffmpeg-release-essentials.zip"
Invoke-CachedDownload -Url $FfmpegUrl -Destination $ffmpegZipCache -MinBytes 20MB

Write-Host "[ffmpeg] Extracting only bin/ffmpeg.exe..."
Add-Type -AssemblyName System.IO.Compression.FileSystem
$destFfmpeg = Join-Path $BinDir "ffmpeg.exe"
$zipArchive = [System.IO.Compression.ZipFile]::OpenRead($ffmpegZipCache)
try {
    $ffmpegEntry = $zipArchive.Entries | Where-Object { $_.FullName -match '(^|/)bin/ffmpeg\.exe$' } | Select-Object -First 1
    if ($null -eq $ffmpegEntry) {
        throw "Could not locate bin/ffmpeg.exe inside $ffmpegZipCache"
    }
    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($ffmpegEntry, $destFfmpeg, $true)
} finally {
    $zipArchive.Dispose()
}

if (-not (Test-Path -LiteralPath $destFfmpeg) -or (Get-Item -LiteralPath $destFfmpeg).Length -lt 10MB) {
    throw "Extracted ffmpeg.exe is missing or unexpectedly small: $destFfmpeg"
}

# 7. Compress dist-portable/* into OutputZip and enforce size sanity guard
$outputParent = Split-Path -Parent $OutputZip
if (-not [string]::IsNullOrWhiteSpace($outputParent) -and -not (Test-Path -LiteralPath $outputParent)) {
    New-Item -ItemType Directory -Path $outputParent -Force | Out-Null
}
if (Test-Path -LiteralPath $OutputZip) {
    Remove-Item -LiteralPath $OutputZip -Force
}

Write-Host "[zip] Compressing $DistDir into $OutputZip..."
Compress-Archive -Path (Join-Path $DistDir "*") -DestinationPath $OutputZip -CompressionLevel Optimal -Force

$zipSizeBytes = (Get-Item -LiteralPath $OutputZip).Length
$zipSizeMB = [math]::Round($zipSizeBytes / 1MB, 2)
Write-Host "[done] Portable package created: $OutputZip ($zipSizeMB MB)"

if ($zipSizeMB -ge $MaxZipSizeMB) {
    throw "Portable package size sanity check failed: $zipSizeMB MB >= $MaxZipSizeMB MB limit. Verify OBS browser/CEF stripping."
}
