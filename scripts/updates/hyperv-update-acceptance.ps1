# Elevated, disconnected broker guest only. The broker collects OutFile as
# the product assertion. A zero GuestSetup exit alone is not a passing test.
param(
    [Parameter(Mandatory = $true)][string]$OldInstaller,
    [Parameter(Mandatory = $true)][string]$UpdateInstaller,
    [Parameter(Mandatory = $true)][string]$Manifest,
    [string]$NewClientBinary,
    [Parameter(Mandatory = $true)][string]$OutFile,
    [string]$Version,
    [ValidateSet('stable','beta')][string]$Channel,
    [switch]$LegacyLayout
)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path (Split-Path -Parent $PSScriptRoot) 'windows-acceptance.psm1') -Force -Scope Local
Assert-PmmanAcceptanceGuest

function Wait-PmmanChild {
    param([Diagnostics.Process]$Parent, [string]$Path, [DateTime]$Started = $Parent.StartTime)
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($Parent.Id)" |
            Where-Object { $_.ExecutablePath -and $_.ExecutablePath.Replace('\\?\','') -ieq $Path -and
                $_.CreationDate -ge $Started.AddSeconds(-1) })
        if ($children.Count -gt 1) { throw 'Unexpected duplicate process.' }
        if ($children.Count -eq 1) {
            $child = [Diagnostics.Process]::GetProcessById($children[0].ProcessId)
            # Pin a handle and check its identity before any IPC or cleanup.
            $null = $child.Handle
            if ($child.MainModule.FileName.Replace('\\?\','') -ine $Path -or
                [Math]::Abs(($child.StartTime - $children[0].CreationDate).TotalMilliseconds) -gt 5) {
                $child.Dispose()
                throw 'The child process identity changed.'
            }
            return $child
        }
        Start-Sleep -Milliseconds 250
    } while ($deadline.Elapsed.TotalSeconds -lt 35)
    throw 'Expected application child did not start.'
}

function Assert-PmmanUpdateHealth {
    param($Phase, $Health, [string]$Expected)
    if ($Phase.phase -cne 'complete' -or $Health.version -cne $Expected -or
        $Health.ui -isnot [bool] -or !$Health.ui -or $Health.ipc -isnot [bool] -or !$Health.ipc -or
        $Health.ready -isnot [bool] -or !$Health.ready) {
        throw 'Incomplete update or failed health probe.'
    }
}

