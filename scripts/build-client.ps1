param([string]$Version = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Import-Module (Join-Path $PSScriptRoot 'windows-build.psm1') -Force -Scope Local
$Version = Get-PmmanClientVersion $Version
Initialize-PmmanMsvc
$target = 'x86_64-pc-windows-msvc'
Push-Location $root
try {
    $env:PMMAN_CLIENT_VERSION = $Version
    $env:PMMAN_CLIENT_DISPLAY_VERSION = $Version
    $env:TAURI_CONFIG = @{
        version=$Version; bundle=@{resources=@()}; build=@{devUrl=$null}
        app=@{security=@{devCsp=$null}}
    } | ConvertTo-Json -Compress -Depth 5
    pnpm build
    if ($LASTEXITCODE -ne 0) { throw 'Desktop frontend build failed.' }
    cargo build --release --locked --manifest-path service\Cargo.toml --target $target
    if ($LASTEXITCODE -ne 0) { throw 'Windows service build failed.' }
    $sidecars = Join-Path $root 'src-tauri\binaries'
    New-Item -ItemType Directory -Force -Path $sidecars | Out-Null
    $service = Join-Path $root "service\target\$target\release\pmman-network-service.exe"
    Copy-Item -LiteralPath $service -Destination (Join-Path $sidecars "pmman-network-service-$target.exe") -Force
    cargo build --release --locked --manifest-path src-tauri\Cargo.toml --bin pmman-client --features custom-protocol
    if ($LASTEXITCODE -ne 0) { throw 'Windows Tauri build failed.' }
    Write-PmmanBuildIdentity $Version
    Write-Output "client_version=$Version"
    Write-Output 'client_build=passed'
} finally {
    $env:TAURI_CONFIG = $null
    $env:PMMAN_CLIENT_VERSION = $null
    $env:PMMAN_CLIENT_DISPLAY_VERSION = $null
    Pop-Location
}
