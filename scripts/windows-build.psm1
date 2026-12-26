# Shared Windows toolchain and immutable input checks. Build tools never start
# the desktop, the service, the installer, or an existing installed tunnel.
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Target = 'x86_64-pc-windows-msvc'

function Get-PmmanClientVersion {
    param([string]$Version)
    $package = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Root 'package.json') | ConvertFrom-Json
    $configured = [string]$package.version
    if (!$Version) { $Version = $configured }
    if ($Version -cnotmatch '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?$') {
        throw 'Expected a SemVer release with an optional prerelease suffix.'
    }
    foreach ($relative in @('src-tauri\tauri.conf.json','src-tauri\tauri-update.conf.json')) {
        $metadata = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Root $relative) | ConvertFrom-Json
        if ($metadata.version -cne $configured) { throw "Version mismatch in $relative" }
    }
    foreach ($crate in @('service','client-core','src-tauri')) {
        $toml = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Root "$crate\Cargo.toml")
        if ($toml -notmatch '(?m)^version\s*=\s*"([^"]+)"' -or $Matches[1] -cne $configured) {
            throw "Version mismatch in $crate/Cargo.toml"
        }
    }
    return $Version
}

function Initialize-PmmanMsvc {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $install = if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
        & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    # Offline Build Tools layouts are not always registered with vswhere.
    if (!$install) {
        $install = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) |
            ForEach-Object { Join-Path $_ 'Microsoft Visual Studio\2022\BuildTools' } |
            Where-Object { Test-Path -LiteralPath (Join-Path $_ 'VC\Auxiliary\Build\vcvars64.bat') -PathType Leaf } |
            Select-Object -First 1
    }
    if (!$install) { throw 'Install Visual Studio x64 C++ Build Tools with a Windows SDK.' }
    $vcvars = Join-Path $install 'VC\Auxiliary\Build\vcvars64.bat'
    if (!(Test-Path -LiteralPath $vcvars -PathType Leaf)) { throw "Missing MSVC environment script: $vcvars" }
    # Import the compiler environment once. Cargo, pnpm and paths are passed
    # directly as arguments, so a checkout path with spaces remains one value.
    cmd.exe /d /s /c ('call "{0}" >nul && set' -f $vcvars) | ForEach-Object {
        if ($_ -match '^([^=]+)=(.*)$') {
            [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process')
        }
    }
    if ($LASTEXITCODE -ne 0) { throw 'MSVC environment setup failed.' }
    $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    $env:CARGO_BUILD_TARGET = $null
    $env:CARGO_TARGET_DIR = $null
    $env:TAURI_CONFIG = $null
    $env:PMMAN_CLIENT_DISPLAY_VERSION = $null
    if (!((rustc -vV) -match "host: $Target")) { throw 'Use the stable-x86_64-pc-windows-msvc Rust toolchain.' }
}

function Get-PmmanFileRecord {
    param([Parameter(Mandatory)][string]$Path)
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Required build file is missing: $Path" }
    return [ordered]@{
        name = [IO.Path]::GetFileName($Path)
        bytes = (Get-Item -LiteralPath $Path).Length
        sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

function Get-PmmanBuildIdentity {
    param([Parameter(Mandatory)][string]$Version)
    $paths = @("src-tauri\target\release\pmman-client.exe",
        "src-tauri\binaries\pmman-network-service-$Target.exe","service\target\$Target\release\pmman-network-service.exe")
    $files = @($paths | ForEach-Object { Get-PmmanFileRecord (Join-Path $Root $_) })
    if ($files[1].sha256 -ne $files[2].sha256) { throw 'The Tauri sidecar differs from the built service.' }
    # Confirm the packaged executable contains this build's complete asset keys.
    # A dev-mode binary can have correct PE metadata but depend on a local Vite server.
    $index = Join-Path $Root 'dist\index.html'
    $entry = Get-Content -Raw -Encoding UTF8 -LiteralPath $index
    $assets = @([regex]::Matches($entry, '"(/assets/[A-Za-z0-9_.-]+)"') | ForEach-Object { $_.Groups[1].Value })
    if (!($assets -match '\.js$') -or !($assets -match '\.css$')) {
        throw 'The desktop entry point is missing its production script or stylesheet.'
    }
    $image = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $Root $paths[0])))
    if ($image.Contains('127.0.0.1:1420')) { throw 'Refusing to package a Vite development URL.' }
    foreach ($key in $assets) {
        if (!$image.Contains($key)) { throw "Missing embedded production asset: $key" }
    }
    return [ordered]@{ version=$Version; target=$Target; frontend=$assets; binaries=$files }
}

function Write-PmmanBuildIdentity {
    param([Parameter(Mandatory)][string]$Version)
    $directory = Join-Path $Root 'artifacts\build'
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
    $record = Get-PmmanBuildIdentity $Version
    $content = $record | ConvertTo-Json -Depth 6
    [IO.File]::WriteAllText((Join-Path $directory 'windows.json'),$content,[Text.UTF8Encoding]::new($false))
}

function Assert-PmmanBuildIdentity {
    param([Parameter(Mandatory)][string]$Version)
    $path = Join-Path $Root 'artifacts\build\windows.json'
    if (!(Test-Path -LiteralPath $path)) { throw 'Build the requested Windows version before using -SkipBuild.' }
    $compiled = Get-Content -LiteralPath $path -Raw -Encoding UTF8 | ConvertFrom-Json
    $actual = Get-PmmanBuildIdentity $Version
    if ($compiled.version -cne $Version -or $compiled.target -cne $Target -or $compiled.binaries.Count -ne 3) {
        throw 'The built version or platform does not match the requested bundle.'
    }
    for ($i=0; $i -lt 3; $i++) {
        if ($compiled.binaries[$i].sha256 -ne $actual.binaries[$i].sha256) {
            throw 'A binary changed after the build. Rebuild before packaging.'
        }
    }
}

