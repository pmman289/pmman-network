# Import the same verified helpers into this module's session state. Do not
# depend on whether a parent script was called at global or local scope.
param([Parameter(Mandatory)][string]$CommonModule)
$ErrorActionPreference = 'Stop'
Import-Module -Name $CommonModule -Scope Local

function Get-P2pTestMaster {
    param($Profile)
    if ($Profile.profile -isnot [string] -or $Profile.profile -cnotin @('test', 'acceptance') -or $Profile.master -isnot [string]) {
        throw 'Expected a dedicated test deployment.'
    }
    $base = Get-PmmanPublicBase $Profile.master
    $hostName = ([uri]$base).DnsSafeHost.TrimEnd('.')
    if ($hostName -in @('network.pmman.tech','1.14.226.49')) {
        throw 'The production master cannot be used for this scenario.'
    }
    return $base
}

function Assert-P2pEndpoint {
    param([string]$Endpoint)
    if ($Endpoint -cnotmatch '\A(\[[a-fA-F0-9:]+\]|[A-Za-z0-9.-]+):([1-9][0-9]{0,4})\z' -or
        [int]$Matches[2] -gt 65535) { throw 'Invalid test endpoint.' }
    $name = $Matches[1].Trim('[',']').TrimEnd('.')
    Assert-PmmanPublicHost $name
    if ($name -in @('network.pmman.tech','1.14.226.49')) { throw 'Production endpoints are excluded.' }
}

function Get-P2pEntries {
    param($Deployment)
    $ids = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $physical = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $interfaces = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($node in $Deployment.nodes) {
        $table = [string]$node.route_table
        if ($node.id -cnotmatch '\A[a-zA-Z0-9_.-]{1,128}\z' -or !$physical.Add($node.id) -or
            $node.interface -cnotmatch '\Apmman[a-zA-Z0-9_.-]{1,10}\z' -or !$interfaces.Add($node.interface) -or
            $node.public_key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or !$keys.Add($node.public_key) -or
            $table -cnotmatch '\A[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}\z' -or
            $table -match '^0x|^(?:main|default|local|all|unspec)$' -or
            ($table -match '^[0-9]+$' -and ($table.StartsWith('0') -or [uint64]$table -gt [uint32]::MaxValue -or
                $table -in @('253','254','255')))) { throw 'Invalid physical node for read-only observation.' }
        $legacy = $null -eq $node.entries
        $entries = if ($legacy) { $node } else { $node.entries }
        $before = $ids.Count
        foreach ($entry in $entries) {
            if ($null -ne $entry.enabled -and $entry.enabled -isnot [bool]) { throw 'Invalid entry availability.' }
            if ($entry.enabled -eq $false) { continue }
            $id = if ($legacy -and !$entry.entry_id) { $node.id } else { $entry.entry_id }
            if ($id -cnotmatch '\A[a-zA-Z0-9_.-]{1,160}\z' -or !$ids.Add($id)) { throw 'Ambiguous access entry.' }
            $mode = if ($null -eq $entry.probe_mode) { 'udp' } else { $entry.probe_mode }
            if ($mode -cnotin @('udp','icmp')) { throw 'Invalid probe mode.' }
            Assert-P2pEndpoint $entry.probe_endpoint
            Assert-P2pEndpoint $entry.wireguard_endpoint
            # This projection is safe for the guest. Never transmit deployment
            # records, node tokens, SSH details or administrator credentials.
            [pscustomobject]@{
                id = $id; physical = $node.id; gateway = $node.public_key
                probe = $entry.probe_endpoint; wireguard = $entry.wireguard_endpoint; mode = $mode
                legacy = ($legacy -and !$entry.entry_id)
            }
        }
        if ($ids.Count -eq $before) { throw 'Every physical node requires an enabled entry.' }
    }
    if (!$ids.Count) { throw 'Missing test access directory.' }
}

