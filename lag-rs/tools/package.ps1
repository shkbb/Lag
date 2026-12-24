# Lag (Rust) release folder + installer.
#
#   powershell -ExecutionPolicy Bypass -File lag-rs\tools\package.ps1 -Version 2.0.0 [-Out <dir>] [-NoBuild] [-Installer]
#
# 1. builds the release exe (unless -NoBuild),
# 2. assembles the publish folder the installer packs (installer\Lag.iss, /DPublishDir=<Out>),
# 3. FAILS when any runtime file is missing - the app does not crash without them, it silently loses a
#    feature (no rnnoise/std.rnnn = noise suppression quietly off; no ffmpeg\ffmpeg.exe = no editor export,
#    thumbnails or carry-over re-encode). Settings audit 2026-11-17.
# 4. with -Installer runs ISCC (Inno Setup 6) to produce installer\Output\Lag-win-Setup.exe,
# 5. with -Portable zips the folder into installer\Output\Lag-win-Portable.zip (the release's second asset),
# 6. with -Cli makes installer\Output\lag-cli-win-x64.zip: Lag in the terminal, a program of its own.
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Out = "",
    [switch]$NoBuild,
    [switch]$Installer,
    [switch]$Portable,
    [switch]$Cli
)
$ErrorActionPreference = "Stop"
$lagRs = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent $lagRs
$release = Join-Path $lagRs "target\release"
if (-not $Out) { $Out = Join-Path $repo "release-publish-rs" }

if (-not $NoBuild) {
    Push-Location $lagRs
    # rustc writes the paths of the sources into the program (for the texts of panics): without the user's folder
    $flags = "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS"
    $before = [Environment]::GetEnvironmentVariable($flags)
    [Environment]::SetEnvironmentVariable($flags, "$before --remap-path-prefix=$env:USERPROFILE=home".Trim())
    try {
        & cargo build --release -p lag-app -p lag-update -p lag-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        [Environment]::SetEnvironmentVariable($flags, $before)
        Pop-Location
    }
}

