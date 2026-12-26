param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$')]
    [string]$Version,
    [switch]$SkipTests
)
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'build-server-release.ps1') -Version $Version -SkipTests:$SkipTests -ImageOnly