$result = [ordered]@{ passed = $false; phases = [ordered]@{}; error = $null }
$client = $service = $updater = $install = $null
$phase = 'preflight'
try {
    if ($env:PMMAN_SERVICE_PATH -or $env:PMMAN_CONTROL_PLANE -or $env:PMMAN_AUTH_STATE_PATH -or
        (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'Pmman Network\login.json'))) {
        throw 'A clean guest without a service override or saved login is required.'
    }
    $metadata = Get-Content -Raw -LiteralPath $Manifest -Encoding UTF8 | ConvertFrom-Json
    $release = Get-PmmanReleaseIdentity $metadata $Version $Channel
    $version = $release.Version
    $channel = $release.Channel
    if ($LegacyLayout -and $channel -cne 'stable') { throw 'Only stable supports legacy staging.' }
    $result.version = $version
    $result.channel = $channel
    $result.legacy_layout = [bool]$LegacyLayout
    $package = Get-Item -LiteralPath $UpdateInstaller
    if ($package.Length -ne $release.Size -or $package.VersionInfo.ProductVersion -cne $version -or
        (Get-FileHash -LiteralPath $package.FullName -Algorithm SHA256).Hash -ine $release.Sha256) {
        throw 'The installer and manifest do not match.'
    }

    $installDir = Join-Path $env:ProgramData ('Pmman Network Update Acceptance\' + [Guid]::NewGuid().ToString('N'))
    $updateDir = Join-Path $env:ProgramData "PMMan\updates\$version"
    if (!$LegacyLayout) { $updateDir = Join-Path $updateDir "$channel-$([Guid]::NewGuid())" }
    # Every run must start with fresh files. Never wipe a previous install or
    # overwrite a previous generation, even in the legacy stable layout.
    if ((Test-Path -LiteralPath $installDir) -or (Test-Path -LiteralPath $updateDir)) {
        throw 'The acceptance paths are already in use.'
    }
    $null = New-Item -ItemType Directory -Path $installDir
    $null = New-Item -ItemType Directory -Path $updateDir
    $phase = 'old_install'
    # NSIS consumes everything after the final, unquoted /D= as the directory.
    $install = Start-Process -FilePath $OldInstaller -ArgumentList "/S /D=$installDir" -PassThru -WindowStyle Hidden
    $null = $install.Handle
    if (!$install.WaitForExit(240000)) { throw 'Old installer did not exit.' }
    $result.phases.old_install_exit = $install.ExitCode
    if ($install.ExitCode -ne 0) { throw 'Old installer failed.' }
    $clientPath = Join-Path $installDir 'pmman-client.exe'
    $servicePath = Join-Path $installDir 'pmman-network-service.exe'
    if ((Get-Item -LiteralPath $clientPath).VersionInfo.ProductVersion -ceq $version) {
        throw 'The installed and target versions must be different.'
    }
    $oldHash = (Get-FileHash -LiteralPath $clientPath -Algorithm SHA256).Hash
    $oldServiceHash = (Get-FileHash -LiteralPath $servicePath -Algorithm SHA256).Hash
    $configPath = Join-Path $installDir 'pmman-client.json'
    $configFixture = '{"control_plane":"https://acceptance.invalid/fixture","p2pEnabled":true,"selectedNodeId":"entry-a"}'
    [IO.File]::WriteAllText($configPath, $configFixture, [Text.UTF8Encoding]::new($false))
    $result.phases.config_hash_before = (Get-FileHash -LiteralPath $configPath -Algorithm SHA256).Hash

    $phase = 'old_client'
    $client = Start-Process -FilePath $clientPath -PassThru -WindowStyle Hidden
    $service = Wait-PmmanChild $client $servicePath
    $before = Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }
    if ($before.state -cne 'disconnected' -or $before.authenticated -or $before.authRestorePending) {
        throw 'The previous installation is not idle.'
    }
    $result.phases.old_client_ipc = $true

    $phase = 'stage'
    $ready = Join-Path $updateDir 'ready.exe'
    [IO.File]::Copy($package.FullName, $ready, $false)
    [IO.File]::Copy((Get-Item -LiteralPath $Manifest).FullName, (Join-Path $updateDir 'manifest.json'), $false)
    # The installed client is the current trust anchor and must match lock_copy.
    # NewClientBinary, if provided, is only a post-install digest reference.
    $updaterPath = Join-Path $updateDir "pmman-network-updater-$($client.Id).exe"
    [IO.File]::Copy($clientPath, $updaterPath, $false)
    if ((Get-FileHash -LiteralPath $updaterPath -Algorithm SHA256).Hash -cne $oldHash) {
        throw 'Updater does not match the installed client.'
    }
    $result.phases.update_staged = $true
    $phase = 'parent_wait'
    $arguments = @('--apply-update', '--installer', ('"' + $ready + '"'),
        '--install-dir', ('"' + $installDir + '"'), '--sha256', $release.Sha256,
        '--parent-pid', [string]$client.Id)
    if (!$LegacyLayout) { $arguments += @('--channel', $channel, '--expected-version', $version) }
    $phaseFile = Join-Path $updateDir 'result.json'
    $updater = Start-Process -FilePath $updaterPath -ArgumentList $arguments -PassThru -WindowStyle Hidden
    $null = $updater.Handle
    $updaterStarted = $updater.StartTime
    Start-Sleep -Milliseconds 1250
    if ($updater.HasExited -or $client.HasExited -or (Test-Path -LiteralPath $phaseFile)) {
        throw 'The updater did not wait for the previous client.'
    }
    Stop-PmmanAcceptanceProcess $service
    $service = $null
    Stop-PmmanAcceptanceProcess $client
    $client = $null
    $result.phases.old_client_released = $true

    $phase = 'install'
    if (!$updater.WaitForExit(330000)) { throw 'Updater timed out.' }
    $result.phases.updater_exit = $updater.ExitCode
    if ($updater.ExitCode -ne 0) { throw 'Updater failed.' }

    $phase = 'health'
    $marker = Get-Content -Raw -LiteralPath $phaseFile -Encoding UTF8 | ConvertFrom-Json
    $health = Get-Content -Raw -LiteralPath (Join-Path $updateDir 'healthy.json') -Encoding UTF8 | ConvertFrom-Json
    Assert-PmmanUpdateHealth $marker $health $version
    $result.phases.final_phase = 'complete'
    $result.phases.health = @{ version = $version; ui = $health.ui; ipc = $health.ipc; ready = $health.ready }

    $phase = 'installed_pair'
    $installedHash = (Get-FileHash -LiteralPath $clientPath -Algorithm SHA256).Hash
    if ($installedHash -ceq $oldHash -or (Get-FileHash -LiteralPath $servicePath -Algorithm SHA256).Hash -ceq $oldServiceHash -or
        ($NewClientBinary -and (Get-FileHash -LiteralPath $NewClientBinary -Algorithm SHA256).Hash -cne $installedHash) -or
        (Get-Item -LiteralPath $clientPath).VersionInfo.ProductVersion -cne $version) {
        throw 'The previous client and service were not replaced as a pair.'
    }
    $result.phases.installed_product_version = $version
    $result.phases.config_hash_after = (Get-FileHash -LiteralPath $configPath -Algorithm SHA256).Hash
    if ($result.phases.config_hash_before -cne $result.phases.config_hash_after) { throw 'Configuration was modified.' }
    $result.phases.config_preserved = $true

    $phase = 'relaunch'
    $client = Wait-PmmanChild $updater $clientPath $updaterStarted
    $service = Wait-PmmanChild $client $servicePath
    $after = Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }
    if ($client.HasExited -or $after.state -cne 'disconnected' -or $after.clientUpdate.currentVersion -cne $version) {
        throw 'The upgraded application did not restart with the expected service.'
    }
    $result.phases.relaunch_ipc = $true
    $result.passed = $true
} catch {
    $result.error = $phase
} finally {
    foreach ($owned in @($client, $service)) {
        try { Stop-PmmanAcceptanceProcess $owned }
        catch { $result.passed = $false; $result.error = 'process_cleanup' }
    }
    # Never terminate a running installer during replacement. A timed-out
    # request and all remaining descendants belong to the disposable broker.
    if ($updater) { $updater.Dispose() }
    if ($install) { $install.Dispose() }
    Write-PmmanAcceptanceResult $OutFile $result
}

exit 0
