param([string]$ClientPath)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'windows-acceptance.psm1') -Force -Scope Local
Assert-PmmanAcceptanceGuest

$wireguardCli = Join-Path $env:ProgramFiles 'WireGuard\wg.exe'
$wireguardApp = Join-Path $env:ProgramFiles 'WireGuard\wireguard.exe'
$webviewRoots = @(
    (Join-Path $env:ProgramFiles 'Microsoft\EdgeWebView\Application'),
    (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft\EdgeWebView\Application'),
    (Join-Path $env:LOCALAPPDATA 'Microsoft\EdgeWebView\Application')
)

if (!(Test-Path $wireguardCli)) { throw "WireGuard CLI missing: $wireguardCli" }
if (!(Test-Path $wireguardApp)) { throw "WireGuard application missing: $wireguardApp" }
$webview = $webviewRoots | Where-Object { Test-Path (Join-Path $_ '*\msedgewebview2.exe') } | Select-Object -First 1
if (!$webview) { throw 'Microsoft Edge WebView2 Runtime is not installed' }

$wgVersion = & $wireguardCli --version 2>&1
if ($LASTEXITCODE) { throw 'WireGuard version check failed.' }
if ($ClientPath) {
    $client = Get-Item -LiteralPath $ClientPath
    if ($client.Name -ine 'pmman-client.exe' -or ($client.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected the packaged client executable.'
    }
    $loader = Start-Process -FilePath $client.FullName -ArgumentList '--check-webview2' -PassThru -WindowStyle Hidden
    if (!$loader.WaitForExit(30000) -or $loader.ExitCode -ne 0) { throw 'WebView2 loader unavailable.' }
    Write-Output 'webview2_loader=passed'
}
Write-Output "wireguard_cli=$wireguardCli"
Write-Output "wireguard_version=$wgVersion"
Write-Output "wireguard_app=$wireguardApp"
Write-Output "webview2_root=$webview"
Write-Output 'windows_prerequisites=passed'