# Nothing of the person who builds gets into a package.
function Assert-NoUserFolder([string]$exe) {
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
    foreach ($path in $env:USERPROFILE, $env:USERPROFILE.Replace("\", "/")) {
        if ($text.IndexOf($path, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "$exe contains the path of this user's folder: build it with this script, without -NoBuild"
        }
    }
}

if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
New-Item -ItemType Directory -Force $Out | Out-Null

Copy-Item (Join-Path $release "Lag.exe") $Out
# shows an update while the installer runs, then starts the new Lag (crates/lag-update)
Copy-Item (Join-Path $release "LagUpdate.exe") $Out
Get-ChildItem $release -Filter *.dll | Copy-Item -Destination $Out
foreach ($sub in "ffmpeg", "rnnoise") {
    Copy-Item -Recurse (Join-Path $repo "InstantReplay\$sub") (Join-Path $Out $sub)
}
New-Item -ItemType Directory -Force (Join-Path $Out "Assets") | Out-Null
foreach ($f in "icon.ico", "save.wav", "screenshot.wav") {
    Copy-Item (Join-Path $repo "InstantReplay\Assets\$f") (Join-Path $Out "Assets")
}
Copy-Item (Join-Path $repo "LICENSE") $Out
Copy-Item (Join-Path $repo "installer\TERMS.txt") $Out
# Lag's interface is read from ui\*.slint at run time since 2.2 (themes, lag-rs/docs/spec/themes.md)
Copy-Item -Recurse (Join-Path $repo "lag-rs\crates\lag-app\ui") (Join-Path $Out "ui")

$required = @(
    "Lag.exe", "LagUpdate.exe", "libmpv-2.dll",
    "avcodec-61.dll", "avdevice-61.dll", "avfilter-10.dll", "avformat-61.dll", "avutil-59.dll",
    "postproc-58.dll", "swresample-5.dll", "swscale-8.dll",
    "ffmpeg\ffmpeg.exe", "ffmpeg\ffprobe.exe", "ffmpeg\LICENSE.txt",
    "rnnoise\std.rnnn", "rnnoise\LICENSE-rnnoise.txt",
    "Assets\save.wav", "Assets\screenshot.wav", "Assets\icon.ico", "LICENSE", "TERMS.txt",
    "ui\app.slint", "ui\globals.slint", "ui\theme\tokens.slint", "ui\hud.slint"
)
$missing = $required | Where-Object { -not (Test-Path (Join-Path $Out $_)) }
if ($missing) { throw "release folder is incomplete, missing: $($missing -join ', ')" }

# the exe must be the one just built, not a stale copy
$built = (Get-Item (Join-Path $release "Lag.exe")).LastWriteTimeUtc
$packed = (Get-Item (Join-Path $Out "Lag.exe")).LastWriteTimeUtc
if ($built -ne $packed) { throw "Lag.exe in the release folder is not the fresh build" }

# The release profile keeps line tables (readable panic backtraces / crash-dump symbolication from
# target\release\Lag.exe); the shipped copy drops them: ~105 MB -> ~29 MB. Code is unchanged, so the
# unstripped exe in target\release still symbolicates dumps of the shipped one.
$strip = @(
    (Get-Command strip.exe -ErrorAction SilentlyContinue | ForEach-Object Source),
    (Get-Command llvm-strip.exe -ErrorAction SilentlyContinue | ForEach-Object Source),
    (Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Recurse -Filter strip.exe -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName)
) | Where-Object { $_ } | Select-Object -First 1
if ($strip) {
    foreach ($exe in "Lag.exe", "LagUpdate.exe") {
        & $strip --strip-debug (Join-Path $Out $exe)
        if ($LASTEXITCODE -ne 0) { throw "strip of $exe failed ($LASTEXITCODE)" }
    }
    Write-Host "stripped debug info: $([math]::Round((Get-Item (Join-Path $Out 'Lag.exe')).Length / 1MB, 1)) MB"
} else {
    Write-Warning "strip not found: Lag.exe ships with its debug line tables (~105 MB)"
}
foreach ($exe in "Lag.exe", "LagUpdate.exe") { Assert-NoUserFolder (Join-Path $Out $exe) }
Write-Host "release folder OK: $Out ($($required.Count) required files present)"

if ($Installer) {
    $iscc = @(
        (Get-Command ISCC.exe -ErrorAction SilentlyContinue | ForEach-Object Source),
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $iscc) { throw "Inno Setup 6 (ISCC.exe) not found" }
    & $iscc (Join-Path $repo "installer\Lag.iss") "/DAppVersion=$Version" "/DPublishDir=$Out"
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }
}

if ($Portable) {
    $outDir = Join-Path $repo "installer\Output"
    New-Item -ItemType Directory -Force $outDir | Out-Null
    $zip = Join-Path $outDir "Lag-win-Portable.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path (Join-Path $Out "*") -DestinationPath $zip -CompressionLevel Optimal
    Write-Host "portable zip: $zip"
}

if ($Cli) {
    # the same FFmpeg, no window: no libmpv, no ui\
    $cliDir = "$Out-cli"
    if (Test-Path $cliDir) { Remove-Item -Recurse -Force $cliDir }
    New-Item -ItemType Directory -Force (Join-Path $cliDir "lag-cli") | Out-Null
    $folder = Join-Path $cliDir "lag-cli"
    Copy-Item (Join-Path $release "lag-cli.exe") $folder
    Get-ChildItem $Out -Filter *.dll | Where-Object Name -ne "libmpv-2.dll" | Copy-Item -Destination $folder
    foreach ($item in "rnnoise", "LICENSE", "TERMS.txt") {
        Copy-Item -Recurse (Join-Path $Out $item) (Join-Path $folder $item)
    }
    # ffmpeg.exe needs the very same DLLs: next to them, not in a folder with a second copy
    Copy-Item (Join-Path $Out "ffmpeg\*.exe") $folder
    Copy-Item (Join-Path $Out "ffmpeg\LICENSE.txt") (Join-Path $folder "LICENSE-FFmpeg.txt")
    if ($strip) {
        & $strip --strip-debug (Join-Path $folder "lag-cli.exe")
        if ($LASTEXITCODE -ne 0) { throw "strip of lag-cli.exe failed ($LASTEXITCODE)" }
    }
    Assert-NoUserFolder (Join-Path $folder "lag-cli.exe")
    # it starts from its folder and says who it is: every DLL it needs is there
    $says = & (Join-Path $folder "lag-cli.exe") version
    if ($LASTEXITCODE -ne 0 -or $says -ne "lag-cli $Version") { throw "lag-cli.exe says '$says', not 'lag-cli $Version'" }
    $outDir = Join-Path $repo "installer\Output"
    New-Item -ItemType Directory -Force $outDir | Out-Null
    $zip = Join-Path $outDir "lag-cli-win-x64.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path $folder -DestinationPath $zip -CompressionLevel Optimal
    Write-Host "terminal edition: $zip"
}
