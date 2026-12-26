param([string]$Version = '', [switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'windows-build.psm1') -Force -Scope Local
$Version = Get-PmmanClientVersion $Version
if (!$SkipBuild) { & (Join-Path $PSScriptRoot 'build-client.ps1') -Version $Version }
New-PmmanNsisBundle -Flavor Update -Version $Version
Write-Output 'client_update_package=passed'
