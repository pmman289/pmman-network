# Only the broker's disconnected disposable guest may run this installer test.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$AcceptanceModule,
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$OutDir,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$InstallerHash,
    [switch]$RemoveExistingWebview
)
$ErrorActionPreference = 'Stop'
Import-Module -Name $AcceptanceModule -Scope Local -Force
Assert-PmmanAcceptanceGuest
Import-Module (Join-Path $PSScriptRoot 'acceptance.psm1') -Scope Local -Force -ArgumentList $AcceptanceModule

$result = [ordered]@{ passed = $false; checks = @(); phase = 'preflight'; error = $null }
$root = Join-Path $env:ProgramFiles 'Pmman Network'
$executable = Join-Path $root 'pmman-client.exe'
$client = $service = $install = $selfCheck = $null
function Check([bool]$Value,[string]$Name) {
    if (!$Value) { throw 'Offline acceptance failed.' }
    $result.checks += $Name
}

function Get-VisibleApplications {
    $keys = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*')
    Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.SystemComponent -ne 1 -and $_.DisplayName -match '^(Pmman Network|WireGuard( for Windows)?)$' }
}

function Get-WireGuardInventory {
    foreach ($entry in (Get-VisibleApplications | Where-Object { $_.DisplayName -like 'WireGuard*' })) {
        "arp=$($entry.PSPath)/$($entry.DisplayName)/$($entry.DisplayVersion)"
    }
    foreach ($folder in @('CommonPrograms','Programs','DesktopDirectory','CommonDesktopDirectory')) {
        foreach ($relative in @('WireGuard.lnk','WireGuard\WireGuard.lnk')) {
            $file = Join-Path ([Environment]::GetFolderPath($folder)) $relative
            if (Test-Path -LiteralPath $file -PathType Leaf) { "shortcut=$file/$((Get-FileHash -LiteralPath $file).Hash)" }
        }
    }
}

function Get-WireGuardWindows {
    Get-Process -Name wireguard -ErrorAction SilentlyContinue |
        Where-Object { $_.MainWindowHandle -ne 0 } |
        ForEach-Object { "$($_.Id)/$($_.MainWindowHandle)" }
}

function Test-PreservedInventory {
    param([string[]]$Before,[string[]]$After)
    if ($Before.Count -ne $After.Count) { return $false }
    foreach ($item in $Before) { if ($item -cnotin $After) { return $false } }
    return $true
}

function Assert-NoWireGuardLaunch {
    if (@(Get-WireGuardWindows | Where-Object { $_ -notin $windowsBefore }).Count) {
        throw 'The installer started a WireGuard manager window.'
    }
}

function Test-WebViewRuntime {
    foreach ($directory in $webviewRoots) {
        if (Test-Path -Path (Join-Path $directory '*\msedgewebview2.exe') -PathType Leaf) { return $true }
    }
    return $false
}

