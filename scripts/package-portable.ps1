<#
.SYNOPSIS
    Assembles portable Windows x64 ZIP distributions, standalone .exe, and SHA256SUMS.txt for PUBGAutoRec.

.DESCRIPTION
    Builds one or all of the following portable Windows x64 release artifacts:
    - full:    PUBGAutoRec-<Version>-win-x64-portable-full.zip
               (PUBGAutoRec.exe + bin/ffmpeg.exe + slimmed OBS 30.2.3 + empty cache/clips/exports/plugins)
    - lite:    PUBGAutoRec-<Version>-win-x64-portable-lite.zip
               (PUBGAutoRec.exe + bin/ffmpeg.exe + empty cache/clips/exports/plugins, without obs-portable/)
    - obs:     PUBGAutoRec-obs-30.2.3-slim-win-x64.zip
               (top-level obs-portable/ directory matching full layout when extracted alongside lite)
    - plugins: PUBGAutoRec-plugins-<Version>-win-x64.zip
               (top-level plugins/ directory containing official upload plugins: webdav, pan115, bilibili, douyin-assist)
    - exe:     PUBGAutoRec-<Version>-win-x64.exe
               (standalone main executable emitted whenever 'all', 'full', or 'lite' is built, for in-app self-update)
    - SHA256SUMS.txt (lowercase SHA-256 checksums for all emitted artifacts, LF line endings, UTF-8 without BOM)

.EXAMPLE
    pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant all

.EXAMPLE
    pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant lite -OutputDir .\release

.EXAMPLE
    pwsh -File scripts/package-portable.ps1 -Variant obs

.EXAMPLE
    pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant plugins
#>

param(
    [string]$Version = "alpha0.4",
    [ValidateSet("all", "full", "lite", "obs", "plugins")]
    [string]$Variant = "all",
    [string]$OutputDir = "",
    [string]$OutputZip = "",
    [string]$ExePath = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$ObsVersion = "30.2.3"
$ObsUrl = "https://github.com/obsproject/obs-studio/releases/download/$ObsVersion/OBS-Studio-$ObsVersion-Windows.zip"
$FfmpegUrl = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip"
$MaxFullZipSizeMB = 180
$MaxLiteZipSizeMB = 95
$MaxObsZipSizeMB = 130
$MaxPluginsZipSizeMB = 25
$MinStandaloneExeSizeMB = 2
$MaxStandaloneExeSizeMB = 30

$BuildFull = ($Variant -eq "all" -or $Variant -eq "full")
$BuildLite = ($Variant -eq "all" -or $Variant -eq "lite")
$BuildObs = ($Variant -eq "all" -or $Variant -eq "obs")
$BuildPlugins = ($Variant -eq "all" -or $Variant -eq "plugins")

$NeedExe = ($BuildFull -or $BuildLite)
$NeedFfmpeg = ($BuildFull -or $BuildLite)
$NeedObs = ($BuildFull -or $BuildObs)
$NeedVersion = ($BuildFull -or $BuildLite -or $BuildPlugins)

if ($NeedVersion -and [string]::IsNullOrWhiteSpace($Version)) {
    throw "-Version cannot be empty when packaging 'all', 'full', 'lite', or 'plugins'."
}

if (-not [string]::IsNullOrWhiteSpace($OutputZip) -and $Variant -eq "all") {
    throw "-OutputZip can only be used with a single variant ('full', 'lite', 'obs', or 'plugins'). Use -OutputDir with -Variant all."
}

function Resolve-AbsolutePath {
    param(
        [Parameter(Mandatory = $true)][string]$PathValue,
        [Parameter(Mandatory = $true)][string]$BaseDir
    )

    if ([System.IO.Path]::IsPathRooted($PathValue)) {
        return [System.IO.Path]::GetFullPath($PathValue)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $BaseDir $PathValue))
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

function Find-ReleaseExecutable {
    param(
        [string]$RequestedPath,
        [Parameter(Mandatory = $true)][string]$RepoRootPath,
        [Parameter(Mandatory = $true)][string]$BaseDir
    )

    $resolved = $RequestedPath
    if ([string]::IsNullOrWhiteSpace($resolved)) {
        $candidates = @(
            (Join-Path $RepoRootPath "target\release\pubgautorec.exe"),
            (Join-Path $RepoRootPath "src-tauri\target\release\pubgautorec.exe"),
            (Join-Path $RepoRootPath "target\release\PUBGAutoRec.exe"),
            (Join-Path $RepoRootPath "src-tauri\target\release\PUBGAutoRec.exe")
        )
        foreach ($candidate in $candidates) {
            if (Test-Path -LiteralPath $candidate) {
                $resolved = $candidate
                break
            }
        }
    } else {
        $resolved = Resolve-AbsolutePath -PathValue $resolved -BaseDir $BaseDir
    }

    if ([string]::IsNullOrWhiteSpace($resolved) -or -not (Test-Path -LiteralPath $resolved)) {
        throw "Could not find compiled PUBGAutoRec release executable. Checked target/release/pubgautorec.exe and src-tauri/target/release/pubgautorec.exe. Build first with: pnpm exec tauri build --no-bundle"
    }

    return $resolved
}

function Initialize-AppStageDirectory {
    param(
        [Parameter(Mandatory = $true)][string]$StageDir,
        [Parameter(Mandatory = $true)][string]$SourceExePath
    )

    if (Test-Path -LiteralPath $StageDir) {
        Remove-Item -LiteralPath $StageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $StageDir -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "bin") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "cache") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "clips") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "exports") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "plugins") -Force | Out-Null

    Copy-Item -LiteralPath $SourceExePath -Destination (Join-Path $StageDir "PUBGAutoRec.exe") -Force
}