function Assert-PmmanBundleRole {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$Flavor,
        [Parameter(Mandatory)][string]$Version
    )
    # Tauri produces an *_x64-setup.exe for every flavor, even an update.
    # Inspect the version resource before copying it to a release directory.
    $role = @{ Full='full'; SystemWebView='system-webview'; Update='update' }[$Flavor]
    $check = @'
import { openSync, readSync, closeSync } from 'node:fs';
import { readPackageMetadata, packageHeaderBytes } from './admin/src/utils/releasePackage.mjs';
const [path, version, role] = process.argv.slice(2);
const fd = openSync(path, 'r');
try {
  const bytes = Buffer.alloc(packageHeaderBytes);
  const header = readPackageMetadata(bytes.subarray(0, readSync(fd, bytes)));
  if (!header || header.version !== version || header.role !== role) process.exitCode = 1;
} finally {
  closeSync(fd);
}
'@
    $check | node --input-type=module - $Path $Version $role
    if ($LASTEXITCODE -ne 0) { throw "NSIS package role does not match $Flavor." }
}

function New-PmmanNsisBundle {
    param(
        [Parameter(Mandatory)][ValidateSet('Full','SystemWebView','Update')][string]$Flavor,
        [Parameter(Mandatory)][string]$Version
    )
    Assert-PmmanBuildIdentity $Version
    $config = @{ version=$Version }
    if ($Flavor -eq 'Update') {
        $config = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Root 'src-tauri\tauri-update.conf.json') | ConvertFrom-Json
        $config.version = $Version
        $directory = Join-Path $Root 'artifacts\client-updates'
        $filename = "Pmman-Network-$Version-x64-update.exe"
    } else {
        $directory = Join-Path $Root 'artifacts\windows-installer'
        $suffix = ''
        if ($Flavor -eq 'SystemWebView') {
            # Tauri applies a JSON merge patch. Remove exactly the WebView2 resource.
            $config.bundle = @{
                resources = @{ '../vendor/windows/MicrosoftEdgeWebView2RuntimeInstallerX64-3676000d.exe' = $null }
                windows = @{ nsis = @{ installerHooks = 'windows/installer-hooks-no-webview2.nsh' } }
            }
            $suffix = '_no-webview2'
        }
        $filename = "Pmman Network_$Version${suffix}_x64-setup.exe"
    }
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
    $file = Join-Path $Root "artifacts\build\nsis-$Flavor.json"
    [IO.File]::WriteAllText($file, ($config | ConvertTo-Json -Depth 20), [Text.UTF8Encoding]::new($false))
    $bundle = Join-Path $Root "src-tauri\target\release\bundle\nsis\Pmman Network_${Version}_x64-setup.exe"
    $out = Join-Path $directory $filename
    Push-Location $Root
    try {
        $env:TAURI_CONFIG = $null
        $started = [DateTime]::UtcNow.AddSeconds(-2)
        # Bundle the exact binaries whose digests were checked. No second cargo
        # build, source-config rewrite or in-place executable patching.
        pnpm exec tauri bundle --bundles nsis --config $file --ci --no-binary-patching
        if ($LASTEXITCODE -ne 0) { throw "NSIS $Flavor bundle failed." }
        if (!(Test-Path -LiteralPath $bundle) -or (Get-Item -LiteralPath $bundle).LastWriteTimeUtc -lt $started) {
            throw "Missing fresh NSIS installer for $Version"
        }
        Assert-PmmanBuildIdentity $Version
        $binary = Get-Item -LiteralPath $bundle
        if ($binary.VersionInfo.ProductVersion -cne $Version -or $binary.VersionInfo.ProductName -ne 'Pmman Network') {
            throw 'Installer product or version metadata mismatch.'
        }
        Assert-PmmanBundleRole -Path $bundle -Flavor $Flavor -Version $Version
        if ($Flavor -eq 'Update' -and $binary.Length -gt 64MB) { throw 'The update exceeds the master upload limit.' }
        if ($Flavor -eq 'Full' -and $binary.Length -lt 100MB) { throw 'Full offline installer is missing its runtime payload.' }
        if ($Flavor -eq 'SystemWebView' -and $binary.Length -gt 64MB) { throw 'Unexpected WebView2 payload.' }
        Copy-Item -LiteralPath $bundle -Destination $out -Force
        $record = Get-PmmanFileRecord $out
        if ($record.sha256 -ne (Get-FileHash -LiteralPath $bundle).Hash) { throw 'Installer archive verification failed.' }
        $key = if ($Flavor -eq 'Update') { 'client_update' } else { 'windows_installer' }
        Write-Output "${key}_archive=$out"
        Write-Output "${key}_sha256=$($record.sha256)"
        Write-Output "${key}_bytes=$($record.bytes)"
        Write-Output "${key}_version=$Version"
    } finally { Pop-Location }
}

Export-ModuleMember -Function Get-PmmanClientVersion,Initialize-PmmanMsvc,Write-PmmanBuildIdentity,Assert-PmmanBuildIdentity,New-PmmanNsisBundle
