param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$')]
    [string]$Version,
    [ValidateSet('stable', 'beta')][string]$Channel = 'stable',
    [string]$ArtifactPath,
    [string]$Master = 'https://network.pmman.tech',
    [string]$CredentialPath,
    [string]$MinSupportedVersion = '0.0.1-alpha',
    [string]$MandatoryAfter,
    [string[]]$ReleaseNotes = @('客户端更新，修复问题并改进稳定性。'),
    [switch]$Edit,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'client-release.psm1') -Force
Invoke-PmmanClientRelease -Request @{
    operation = 'publish'
    version = $Version
    channel = $Channel.ToLowerInvariant()
    artifact = $ArtifactPath
    master = $Master
    credentialPath = $CredentialPath
    minSupportedVersion = $MinSupportedVersion
    mandatoryAfter = $MandatoryAfter
    releaseNotes = @($ReleaseNotes)
    edit = [bool]$Edit
    dryRun = [bool]$DryRun
}