function Find-PluginExecutable {
    param(
        [Parameter(Mandatory = $true)][string]$BinaryName,
        [Parameter(Mandatory = $true)][string]$RepoRootPath
    )

    $candidates = @(
        (Join-Path $RepoRootPath "target\release\$BinaryName"),
        (Join-Path $RepoRootPath "src-tauri\target\release\$BinaryName")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            return $candidate
        }
    }

    throw "Could not find compiled plugin release executable '$BinaryName'. Checked target\release\$BinaryName and src-tauri\target\release\$BinaryName. Build first with: cargo build --release -p webdav-uploader -p pan115-uploader -p bilibili-uploader -p douyin-assist"
}

function Install-OfficialPlugins {
    param(
        [Parameter(Mandatory = $true)][string]$TargetPluginsDir,
        [Parameter(Mandatory = $true)][string]$RepoRootPath,
        [Parameter(Mandatory = $true)][hashtable[]]$Plugins
    )

    if (Test-Path -LiteralPath $TargetPluginsDir) {
        Remove-Item -LiteralPath $TargetPluginsDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $TargetPluginsDir -Force | Out-Null

    foreach ($plugin in $Plugins) {
        $pluginId = [string]$plugin.Id
        $binName = [string]$plugin.Bin
        $manifestRel = [string]$plugin.Manifest

        $manifestSrc = Join-Path $RepoRootPath $manifestRel
        if (-not (Test-Path -LiteralPath $manifestSrc)) {
            throw "Missing official plugin manifest for '$pluginId': $manifestSrc"
        }

        try {
            $manifestObj = Get-Content -LiteralPath $manifestSrc -Raw -Encoding utf8 | ConvertFrom-Json
        } catch {
            throw "Invalid JSON in official plugin manifest '$manifestSrc': $_"
        }
        if ($null -eq $manifestObj -or $null -eq $manifestObj.PSObject.Properties["id"] -or $manifestObj.id -ne $pluginId) {
            throw "Plugin manifest id mismatch in '$manifestSrc': expected '$pluginId'."
        }

        $binSrc = Find-PluginExecutable -BinaryName $binName -RepoRootPath $RepoRootPath
        $pluginDestDir = Join-Path $TargetPluginsDir $pluginId
        New-Item -ItemType Directory -Path $pluginDestDir -Force | Out-Null

        Copy-Item -LiteralPath $manifestSrc -Destination (Join-Path $pluginDestDir "plugin.json") -Force
        Copy-Item -LiteralPath $binSrc -Destination (Join-Path $pluginDestDir $binName) -Force

        $binSizeMB = [math]::Round((Get-Item -LiteralPath $binSrc).Length / 1MB, 2)
        Write-Host "[plugins] Staged $pluginId ($binName, $binSizeMB MB)"
    }
}

function Install-SlimObs {
    param(
        [Parameter(Mandatory = $true)][string]$TargetObsDir,
        [Parameter(Mandatory = $true)][string]$DownloadTempDir,
        [Parameter(Mandatory = $true)][string]$TemplatesSourceDir,
        [Parameter(Mandatory = $true)][string]$ObsVer,
        [Parameter(Mandatory = $true)][string]$ObsDownloadUrl
    )

    if (Test-Path -LiteralPath $TargetObsDir) {
        Remove-Item -LiteralPath $TargetObsDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $TargetObsDir -Force | Out-Null

    $obsZipCache = Join-Path $DownloadTempDir "OBS-Studio-$ObsVer-Windows.zip"
    Invoke-CachedDownload -Url $ObsDownloadUrl -Destination $obsZipCache -MinBytes 50MB

    Write-Host "[obs] Extracting OBS Studio $ObsVer into $TargetObsDir..."
    Expand-Archive -LiteralPath $obsZipCache -DestinationPath $TargetObsDir -Force

    # Handle archive with an unexpected single top-level wrapper folder
    $obsExeCheck = Join-Path $TargetObsDir "bin\64bit\obs64.exe"
    if (-not (Test-Path -LiteralPath $obsExeCheck)) {
        $subDirs = @(Get-ChildItem -LiteralPath $TargetObsDir -Directory)
        if ($subDirs.Count -eq 1 -and (Test-Path -LiteralPath (Join-Path $subDirs[0].FullName "bin\64bit\obs64.exe"))) {
            $nestedRoot = $subDirs[0].FullName
            foreach ($entry in @(Get-ChildItem -LiteralPath $nestedRoot -Force)) {
                Move-Item -LiteralPath $entry.FullName -Destination $TargetObsDir -Force
            }
            Remove-Item -LiteralPath $nestedRoot -Recurse -Force
        }
    }

    # Strip heavy unused OBS components (CEF browser, virtualcam, dshow, vst, text, unused locales)
    # Note: obs-transitions.dll MUST be retained because OBS 30.2.3 renders the active scene through
    # output channel 0's transition (Cut/Fade); removing it causes a permanent black screen / no audio.
    Write-Host "[obs] Stripping heavy unneeded plugins, CEF browser runtime, and extra locales..."
    $obsPlugins64 = Join-Path $TargetObsDir "obs-plugins\64bit"
    $obsDataPlugins = Join-Path $TargetObsDir "data\obs-plugins"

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
        $found = @(Get-ChildItem -LiteralPath $TargetObsDir -Filter $cefName -File -Recurse -ErrorAction SilentlyContinue)
        foreach ($f in $found) {
            Remove-Item -LiteralPath $f.FullName -Force
        }
    }

    # Keep only en-US.ini and zh-CN.ini locales across OBS data directories
    $keepLocales = @("en-US.ini", "zh-CN.ini")
    $obsDataDir = Join-Path $TargetObsDir "data"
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

    # Verify critical OBS binaries, WGC runtime, hardware encoder probes, plugins, and win-capture hooks remain intact
    $requiredObsFiles = @(
        "bin\64bit\obs64.exe",
        "bin\64bit\libobs-winrt.dll",
        "bin\64bit\obs-nvenc-test.exe",
        "bin\64bit\obs-amf-test.exe",
        "bin\64bit\obs-qsv-test.exe",
        "obs-plugins\64bit\obs-transitions.dll",
        "obs-plugins\64bit\obs-websocket.dll",
        "obs-plugins\64bit\win-capture.dll",
        "obs-plugins\64bit\win-wasapi.dll",
        "obs-plugins\64bit\obs-ffmpeg.dll",
        "obs-plugins\64bit\obs-x264.dll",
        "data\obs-plugins\win-capture\graphics-hook64.dll",
        "data\obs-plugins\win-capture\inject-helper64.exe",
        "data\obs-plugins\win-capture\get-graphics-offsets64.exe"
    )
    foreach ($relPath in $requiredObsFiles) {
        $full = Join-Path $TargetObsDir $relPath
        if (-not (Test-Path -LiteralPath $full)) {
            throw "Required OBS component missing after extraction/stripping: $full"
        }
    }

    # Copy OBS portable templates into obs-portable/config/obs-studio/
    Write-Host "[obs] Applying portable configuration templates..."
    $templateMap = @(
        @{ Src = "portable_mode.txt";         Dst = "portable_mode.txt" },
        @{ Src = "global.ini";                Dst = "config\obs-studio\global.ini" },
        @{ Src = "scene-template.json";       Dst = "config\obs-studio\basic\scenes\PUBGAutoRec.json" },
        @{ Src = "obs-websocket-config.json"; Dst = "config\obs-studio\plugin_config\obs-websocket\config.json" }
    )

    New-Item -ItemType Directory -Path (Join-Path $TargetObsDir "config\obs-studio\basic\profiles\PUBGAutoRec") -Force | Out-Null

    foreach ($entry in $templateMap) {
        $srcPath = Join-Path $TemplatesSourceDir $entry.Src
        $dstPath = Join-Path $TargetObsDir $entry.Dst
        if (-not (Test-Path -LiteralPath $srcPath)) {
            throw "Missing OBS template file: $srcPath"
        }
        $dstParent = Split-Path -Parent $dstPath
        if (-not (Test-Path -LiteralPath $dstParent)) {
            New-Item -ItemType Directory -Path $dstParent -Force | Out-Null
        }
        Copy-Item -LiteralPath $srcPath -Destination $dstPath -Force
    }
}

function Extract-SingleFfmpeg {
    param(
        [Parameter(Mandatory = $true)][string]$DestFfmpegPath,
        [Parameter(Mandatory = $true)][string]$DownloadTempDir,
        [Parameter(Mandatory = $true)][string]$FfmpegDownloadUrl
    )

    $ffmpegZipCache = Join-Path $DownloadTempDir "ffmpeg-release-essentials.zip"
    Invoke-CachedDownload -Url $FfmpegDownloadUrl -Destination $ffmpegZipCache -MinBytes 20MB

    $destParent = Split-Path -Parent $DestFfmpegPath
    if (-not [string]::IsNullOrWhiteSpace($destParent) -and -not (Test-Path -LiteralPath $destParent)) {
        New-Item -ItemType Directory -Path $destParent -Force | Out-Null
    }

    Write-Host "[ffmpeg] Extracting only bin/ffmpeg.exe..."
    $zipArchive = [System.IO.Compression.ZipFile]::OpenRead($ffmpegZipCache)
    try {
        $ffmpegEntry = $zipArchive.Entries | Where-Object { $_.FullName -match '(^|/)bin/ffmpeg\.exe$' } | Select-Object -First 1
        if ($null -eq $ffmpegEntry) {
            throw "Could not locate bin/ffmpeg.exe inside $ffmpegZipCache"
        }
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($ffmpegEntry, $DestFfmpegPath, $true)
    } finally {
        $zipArchive.Dispose()
    }

    if (-not (Test-Path -LiteralPath $DestFfmpegPath) -or (Get-Item -LiteralPath $DestFfmpegPath).Length -lt 10MB) {
        throw "Extracted ffmpeg.exe is missing or unexpectedly small: $DestFfmpegPath"
    }
}

function New-PortableZip {
    param(
        [Parameter(Mandatory = $true)][string]$SourceDir,
        [Parameter(Mandatory = $true)][string]$ZipPath,
        [Parameter(Mandatory = $true)][bool]$IncludeBaseDir,
        [Parameter(Mandatory = $true)][int]$MaxSizeMB,
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][string[]]$RequiredEntries,
        [string]$RequiredPrefix = "",
        [string[]]$ForbiddenPrefixes = @(),
        [string[]]$EmptyDirectories = @()
    )

    $resolvedSource = (Resolve-Path -LiteralPath $SourceDir).Path.TrimEnd('\', '/')
    $resolvedZip = [System.IO.Path]::GetFullPath($ZipPath)

    if ($resolvedZip.StartsWith($resolvedSource + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "[$Label] Destination ZIP cannot be placed inside its own staging directory: $resolvedZip"
    }

    $outputParent = Split-Path -Parent $resolvedZip
    if (-not [string]::IsNullOrWhiteSpace($outputParent) -and -not (Test-Path -LiteralPath $outputParent)) {
        New-Item -ItemType Directory -Path $outputParent -Force | Out-Null
    }
    if (Test-Path -LiteralPath $resolvedZip) {
        Remove-Item -LiteralPath $resolvedZip -Force
    }

    Write-Host "[zip] [$Label] Compressing $resolvedSource (includeBaseDir=$IncludeBaseDir) -> $resolvedZip..."
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $resolvedSource,
        $resolvedZip,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $IncludeBaseDir
    )

    # Verify archive structure (preserves empty dirs and expected top-level layout)
    $verifyArchive = [System.IO.Compression.ZipFile]::OpenRead($resolvedZip)
    try {
        $entrySet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in $verifyArchive.Entries) {
            $normalized = $entry.FullName -replace '\\', '/'
            [void]$entrySet.Add($normalized)
            if (-not [string]::IsNullOrEmpty($RequiredPrefix) -and -not $normalized.StartsWith($RequiredPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "[$Label] Unexpected ZIP entry outside '$RequiredPrefix': $normalized"
            }
            foreach ($forbidden in $ForbiddenPrefixes) {
                if ($normalized.StartsWith($forbidden, [System.StringComparison]::OrdinalIgnoreCase)) {
                    throw "[$Label] Forbidden ZIP entry found ('$forbidden'): $normalized"
                }
            }
            foreach ($emptyDir in $EmptyDirectories) {
                if ($normalized.StartsWith($emptyDir, [System.StringComparison]::OrdinalIgnoreCase) -and -not $normalized.Equals($emptyDir, [System.StringComparison]::OrdinalIgnoreCase)) {
                    throw "[$Label] Directory '$emptyDir' must remain empty (zero-bloat guard), found unexpected entry: $normalized"
                }
            }
        }
        foreach ($requiredEntry in $RequiredEntries) {
            if (-not $entrySet.Contains($requiredEntry)) {
                throw "[$Label] Required entry missing from ZIP archive: $requiredEntry"
            }
        }
    } finally {
        $verifyArchive.Dispose()
    }

    $zipSizeBytes = (Get-Item -LiteralPath $resolvedZip).Length
    $zipSizeMB = [math]::Round($zipSizeBytes / 1MB, 2)
    $maxSizeBytes = [long]$MaxSizeMB * 1MB
    Write-Host "[done] [$Label] Package created: $resolvedZip ($zipSizeMB MB)"

    if ($zipSizeBytes -gt $maxSizeBytes) {
        throw "[$Label] Package size sanity check failed: $zipSizeMB MB ($zipSizeBytes bytes) > $MaxSizeMB MB limit. Verify bundle contents and stripping."
    }
}

function Write-Sha256Sums {
    param(
        [Alias("ZipPaths")]
        [Parameter(Mandatory = $true)][string[]]$ArtifactPaths,
        [Parameter(Mandatory = $true)][string]$ChecksumPath
    )

    $checksumLines = [System.Collections.Generic.List[string]]::new()
    foreach ($artifactPath in $ArtifactPaths) {
        $hash = (Get-FileHash -LiteralPath $artifactPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $fileName = [System.IO.Path]::GetFileName($artifactPath)
        $checksumLines.Add("$hash  $fileName")
    }

    $checksumParent = Split-Path -Parent $ChecksumPath
    if (-not [string]::IsNullOrWhiteSpace($checksumParent) -and -not (Test-Path -LiteralPath $checksumParent)) {
        New-Item -ItemType Directory -Path $checksumParent -Force | Out-Null
    }

    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
    $content = ($checksumLines.ToArray() -join "`n") + "`n"
    [System.IO.File]::WriteAllText($ChecksumPath, $content, $utf8NoBom)
    Write-Host "[done] Checksums written: $ChecksumPath ($($checksumLines.Count) entries)"
}

# 1. Resolve workspace, staging, and output paths
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$StageRoot = Join-Path $RepoRoot "dist-portable"
$DistFullDir = Join-Path $StageRoot "dist-portable-full"
$DistLiteDir = Join-Path $StageRoot "dist-portable-lite"
$DistObsStageDir = Join-Path $StageRoot "dist-portable-obs"
$DistPluginsStageDir = Join-Path $StageRoot "dist-portable-plugins"
$TemplatesDir = Join-Path $RepoRoot "obs-templates"
$TempDir = if (-not [string]::IsNullOrWhiteSpace($env:TEMP)) { $env:TEMP } else { [System.IO.Path]::GetTempPath() }
$CurrentDir = (Get-Location).Path

$OfficialPlugins = @(
    @{ Id = "webdav";        Bin = "webdav-uploader.exe";   Manifest = "plugins\webdav\plugin.json" },
    @{ Id = "pan115";        Bin = "pan115-uploader.exe";   Manifest = "plugins\pan115\plugin.json" },
    @{ Id = "bilibili";      Bin = "bilibili-uploader.exe"; Manifest = "plugins\bilibili\plugin.json" },
    @{ Id = "douyin-assist"; Bin = "douyin-assist.exe";     Manifest = "plugins\douyin-assist\plugin.json" }
)

$ResolvedOutputZip = ""
if (-not [string]::IsNullOrWhiteSpace($OutputZip)) {
    $ResolvedOutputZip = Resolve-AbsolutePath -PathValue $OutputZip -BaseDir $CurrentDir
}

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    if (-not [string]::IsNullOrWhiteSpace($ResolvedOutputZip)) {
        $zipParent = Split-Path -Parent $ResolvedOutputZip
        $OutputDir = if (-not [string]::IsNullOrWhiteSpace($zipParent)) { $zipParent } else { $RepoRoot }
    } else {
        $OutputDir = $RepoRoot
    }
} else {
    $OutputDir = Resolve-AbsolutePath -PathValue $OutputDir -BaseDir $CurrentDir
}

if (-not (Test-Path -LiteralPath $OutputDir)) {
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
}

$FullZipPath = if ($BuildFull -and -not [string]::IsNullOrWhiteSpace($ResolvedOutputZip)) {
    $ResolvedOutputZip
} else {
    Join-Path $OutputDir "PUBGAutoRec-$Version-win-x64-portable-full.zip"
}

$LiteZipPath = if ($BuildLite -and -not [string]::IsNullOrWhiteSpace($ResolvedOutputZip)) {
    $ResolvedOutputZip
} else {
    Join-Path $OutputDir "PUBGAutoRec-$Version-win-x64-portable-lite.zip"
}

$ObsZipPath = if ($BuildObs -and -not [string]::IsNullOrWhiteSpace($ResolvedOutputZip)) {
    $ResolvedOutputZip
} else {
    Join-Path $OutputDir "PUBGAutoRec-obs-$ObsVersion-slim-win-x64.zip"
}

$PluginsZipPath = if ($BuildPlugins -and -not [string]::IsNullOrWhiteSpace($ResolvedOutputZip)) {
    $ResolvedOutputZip
} else {
    Join-Path $OutputDir "PUBGAutoRec-plugins-$Version-win-x64.zip"
}

$StandaloneExePath = Join-Path $OutputDir "PUBGAutoRec-$Version-win-x64.exe"

# 2. Locate compiled PUBGAutoRec release executable (only when building all/full/lite)
$ResolvedExePath = ""
if ($NeedExe) {
    $ResolvedExePath = Find-ReleaseExecutable -RequestedPath $ExePath -RepoRootPath $RepoRoot -BaseDir $CurrentDir
}

Write-Host "[packager] Variant:    $Variant"
Write-Host "[packager] Version:    $Version"
Write-Host "[packager] Output Dir: $OutputDir"
if ($NeedExe) {
    Write-Host "[packager] Executable: $ResolvedExePath"
}
if ($BuildPlugins) {
    Write-Host "[packager] Plugins:    $(($OfficialPlugins | ForEach-Object { $_.Id }) -join ', ')"
}

# 3. Prepare clean staging directories
if ($Variant -eq "all" -and (Test-Path -LiteralPath $StageRoot)) {
    Remove-Item -LiteralPath $StageRoot -Recurse -Force
}

if ($BuildFull) {
    Initialize-AppStageDirectory -StageDir $DistFullDir -SourceExePath $ResolvedExePath
}
if ($BuildLite) {
    Initialize-AppStageDirectory -StageDir $DistLiteDir -SourceExePath $ResolvedExePath
}

# 4. Extract Gyan FFmpeg bin/ffmpeg.exe ONCE (only when building full/lite)
if ($NeedFfmpeg) {
    if ($BuildFull) {
        $fullFfmpeg = Join-Path $DistFullDir "bin\ffmpeg.exe"
        Extract-SingleFfmpeg -DestFfmpegPath $fullFfmpeg -DownloadTempDir $TempDir -FfmpegDownloadUrl $FfmpegUrl
        if ($BuildLite) {
            Copy-Item -LiteralPath $fullFfmpeg -Destination (Join-Path $DistLiteDir "bin\ffmpeg.exe") -Force
        }
    } elseif ($BuildLite) {
        $liteFfmpeg = Join-Path $DistLiteDir "bin\ffmpeg.exe"
        Extract-SingleFfmpeg -DestFfmpegPath $liteFfmpeg -DownloadTempDir $TempDir -FfmpegDownloadUrl $FfmpegUrl
    }
}

# 5. Prepare slimmed OBS 30.2.3 portable runtime ONCE (only when building full/obs)
$ObsDir = ""
if ($NeedObs) {
    if ($BuildFull) {
        $ObsDir = Join-Path $DistFullDir "obs-portable"
    } else {
        if (Test-Path -LiteralPath $DistObsStageDir) {
            Remove-Item -LiteralPath $DistObsStageDir -Recurse -Force
        }
        $ObsDir = Join-Path $DistObsStageDir "obs-portable"
    }

    Install-SlimObs `
        -TargetObsDir $ObsDir `
        -DownloadTempDir $TempDir `
        -TemplatesSourceDir $TemplatesDir `
        -ObsVer $ObsVersion `
        -ObsDownloadUrl $ObsUrl
}

# 5b. Stage official upload plugins (only when building all/plugins)
$PluginsStageDir = ""
if ($BuildPlugins) {
    if (Test-Path -LiteralPath $DistPluginsStageDir) {
        Remove-Item -LiteralPath $DistPluginsStageDir -Recurse -Force
    }
    $PluginsStageDir = Join-Path $DistPluginsStageDir "plugins"

    Install-OfficialPlugins `
        -TargetPluginsDir $PluginsStageDir `
        -RepoRootPath $RepoRoot `
        -Plugins $OfficialPlugins
}

# 6. Build requested ZIP packages and enforce structure + size sanity guards
$obsRequiredEntries = @(
    "obs-portable/portable_mode.txt",
    "obs-portable/bin/64bit/obs64.exe",
    "obs-portable/bin/64bit/libobs-winrt.dll",
    "obs-portable/bin/64bit/obs-nvenc-test.exe",
    "obs-portable/bin/64bit/obs-amf-test.exe",
    "obs-portable/bin/64bit/obs-qsv-test.exe",
    "obs-portable/obs-plugins/64bit/obs-transitions.dll",
    "obs-portable/obs-plugins/64bit/obs-websocket.dll",
    "obs-portable/data/obs-plugins/win-capture/graphics-hook64.dll",
    "obs-portable/data/obs-plugins/win-capture/inject-helper64.exe",
    "obs-portable/data/obs-plugins/win-capture/get-graphics-offsets64.exe",
    "obs-portable/config/obs-studio/global.ini",
    "obs-portable/config/obs-studio/basic/scenes/PUBGAutoRec.json",
    "obs-portable/config/obs-studio/plugin_config/obs-websocket/config.json",
    "obs-portable/config/obs-studio/basic/profiles/PUBGAutoRec/"
)

$liteRequiredEntries = @(
    "PUBGAutoRec.exe",
    "bin/ffmpeg.exe",
    "cache/",
    "clips/",
    "exports/",
    "plugins/"
)

$fullRequiredEntries = $liteRequiredEntries + $obsRequiredEntries

$pluginsRequiredEntries = @(
    "plugins/webdav/plugin.json",
    "plugins/webdav/webdav-uploader.exe",
    "plugins/pan115/plugin.json",
    "plugins/pan115/pan115-uploader.exe",
    "plugins/bilibili/plugin.json",
    "plugins/bilibili/bilibili-uploader.exe",
    "plugins/douyin-assist/plugin.json",
    "plugins/douyin-assist/douyin-assist.exe"
)

$producedArtifacts = [System.Collections.Generic.List[string]]::new()

if ($BuildFull) {
    New-PortableZip `
        -SourceDir $DistFullDir `
        -ZipPath $FullZipPath `
        -IncludeBaseDir $false `
        -MaxSizeMB $MaxFullZipSizeMB `
        -Label "full" `
        -RequiredEntries $fullRequiredEntries `
        -EmptyDirectories @("plugins/")
    $producedArtifacts.Add($FullZipPath)
}

if ($BuildLite) {
    New-PortableZip `
        -SourceDir $DistLiteDir `
        -ZipPath $LiteZipPath `
        -IncludeBaseDir $false `
        -MaxSizeMB $MaxLiteZipSizeMB `
        -Label "lite" `
        -RequiredEntries $liteRequiredEntries `
        -ForbiddenPrefixes @("obs-portable/") `
        -EmptyDirectories @("plugins/")
    $producedArtifacts.Add($LiteZipPath)
}

if ($BuildObs) {
    New-PortableZip `
        -SourceDir $ObsDir `
        -ZipPath $ObsZipPath `
        -IncludeBaseDir $true `
        -MaxSizeMB $MaxObsZipSizeMB `
        -Label "obs" `
        -RequiredEntries $obsRequiredEntries `
        -RequiredPrefix "obs-portable/"
    $producedArtifacts.Add($ObsZipPath)
}

if ($BuildPlugins) {
    New-PortableZip `
        -SourceDir $PluginsStageDir `
        -ZipPath $PluginsZipPath `
        -IncludeBaseDir $true `
        -MaxSizeMB $MaxPluginsZipSizeMB `
        -Label "plugins" `
        -RequiredEntries $pluginsRequiredEntries `
        -RequiredPrefix "plugins/"
    $producedArtifacts.Add($PluginsZipPath)
}

# 6b. Emit standalone .exe for Approach A in-app self-updater (whenever building all/full/lite)
if ($NeedExe) {
    $resolvedSrcExe = [System.IO.Path]::GetFullPath($ResolvedExePath)
    $resolvedDstExe = [System.IO.Path]::GetFullPath($StandaloneExePath)
    if (-not [string]::Equals($resolvedSrcExe, $resolvedDstExe, [System.StringComparison]::OrdinalIgnoreCase)) {
        Copy-Item -LiteralPath $ResolvedExePath -Destination $StandaloneExePath -Force
    }
    if (-not (Test-Path -LiteralPath $StandaloneExePath)) {
        throw "[exe] Standalone executable missing after copy: $StandaloneExePath"
    }
    $exeSizeBytes = (Get-Item -LiteralPath $StandaloneExePath).Length
    $exeSizeMB = [math]::Round($exeSizeBytes / 1MB, 2)
    $minExeBytes = [long]$MinStandaloneExeSizeMB * 1MB
    $maxExeBytes = [long]$MaxStandaloneExeSizeMB * 1MB
    Write-Host "[done] [exe] Standalone executable created: $StandaloneExePath ($exeSizeMB MB)"
    if ($exeSizeBytes -lt $minExeBytes -or $exeSizeBytes -gt $maxExeBytes) {
        throw "[exe] Standalone executable size sanity check failed: $exeSizeMB MB ($exeSizeBytes bytes) outside allowed [$MinStandaloneExeSizeMB MB, $MaxStandaloneExeSizeMB MB] range."
    }
    $producedArtifacts.Add($StandaloneExePath)
}

# 7. Write SHA256SUMS.txt (lowercase sha256, two spaces, filename, LF, UTF-8 no BOM)
$ChecksumPath = Join-Path $OutputDir "SHA256SUMS.txt"
Write-Sha256Sums -ArtifactPaths $producedArtifacts.ToArray() -ChecksumPath $ChecksumPath
