param(
    [switch]$SkipBuild,
    [switch]$ForceRuntimeDownload,
    [switch]$WithoutWebView2,
    [string]$Version = ''
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'windows-build.psm1') -Force -Scope Local
$Version = Get-PmmanClientVersion $Version
& (Join-Path $PSScriptRoot 'download-windows-runtime.ps1') -Force:$ForceRuntimeDownload -WireGuardOnly:$WithoutWebView2
if (!$SkipBuild) { & (Join-Path $PSScriptRoot 'build-client.ps1') -Version $Version }
$flavor = if ($WithoutWebView2) { 'SystemWebView' } else { 'Full' }
New-PmmanNsisBundle -Flavor $flavor -Version $Version
Write-Output "windows_installer_flavor=$flavor"
Write-Output 'windows_installer_build=passed'
