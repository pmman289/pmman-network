param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$')]
    [string]$Version,
    [switch]$SkipTests,
    [switch]$SkipBuild,
    [switch]$Upgrade
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# Compatibility entry point for the first txgz installation. New releases
# should call build-server-release.ps1 and publish-server-release-txgz.ps1
# separately so CI can retain and promote an immutable artifact.
if (!$SkipBuild) {
    & (Join-Path $PSScriptRoot 'build-server-release.ps1') -Version $Version -SkipTests:$SkipTests
    if ($LASTEXITCODE -ne 0) { throw 'Local server release build failed.' }
}
if ($Upgrade) {
    # An existing installation must pass the live volume and schema guards.
    # Never stage bootstrap credentials or a private key on this path.
    & (Join-Path $PSScriptRoot 'publish-server-release-txgz.ps1') -Version $Version
    if ($LASTEXITCODE -ne 0) { throw 'Server upgrade failed.' }
    return
}
& (Join-Path $PSScriptRoot 'publish-server-release-txgz.ps1') -Version $Version -Bootstrap
if ($LASTEXITCODE -ne 0) { throw 'Server release publication failed.' }

# The bootstrap publisher fetches missing credentials once and preserves an
# existing local acceptance profile. Refresh nonsecret deployment metadata only.
$privateDir = [System.IO.Path]::GetFullPath((Join-Path $root 'artifacts'))
New-Item -ItemType Directory -Force -Path $privateDir | Out-Null
$destination = Join-Path $privateDir 'txgz-deployment.json'
$temporary = Join-Path $privateDir ("txgz-deployment-{0}.tmp" -f [Guid]::NewGuid().ToString('N'))
try {
    scp -4 -q -o BatchMode=yes 'txgz:/opt/pmman-network-dev/deployment.json' $temporary
    if ($LASTEXITCODE -ne 0) { throw 'Failed to download deployment metadata.' }
    $metadata = Get-Content -LiteralPath $temporary -Raw -Encoding UTF8 | ConvertFrom-Json
    if (!$metadata.master -or !$metadata.backend) { throw 'Incomplete deployment metadata.' }
    if (Test-Path -LiteralPath $destination -PathType Leaf) {
        [System.IO.File]::Replace($temporary, $destination, $null)
    } else {
        [System.IO.File]::Move($temporary, $destination)
    }
} finally {
    if (Test-Path -LiteralPath $temporary -PathType Leaf) { Remove-Item -LiteralPath $temporary }
}
Write-Output "txgz_release_version=$Version"
Write-Output 'txgz_deploy=passed'
Write-Output 'next_release_use=build-server-release.ps1 then publish-server-release-txgz.ps1'
