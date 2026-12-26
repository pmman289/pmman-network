# Broker guest only. Use the canonical service built on Windows with
# build-client.ps1 -Version <older-version>. Version overrides are compile-time.
param(
    [string]$Master,
    [string]$Version,
    [ValidateSet('stable','beta')][string]$Channel = 'stable',
    [string]$ServicePath,
    [string]$CurrentVersion,
    [switch]$PublicAcceptance,
    [switch]$ExpectCurrent,
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
if (!$PublicAcceptance) { throw 'Explicit -PublicAcceptance in a network-enabled broker guest is required.' }
Import-Module (Join-Path $PSScriptRoot 'windows-acceptance.psm1') -Force -Scope Local
Assert-PmmanAcceptanceGuest

function Wait-PmmanUpdate {
    param($Initial, [string]$Expected, [string]$Target, [string]$Current, [scriptblock]$ReadStatus)
    $download = $Expected -ceq 'ready'
    $pending = if ($download) { 'downloading' } else { 'checking' }
    $seconds = if ($download) { 345 } else { 45 }
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    $update = $Initial
    $last = 0
    while ($true) {
        if (!$update -or ($Current -and $update.currentVersion -cne $Current) -or
            ($update.progress -isnot [int] -and $update.progress -isnot [long]) -or
            ($update.availableVersion -and $update.availableVersion -cne $Target)) {
            throw 'The service or target version changed.'
        }
        if ($update.state -ceq $Expected) { break }
        if ($update.state -cne $pending -or $update.ready -or $update.installerPath -or
            $update.progress -lt $last -or $update.progress -gt 99) {
            throw 'Unexpected update state, stale installer or invalid progress.'
        }
        if ($elapsed.Elapsed.TotalSeconds -ge $seconds) { throw 'Update operation timed out.' }
        $last = $update.progress
        Start-Sleep -Milliseconds 250
        $update = & $ReadStatus
    }
    if (!$update.currentVersion -or $update.ready -isnot [bool] -or $update.ready -ne $download -or
        ($Expected -ceq 'current' -and $update.availableVersion) -or
        ($Expected -cne 'current' -and ($update.availableVersion -cne $Target -or $update.currentVersion -ceq $Target)) -or
        ($download -and ($update.progress -ne 100 -or !$update.installerPath -or !$update.sha256)) -or
        (!$download -and ($update.installerPath -or $update.sha256))) {
        throw 'Incomplete final update state.'
    }
    return $update
}

function Assert-PmmanInstallerPath {
    param([string]$Path, [string]$Base, $Release)
    $root = [IO.Path]::Combine($Base, 'PMMan', 'updates', $Release.Version)
    $generation = '[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'
    $pattern = '\A' + [regex]::Escape($root) + '\\' + $Release.Channel + '-' + $generation + '\\ready\.exe\z'
    # Old stable downloads have no channel directory. Beta never uses this layout.
    $legacy = $Release.Channel -ceq 'stable' -and $Path -ceq [IO.Path]::Combine($root, 'ready.exe')
    if (!$legacy -and $Path -cnotmatch $pattern) { throw 'Unexpected update staging path.' }
}

$result = [ordered]@{ passed = $false; channel = $Channel; error = $null }
$service = $null
$phase = 'configuration'
try {
    $root = Split-Path -Parent $PSScriptRoot
    if (!$ServicePath) { $ServicePath = Join-Path $root 'artifacts\standalone\pmman-network-service.exe' }
    if (!$Master) {
        $settings = Join-Path (Split-Path -Parent $ServicePath) 'pmman-client.json'
        if (!(Test-Path -LiteralPath $settings)) { $settings = Join-Path $root 'config\pmman-client.json' }
        $Master = (Get-Content -Raw -LiteralPath $settings -Encoding UTF8 | ConvertFrom-Json).control_plane
    }
    $Master = Get-PmmanPublicBase $Master
    $phase = 'public_manifest'
    $latest = Invoke-PmmanMaster -Base $Master -Path "/v1/client/releases/$Channel/latest?platform=windows&arch=x64"
    $release = Get-PmmanReleaseIdentity $latest.manifest $Version $Channel
    $Version = $release.Version
    $path = "/v1/client/releases/$Channel/$Version/download"
    if ($latest.available -isnot [bool] -or !$latest.available -or $latest.download -cne $path) {
        throw 'The published release was not returned by the master.'
    }

    $phase = 'ipc_check'
    $service = Start-PmmanAcceptanceService $ServicePath $Master ('pmman-qa-' + [Guid]::NewGuid().ToString('N').Substring(0,12))
    $readStatus = { (Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }).clientUpdate }
    $initial = Invoke-PmmanAcceptanceIpc $service @{ action = 'check_update'; update_channel = $Channel }
    $expected = if ($ExpectCurrent) { 'current' } else { 'available' }
    $checked = Wait-PmmanUpdate $initial.clientUpdate $expected $Version $CurrentVersion $readStatus
    # Let the real service check the signed release before the independent
    # download. The latter is bounded in memory and can never be executed.
    $phase = 'public_download'
    $public = Invoke-PmmanMaster -Base $Master -Path $path -Installer
    if ($public.Sha256 -cne $release.Sha256 -or $public.Size -ne $release.Size) {
        throw 'Unexpected public download.'
    }
    if (!$ExpectCurrent) {
        $phase = 'ipc_download'
        $initial = Invoke-PmmanAcceptanceIpc $service @{ action = 'download_update'; update_channel = $Channel }
        $ready = Wait-PmmanUpdate $initial.clientUpdate 'ready' $Version $checked.currentVersion $readStatus
        $phase = 'verified_cache'
        Assert-PmmanInstallerPath $ready.installerPath $env:ProgramData $release
        $installer = Get-Item -LiteralPath $ready.installerPath
        $manifestPath = Join-Path $installer.DirectoryName 'manifest.json'
        $cached = Get-PmmanReleaseIdentity (Get-Content -Raw -LiteralPath $manifestPath -Encoding UTF8 | ConvertFrom-Json) $Version $Channel
        if ($cached.Signature -cne $release.Signature -or $cached.Sha256 -cne $release.Sha256 -or
            $cached.Size -ne $release.Size -or $installer.Length -ne $release.Size -or
            $ready.sha256 -ine $release.Sha256 -or (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash -ine $release.Sha256) {
            throw 'The service downloaded a different release.'
        }
    }
    $result.version = $Version
    $result.downloaded = !$ExpectCurrent
    $result.sha256 = $public.Sha256
    $result.passed = $true
} catch {
    # No response bodies, local paths, credentials, or raw exceptions in evidence.
    $result.error = $phase
} finally {
    try { Stop-PmmanAcceptanceProcess $service }
    catch { $result.passed = $false; $result.error = 'service_exit' }
    Write-PmmanAcceptanceResult $OutFile $result
}

if (!$result.passed) {
    Write-Output "client_update_verification=failed stage=$($result.error)"
    exit 1
}
Write-Output 'client_update_public_download=passed'
Write-Output 'client_update_ipc_check=passed'
if ($ExpectCurrent) { Write-Output 'client_update_ipc_current=passed' }
else { Write-Output 'client_update_ipc_download=passed' }
Write-Output "client_update_version=$Version"
Write-Output "client_update_sha256=$($result.sha256)"