try {
    $null = New-Item -ItemType Directory -Force -Path $OutDir
    if ($env:PMMAN_SERVICE_PATH -or $env:PMMAN_AUTH_STATE_PATH -or $env:PMMAN_CONTROL_PLANE -or
        (Test-Path -LiteralPath $root) -or (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'Pmman Network')) -or
        (Get-VisibleApplications | Where-Object DisplayName -eq 'Pmman Network') -or
        (Get-NetRoute -DestinationPrefix '0.0.0.0/0','::/0' -ErrorAction SilentlyContinue)) {
        throw 'Expected an offline guest with no existing Pmman installation or account.'
    }
    Assert-P2pInstaller (Get-Item -LiteralPath $Installer) $Version
    Check ((Get-FileHash -LiteralPath $Installer).Hash -ceq $InstallerHash) 'full-installer-identity'
    $result.version = $Version
    $windowsBefore = @(Get-WireGuardWindows)
    $inventoryBefore = @(Get-WireGuardInventory)
    $result.visibleWireGuardItemsBefore = $inventoryBefore.Count
    $wireguardFiles = @('wg.exe','wireguard.exe') | ForEach-Object { Join-Path $env:ProgramFiles "WireGuard\$_" }
    $wireguardBefore = @{}
    foreach ($file in $wireguardFiles) {
        if (Test-Path -LiteralPath $file) { $wireguardBefore[$file] = (Get-FileHash -LiteralPath $file).Hash }
    }
    $result.wireguardPresentBeforeInstall = $wireguardBefore.Count -eq 2
    $webviewRoots = @((Join-Path $env:ProgramFiles 'Microsoft\EdgeWebView\Application'),
        (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft\EdgeWebView\Application'),
        (Join-Path $env:LOCALAPPDATA 'Microsoft\EdgeWebView\Application'))
    $result.webviewPresentBeforeInstall = Test-WebViewRuntime
    if ($RemoveExistingWebview) {
        $result.phase = 'prepare_missing_runtime'
        # Never close system applications or hide registrations to simulate
        # an absent runtime. A protected OS runtime cannot cover this case.
        foreach ($directory in $webviewRoots) {
            foreach ($entry in @(Get-ChildItem -LiteralPath $directory -Directory -ErrorAction SilentlyContinue)) {
                $setup = Join-Path $entry.FullName 'Installer\setup.exe'
                if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { continue }
                $arguments = @('--uninstall','--msedgewebview','--force-uninstall')
                if (!$directory.StartsWith($env:LOCALAPPDATA,[StringComparison]::OrdinalIgnoreCase)) {
                    $arguments += '--system-level'
                }
                $uninstall = Start-Process -FilePath $setup -ArgumentList $arguments -PassThru -WindowStyle Hidden
                try {
                    if (!$uninstall.WaitForExit(90000) -or $uninstall.ExitCode -ne 0) {
                        throw 'The guest does not support the missing runtime fixture.'
                    }
                } finally { $uninstall.Dispose() }
            }
        }
        Check (!(Test-WebViewRuntime)) 'missing-webview-fixture-confirmed-before-install'
    }
    $result.webviewMissingAtInstall = !(Test-WebViewRuntime)
    $result.phase = 'offline_install'
    $env:PMMAN_CONTROL_PLANE = 'https://offline.invalid'
    $install = Start-Process -FilePath $Installer -ArgumentList '/S' -PassThru -WindowStyle Hidden
    $null = $install.Handle
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while (!$install.WaitForExit(250)) {
        if ($deadline.Elapsed.TotalSeconds -gt 420) { throw 'Offline installer timeout.' }
        Assert-NoWireGuardLaunch
    }
    $result.installerExitCode = $install.ExitCode
    Check ($install.ExitCode -eq 0) 'offline-install-exit-zero'
    $result.phase = 'runtimes'
    foreach ($file in $wireguardFiles) {
        Check (Test-Path -LiteralPath $file -PathType Leaf) ('installed-' + [IO.Path]::GetFileName($file))
        if ($wireguardBefore.ContainsKey($file)) {
            Check ((Get-FileHash -LiteralPath $file).Hash -ceq $wireguardBefore[$file]) 'existing-wireguard-binary-preserved'
        }
    }
    Check (Test-WebViewRuntime) 'webview-runtime-present'
    $selfCheck = Start-Process -FilePath $executable -ArgumentList '--check-webview2' -PassThru -WindowStyle Hidden
    Check ($selfCheck.WaitForExit(30000) -and $selfCheck.ExitCode -eq 0) 'actual-webview-loader-success'
    $result.phase = 'configuration'
    $config = Get-Content -Raw -LiteralPath (Join-Path $root 'pmman-client.json') -Encoding UTF8 | ConvertFrom-Json
    Check ([bool](Get-PmmanPublicBase $config.control_plane)) 'installed-https-master-configuration'
    Check ((Get-Item -LiteralPath $executable).VersionInfo.ProductVersion -ceq $Version) 'installed-client-version'
    $shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'Pmman Network.lnk'
    Check (Test-Path -LiteralPath $shortcut -PathType Leaf) 'pmman-start-menu-shortcut'
    $shell = New-Object -ComObject WScript.Shell
    Check ($shell.CreateShortcut($shortcut).TargetPath -ieq $executable) 'pmman-shortcut-target'
    $pmman = @(Get-VisibleApplications | Where-Object DisplayName -eq 'Pmman Network')
    Check ($pmman.Count -eq 1 -and $pmman[0].DisplayVersion -ceq $Version) 'single-installed-product-entry'
    Check (Test-PreservedInventory $inventoryBefore @(Get-WireGuardInventory)) 'wireguard-existing-entries-preserved-no-new-entries'
    $result.phase = 'client_window'
    $client = Start-Process -FilePath $executable -PassThru
    $null = $client.Handle
    $service = Wait-P2pService $client (Join-Path $root 'pmman-network-service.exe')
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        Assert-NoWireGuardLaunch
        Start-Sleep -Milliseconds 250
        $client.Refresh()
        $webviews = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' AND ParentProcessId=$($client.Id)")
    } while (!$client.HasExited -and (!$client.MainWindowHandle -or !$webviews.Count) -and $deadline.Elapsed.TotalSeconds -lt 45)
    Check (!$client.HasExited -and $client.MainWindowHandle -ne 0 -and $client.Responding) 'client-visible-native-window'
    Check ($webviews.Count -gt 0) 'client-own-webview-process'
    $result.phase = 'service'
    $status = Wait-P2pReady $service $Version
    Check ($status.state -ceq 'disconnected' -and !$status.authenticated -and
        $status.clientUpdate.currentVersion -ceq $Version) 'offline-background-service-ready'
    Check ($status.p2pEnabled -is [bool] -and $status.p2pEnabled) 'p2p-default-enabled-on-clean-machine'
    Assert-NoWireGuardLaunch
    Check $true 'no-new-wireguard-manager-window-observed'
    $result.phase = 'complete'
    $result.passed = $true
} catch {
    $result.error = "Offline verification failed during $($result.phase)."
} finally {
    # Keep the window open for the declared broker screenshot. The broker
    # owns process-tree shutdown and reports that separately.
    foreach ($process in @($install,$selfCheck,$service,$client)) { if ($process) { $process.Dispose() } }
    Write-P2pResult $OutDir $result
}
if (!$result.passed) { exit 1 }
