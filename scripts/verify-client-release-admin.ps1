# Destructive CRUD coverage is restricted to an explicitly disposable, seeded
# loopback beta channel. It never logs in with deployment credentials.
param(
    [Parameter(Mandatory = $true)]
    [string]$Master,
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$')]
    [string]$Version,
    [string]$ArtifactPath
)

$ErrorActionPreference = 'Stop'
if ($env:PMMAN_CLIENT_RELEASE_TEST_ISOLATED -cne '1' -or
    !$env:PMMAN_CLIENT_RELEASE_TEST_TOKEN -or !$env:PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY) {
    throw 'This test requires an isolated master, a temporary admin token and its test public key.'
}
Import-Module (Join-Path $PSScriptRoot 'client-release.psm1') -Force
Invoke-PmmanClientRelease -Request @{
    operation = 'admin-test'
    version = $Version
    channel = 'beta'
    artifact = $ArtifactPath
    master = $Master
}
