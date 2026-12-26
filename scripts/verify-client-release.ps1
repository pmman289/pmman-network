param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$')]
    [string]$Version,
    [ValidateSet('stable', 'beta')][string]$Channel = 'stable',
    [string]$Master = 'https://network.pmman.tech',
    [string]$ArtifactPath
)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'client-release.psm1') -Force
Invoke-PmmanClientRelease -Request @{
    operation = 'verify'
    version = $Version
    channel = $Channel.ToLowerInvariant()
    artifact = $ArtifactPath
    master = $Master
}