function Get-P2pDirectory {
    param([object[]]$Entries, $Status)
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($candidate in $Status.nodes) {
        $id = if ($candidate.entryId) { $candidate.entryId } else { $candidate.nodeId }
        $physical = if ($candidate.physicalNodeId) { $candidate.physicalNodeId } else { $candidate.nodeId }
        $mode = if ($null -eq $candidate.probeMode) { 'udp' } else { $candidate.probeMode }
        $matchesEntry = @($Entries | Where-Object {
            $_.physical -ceq $physical -and ($_.legacy -or $_.id -ceq $id)
        })
        if (!$id -or !$seen.Add($id) -or $matchesEntry.Count -ne 1 -or
            $matchesEntry[0].probe -cne $candidate.probeEndpoint -or
            $matchesEntry[0].wireguard -cne $candidate.wireguardEndpoint -or
            $matchesEntry[0].mode -cne $mode -or $candidate.healthy -isnot [bool] -or
            ($null -ne $candidate.latencyMs -and [string]$candidate.latencyMs -cnotmatch '\A[0-9]+\z')) {
            throw 'The live directory does not match the test configuration.'
        }
        [pscustomobject]@{
            id = $id; physical = $physical; gateway = $matchesEntry[0].gateway
            mode = $mode; probe = $candidate.probeEndpoint; healthy = $candidate.healthy
            latency = $candidate.latencyMs; sortOrder = [int]$candidate.sortOrder
        }
    }
    if ($seen.Count -ne $Entries.Count) { throw 'Missing configured entries.' }
}

function Get-P2pSelection {
    param([object[]]$Directory,[string]$Id,[string]$Physical)
    $best = $null
    foreach ($row in $Directory) {
        if (!$row.healthy -or ($Id -and $row.id -cne $Id) -or ($Physical -and $row.physical -cne $Physical)) { continue }
        # Match service/src/probe.rs. A null sample sorts after every real RTT.
        $rtt = if ($null -eq $row.latency) { [uint64]::MaxValue } else { [uint64]$row.latency }
        if (!$best -or $rtt -lt $min -or ($rtt -eq $min -and ($row.sortOrder -lt $best.sortOrder -or
            ($row.sortOrder -eq $best.sortOrder -and [string]::CompareOrdinal($row.id, $best.id) -lt 0)))) {
            $best = $row
            $min = $rtt
        }
    }
    if (!$best) { throw 'No healthy matching test entry.' }
    return $best
}

function Assert-P2pInstaller {
    param($File,[string]$Version)
    if ($Version -cnotmatch '\A(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?\z' -or
        $File.Name -cne "Pmman Network_$($Version)_x64-setup.exe" -or
        $File.VersionInfo.ProductVersion -cne $Version -or $File.VersionInfo.ProductName -ine 'Pmman Network' -or
        $File.Length -lt 100MB -or ($File.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'A matching full x64 offline installer is required.'
    }
}

function Get-P2pOwnedUser {
    param($User,[string]$Group,[string]$Role)
    $name = "p2p-$Group-$Role"
    if ($Group -cnotmatch '\A[a-f0-9]{32}\z' -or $Role -cnotin @('a','b','c') -or
        $User.username -cne $name -or $User.role -cne 'user' -or
        $User.user_id -cnotmatch '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z') {
        throw 'This account does not belong to the test group.'
    }
    return [pscustomobject]@{ username = $name; role = 'user'; user_id = $User.user_id }
}

function Invoke-P2pMasterPost {
    param([string]$Base,[string]$Token,[ValidateSet('create','disable','directory')][string]$Operation,
        $Identity,[string]$Group,[string]$Role,[string]$Password)
    $base = Get-PmmanPublicBase $Base
    $expected = $null
    if (!$Token) { throw 'Missing test authorization.' }
    switch ($Operation) {
        'create' {
            if ($Group -cnotmatch '\A[a-f0-9]{32}\z' -or $Role -cnotin @('a','b','c') -or !$Password) {
                throw 'Invalid account request.'
            }
            $path = '/v1/admin/users'
            $body = @{ username = "p2p-$Group-$Role"; password = $Password; role = 'user' }
        }
        'disable' {
            $owned = Get-P2pOwnedUser $Identity $Group $Role
            $expected = $owned.user_id
            $path = "/v1/admin/users/$($owned.username)/status"
            $body = @{ enabled = $false }
        }
        'directory' {
            if ($Identity.deviceId -cnotmatch '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z' -or
                $Identity.publicKey -cnotmatch '\A[A-Za-z0-9+/]{43}=\z') { throw 'Invalid directory request.' }
            $path = "/v1/devices/$($Identity.deviceId)/p2p"
            $body = @{ public_key = $Identity.publicKey; enabled = $true; candidates = @() }
        }
        default { throw 'Unexpected master operation.' }
    }
    Add-Type -AssemblyName System.Net.Http
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $handler.UseProxy = $false
    $handler.UseCookies = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $content = $response = $null
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(20)
        $client.MaxResponseContentBufferSize = 1MB
        $client.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $Token)
        if ($expected) { $client.DefaultRequestHeaders.Add('X-Pmman-Expected-User-Id', [string]$expected) }
        $content = [Net.Http.StringContent]::new(($body | ConvertTo-Json -Compress), [Text.Encoding]::UTF8, 'application/json')
        $response = $client.PostAsync("$base$path",$content).GetAwaiter().GetResult()
        if ($Operation -eq 'disable') {
            if ([int]$response.StatusCode -ne 204) { throw 'Test account was not disabled.' }
            return
        }
        if ([int]$response.StatusCode -ne 200) { throw 'Master request failed.' }
        return ($response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json)
    } finally {
        if ($response) { $response.Dispose() }
        if ($content) { $content.Dispose() }
        $client.Dispose()
    }
}

function Wait-P2pService {
    param([Diagnostics.Process]$Parent,[string]$Path)
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($Parent.HasExited) { throw 'The client exited during startup.' }
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($Parent.Id)" |
            Where-Object { $_.ExecutablePath -and $_.ExecutablePath.Replace('\\?\','') -ieq $Path -and
                $_.CreationDate -ge $Parent.StartTime.AddSeconds(-1) })
        if ($children.Count -gt 1) { throw 'Unexpected duplicate service.' }
        if ($children.Count -eq 1) {
            $child = [Diagnostics.Process]::GetProcessById($children[0].ProcessId)
            $null = $child.Handle
            if ($child.MainModule.FileName.Replace('\\?\','') -ine $Path -or
                [Math]::Abs(($child.StartTime - $children[0].CreationDate).TotalMilliseconds) -gt 5) {
                $child.Dispose()
                throw 'Service identity changed.'
            }
            return $child
        }
        Start-Sleep -Milliseconds 250
    } while ($deadline.Elapsed.TotalSeconds -lt 40)
    throw 'The installed client did not start its own service.'
}

function Wait-P2pReady {
    param([Diagnostics.Process]$Service,[string]$Version)
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    do {
        $state = Invoke-PmmanAcceptanceIpc $Service @{action='status'}
        if ($state.authenticated -or $state.cleanupPending -or $state.clientUpdate.currentVersion -cne $Version) {
            throw 'Expected a clean matching service.'
        }
        if (!$state.authRestorePending -and $state.state -ceq 'disconnected') { return $state }
        Start-Sleep -Milliseconds 250
    } while ($elapsed.Elapsed.TotalSeconds -lt 45)
    throw 'The clean service did not finish startup.'
}

function Write-P2pResult {
    param([string]$OutDir,$Result)
    # The broker evaluates the assertion on first sight of this path.
    $temporary = Join-Path $OutDir ('application-' + [Guid]::NewGuid().ToString('N') + '.json')
    $data = ($Result | ConvertTo-Json -Depth 12)
    [IO.File]::WriteAllText($temporary,$data,[Text.UTF8Encoding]::new($false))
    [IO.File]::Move($temporary,(Join-Path $OutDir 'application-result.json'))
}

Export-ModuleMember -Function Get-P2pTestMaster,Assert-P2pEndpoint,Get-P2pEntries,Get-P2pDirectory,
    Get-P2pSelection,Assert-P2pInstaller,Get-P2pOwnedUser,Invoke-P2pMasterPost,
    Wait-P2pService,Wait-P2pReady,Write-P2pResult
