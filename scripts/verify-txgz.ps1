# Network-enabled, elevated Hyper-V broker guest only. Use a dedicated test
# account on a test master with its own node/entry and gateway metadata.
# The guest's existing ssh txgz profile must permit only read-only observations.
param(
    [switch]$PublicAcceptance,
    [switch]$RevokeOnly,
    [string]$DeploymentPath,
    [string]$CredentialsPath,
    [string]$ServicePath,
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
if (!$PublicAcceptance) { throw 'Explicit -PublicAcceptance in a network-enabled broker guest is required.' }
Import-Module (Join-Path $PSScriptRoot 'windows-acceptance.psm1') -Force -Scope Local
Assert-PmmanAcceptanceGuest

function Assert-TxgzNode {
    param($Node)
    $table = [string]$Node.route_table
    if (!$Node.id -or $Node.interface -cnotmatch '\Apmman[a-zA-Z0-9_.-]{1,10}\z' -or
        $Node.public_key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or
        $table -cnotmatch '\A[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}\z' -or
        $table -match '^0x|^(?:main|default|local|all|unspec)$' -or
        ($table -match '^[0-9]+$' -and ($table.StartsWith('0') -or [uint64]$table -gt [uint32]::MaxValue -or
            $table -in @('253','254','255')))) {
        throw 'Invalid test interface, public key or return table.'
    }
    $entries = if ($Node.entries) { $Node.entries } else { $Node }
    foreach ($entry in $entries) {
        if ($entry.enabled -eq $false) { continue }
        foreach ($endpoint in @($entry.wireguard_endpoint, $entry.probe_endpoint)) {
            if ($endpoint -cnotmatch '\A(\[[0-9a-fA-F:]+\]|[A-Za-z0-9.-]+):([1-9][0-9]{0,4})\z' -or
                [int]$Matches[2] -gt 65535) { throw 'Invalid public endpoint.' }
            Assert-PmmanPublicHost $Matches[1].Trim('[',']')
        }
    }
}

function Get-TxgzEntries {
    param($Deployment, $Status, [switch]$BeforeProbes)
    # select_node.node_id and selectedNodeId refer to the entry. Lease node_id,
    # WG server key, interface and return table belong to the physical node.
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($node in $Deployment.nodes) {
        Assert-TxgzNode $node
        $candidates = @($Status.nodes | Where-Object {
            $physical = if ($_.physicalNodeId) { $_.physicalNodeId } else { $_.nodeId }
            $physical -ceq $node.id
        })
        $entries = if ($node.entries) { @($node.entries | Where-Object { $_.enabled -ne $false }) } else { $node }
        if (!$candidates.Count -or $candidates.Count -ne @($entries).Count) {
            throw 'The fixture and master access directory differ.'
        }
        foreach ($candidate in $candidates) {
            $id = if ($candidate.entryId) { $candidate.entryId } else { $candidate.nodeId }
            if (!$id -or !$seen.Add($id)) { throw 'Ambiguous entry identity.' }
            $matching = @($entries | Where-Object { (!$_.entry_id -and !$node.entries) -or $_.entry_id -ceq $id })
            if ($matching.Count -ne 1) { throw 'Unexpected entry for this node.' }
            $expected = $matching[0]
            $probe = if ($null -eq $expected.probe_mode) { 'udp' } else { $expected.probe_mode }
            $actual = if ($null -eq $candidate.probeMode) { 'udp' } else { $candidate.probeMode }
            if ($probe -cnotin @('udp','icmp') -or $probe -cne $actual -or
                !$expected.wireguard_endpoint -or !$expected.probe_endpoint -or
                $candidate.wireguardEndpoint -cne $expected.wireguard_endpoint -or
                $candidate.probeEndpoint -cne $expected.probe_endpoint -or
                $candidate.healthy -isnot [bool] -or !$candidate.healthy -or
                (!$BeforeProbes -and ($null -eq $candidate.latencyMs -or $candidate.latencyMs -lt 0))) {
                throw 'Expected live, measured entries with the configured endpoints and probe modes.'
            }
            [pscustomobject]@{ Id = $id; Node = $node; Entry = $candidate; Probe = $probe }
        }
    }
    if (!$seen.Count -or $seen.Count -ne @($Status.nodes).Count) {
        throw 'Unconfigured entries are not eligible for public acceptance.'
    }
}

function Get-TxgzFastest {
    param([object[]]$Entries)
    $best = $null
    foreach ($entry in $Entries) {
        $candidate = $entry.Entry
        if (!$best -or $candidate.latencyMs -lt $best.Entry.latencyMs -or
            ($candidate.latencyMs -eq $best.Entry.latencyMs -and
                ([int]$candidate.sortOrder -lt [int]$best.Entry.sortOrder -or
                 ([int]$candidate.sortOrder -eq [int]$best.Entry.sortOrder -and
                    [string]::CompareOrdinal($entry.Id, $best.Id) -lt 0)))) {
            $best = $entry
        }
    }
    return $best.Id
}

function Get-TxgzAddress {
    param([string]$Value, [int]$Bits, [switch]$Gateway)
    $pieces = $Value.Split('/')
    $address = [Net.IPAddress]::Parse($pieces[0])
    # Gateways may have an interface CIDR. Leases and return routes must
    # always identify a single peer, never just a covering prefix.
    if ($pieces.Count -gt 2 -or ($pieces.Count -eq 2 -and
            ($pieces[1] -cnotmatch '\A[1-9][0-9]{0,2}\z' -or [int]$pieces[1] -gt $Bits -or
            (!$Gateway -and [int]$pieces[1] -ne $Bits))) -or
        $address.GetAddressBytes().Length * 8 -ne $Bits -or $pieces[0].Contains('%') -or
        ($Bits -eq 32 -and $pieces[0] -cne $address.ToString()) -or
        [Net.IPAddress]::IsLoopback($address) -or $address.Equals([Net.IPAddress]::Any) -or
        $address.Equals([Net.IPAddress]::IPv6Any)) { throw 'Expected a host address of the correct family.' }
    return $address.ToString()
}

function Get-TxgzLease {
    param($Status, $Selection, [string]$Key, [object[]]$Devices)
    $matchesId = @($Devices | Where-Object { $_.device_id -ceq $Status.deviceId })
    if ($matchesId.Count -ne 1 -or $Status.deviceId -cnotmatch '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z' -or
        $Key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z') { throw 'No unique lease for this service.' }
    $device = $matchesId[0]
    $entry = if ($device.entry_id) { $device.entry_id } else { $device.node_id }
    if (!$Status.userId -or $device.user_id -cne $Status.userId -or $device.username -cne $Status.username -or
        $device.status -cne 'active' -or $device.public_key -cne $Key -or [long]$device.config_version -lt 1 -or
        $device.node_id -cne $Selection.Node.id -or $entry -cne $Selection.Id -or
        $device.ipv4_mode -cne $Status.ipv4Mode -or $device.ipv6_mode -cne $Status.ipv6Mode -or
        (Get-TxgzAddress $device.ipv4 32) -cne (Get-TxgzAddress $Status.ipv4 32) -or
        (Get-TxgzAddress $device.ipv6 128) -cne (Get-TxgzAddress $Status.ipv6 128)) {
        throw 'Lease does not match this account, key, entry, mode or address.'
    }
    return $device
}

function Assert-TxgzGeneration {
    param($Expected, [object[]]$Observed)
    $rows = @($Observed | Where-Object { $_.device_id -ceq $Expected.device_id })
    if ($rows.Count -ne 1 -or $rows[0].user_id -cne $Expected.user_id -or
        $rows[0].public_key -cne $Expected.public_key -or $rows[0].config_version -ne $Expected.config_version) {
        throw 'The observed device is no longer the test generation.'
    }
    return $rows[0]
}

function Get-TxgzHandshake {
    param([string]$Lines, [string]$Key)
    foreach ($line in ($Lines -split '\r?\n')) {
        if (!$line.Trim()) { continue }
        $pair = $line.Trim() -split '\s+'
        if ($pair.Count -ne 2 -or $pair[0] -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or
            $pair[1] -cnotmatch '\A[0-9]+\z') { throw 'Invalid handshake observation.' }
        if ($pair[0] -ceq $Key) {
            return [long]$pair[1]
        }
    }
    # A configured peer with timestamp zero is different from a missing peer.
    return $null
}

function Test-TxgzHostRoute {
    param([object[]]$Routes, [string]$Interface, [string]$Address, [int]$Bits)
    $target = Get-TxgzAddress $Address $Bits
    foreach ($route in $Routes) {
        if ($route.dev -cne $Interface -or !$route.dst -or $route.dst -ceq 'default') { continue }
        $destination = $route.dst.Split('/')
        if ($destination.Count -eq 2 -and $destination[1] -cne [string]$Bits) { continue }
        if ((Get-TxgzAddress $route.dst $Bits) -ceq $target) { return $true }
    }
    return $false
}

function Read-TxgzObservation {
    param([ValidateSet('clock','peers','ipv4','ipv6')][string]$Kind, $Node, [switch]$AllowMissingTable)
    if ($Kind -cne 'clock') { Assert-TxgzNode $Node }
    $command = switch ($Kind) {
        'clock' { 'date +%s' }
        'peers' { "wg show $($Node.interface) latest-handshakes" }
        'ipv4' { "LC_ALL=C ip -j -4 route show table $($Node.route_table)" }
        'ipv6' { "LC_ALL=C ip -j -6 route show table $($Node.route_table)" }
    }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = (Get-Command ssh.exe -CommandType Application).Source
    $info.Arguments = '-n -T -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=8 -o ServerAliveInterval=5 -o ServerAliveCountMax=2 txgz "' + $command + '"'
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    foreach ($attempt in 1..3) {
        $child = [Diagnostics.Process]::Start($info)
        try {
            $output = $child.StandardOutput.ReadToEndAsync()
            $diagnostic = $child.StandardError.ReadToEndAsync()
            if (!$child.WaitForExit(20000)) {
                $child.Kill()
                if (!$child.WaitForExit(5000) -or $attempt -eq 3) { throw 'SSH observation timed out.' }
                continue
            }
            if ($child.ExitCode -ne 0) {
                if ($AllowMissingTable -and $Kind -in @('ipv4','ipv6') -and $child.ExitCode -eq 2 -and
                    $diagnostic.Result -match 'FIB table does not exist') { return '[]' }
                throw 'SSH observation failed.'
            }
            return $output.Result.Trim()
        } finally { $child.Dispose() }
    }
}

function Test-TxgzRouteReply {
    param([string]$Json, [string]$Interface, [string]$Address, [int]$Bits)
    if (!$Json.TrimStart().StartsWith('[')) { throw 'Missing JSON route evidence.' }
    # PowerShell 5.1 sends a JSON array down the pipeline as one object.
    # Materialize the result first so the route checker sees individual rows.
    $rows = $Json | ConvertFrom-Json
    return Test-TxgzHostRoute @($rows) $Interface $Address $Bits
}

function Test-TxgzRoute {
    param($Node, $Device, [int]$Bits, [switch]$Cleanup)
    $family = if ($Bits -eq 32) { 'ipv4' } else { 'ipv6' }
    $json = Read-TxgzObservation $family $Node -AllowMissingTable:$Cleanup
    return Test-TxgzRouteReply $json $Node.interface $Device.$family $Bits
}

function Get-TxgzGateway {
    param($Node, $Deployment, $Status, [int]$Bits)
    $field = if ($Bits -eq 32) { 'gateway_ipv4' } else { 'gateway_ipv6' }
    foreach ($source in @($Node, $Node.network, $Deployment)) {
        if ($source.$field) { return Get-TxgzAddress $source.$field $Bits -Gateway }
    }
    foreach ($server in $Status.nodeDnsServers) {
        if ([Net.IPAddress]::Parse($server).GetAddressBytes().Length * 8 -eq $Bits) {
            return Get-TxgzAddress $server $Bits
        }
    }
    throw 'Missing test gateway address.'
}

function Test-TxgzGatewayTraffic {
    param($Node, $Status)
    $port = if ($Node.gateway_http_port) { $Node.gateway_http_port }
        elseif ($deployment.gateway_http_port) { $deployment.gateway_http_port } else { 8081 }
    if ([string]$port -cnotmatch '\A[1-9][0-9]{0,4}\z' -or [int]$port -gt 65535) { throw 'Invalid gateway port.' }
    foreach ($bits in @(32,128)) {
        $gateway = Get-TxgzGateway $Node $deployment $Status $bits
        $route = @(Find-NetRoute -RemoteIPAddress $gateway | Where-Object { $_.InterfaceAlias -eq $tunnel })
        if (!$route.Count) { throw 'The gateway is not routed through this tunnel.' }
        $origin = if ($bits -eq 32) { $gateway } else { "[$gateway]" }
        $source = if ($bits -eq 32) { Get-TxgzAddress $Status.ipv4 32 } else { Get-TxgzAddress $Status.ipv6 128 }
        # This is the isolated gateway's in-tunnel business fixture, never a
        # node API or a latency measurement. No cookies or bearer are sent.
        $body = & curl.exe --disable --noproxy '*' --interface $source --fail --silent --max-time 10 "http://$($origin):$port/"
        if ($LASTEXITCODE -ne 0 -or $body -cne 'PMMan txgz real gateway') { throw 'Gateway traffic failed.' }
        if ($Status.ipv4Mode -in @('split','global')) {
            $answers = @(Resolve-DnsName -Name $dnsName -Type A -QuickTimeout -Server $gateway -DnsOnly -NoHostsFile |
                Where-Object { $_.IPAddress })
            if (!$answers.Count) { throw 'Gateway DNS failed.' }
        }
    }
    if ($Status.ipv4Mode -ceq 'global') {
        $source = Get-TxgzAddress $Status.ipv4 32
        $null = & curl.exe --disable --ipv4 --noproxy '*' --interface $source --fail --silent --max-time 15 $externalUrl
        if ($LASTEXITCODE -ne 0) { throw 'Global mode HTTPS failed.' }
    }
}

function Wait-TxgzCleanup {
    param($Device)
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }
        $lease = Assert-TxgzGeneration $Device @(Invoke-PmmanMaster $master '/v1/admin/devices' $token)
        $cleared = $status.state -ceq 'disconnected' -and !$status.cleanupPending -and !$status.tunnelMode -and
            $lease.status -ceq 'revoked' -and !(Get-Service -Name ('WireGuardTunnel$' + $tunnel) -ErrorAction SilentlyContinue)
        if ($cleared) {
            foreach ($node in $deployment.nodes) {
                $time = Get-TxgzHandshake (Read-TxgzObservation 'peers' $node) $Device.public_key
                if ($null -ne $time -or (Test-TxgzRoute $node $Device 32 -Cleanup) -or
                    (Test-TxgzRoute $node $Device 128 -Cleanup)) {
                    $cleared = $false
                    break
                }
            }
            if ($cleared) { return }
        }
        Start-Sleep -Seconds 1
    } while ($deadline.Elapsed.TotalSeconds -lt 60)
    throw 'The test lease, tunnel, peer or return routes were not removed.'
}

function Assert-TxgzTrafficMode {
    param($Status, [string]$Mode)
    $allowed = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($prefix in $Status.allowedIps) { $null = $allowed.Add($prefix) }
    foreach ($prefix in @('0.0.0.0/1','128.0.0.0/1','::/1','8000::/1')) {
        if ($allowed.Contains($prefix) -ne ($Mode -ceq 'global')) {
            throw 'Traffic selectors do not match global routing mode.'
        }
    }
    if ($Mode -ceq 'split' -and
        ($Status.splitRouteSource -cne 'client_builtin_v1' -or !$Status.splitRouteVersion -or
         !$Status.splitRouteSnapshot -or $Status.splitIpv4PrefixCount -lt 1 -or $Status.splitIpv6PrefixCount -lt 1 -or
         $allowed.Count -lt ([int]$Status.splitIpv4PrefixCount + [int]$Status.splitIpv6PrefixCount))) {
        throw 'The embedded dual-stack split snapshot is missing or incomplete.'
    }
    if ($Mode -in @('split','global') -and
        (!$Status.dnsSplitEnabled -or '127.0.0.2' -cnotin $Status.dnsServers -or !$Status.nodeDnsServers)) {
        throw 'Expected the local resolver and a real node upstream.'
    }
}

function Test-TxgzModeRoutes {
    param($Status, [string]$Mode)
    Assert-TxgzTrafficMode $Status $Mode
    if ($Mode -eq 'internal') { return }
    # Check the actual route that covers each destination. cnipgen aggregates
    # prefixes, so an older fixed /24 or /48 string is not a valid assertion.
    foreach ($address in @('1.1.1.1','8.8.8.8','2606:4700:4700::1111','2001:4860:4860::8888')) {
        $routes = @(Find-NetRoute -RemoteIPAddress $address | Where-Object {
            $_.InterfaceAlias -ceq $tunnel -and $_.DestinationPrefix -and
            $_.DestinationPrefix -notmatch '/0$' -and $_.DestinationPrefix -in $Status.allowedIps
        })
        if (!$routes.Count) { throw 'The active dual-stack route does not belong to the test tunnel.' }
    }
}

function Invoke-TxgzCase {
    param([string]$Id, [string]$Mode, [switch]$Revoke)
    $script:phase = 'select_entry'
    $null = Invoke-PmmanAcceptanceIpc $service @{ action = 'select_node'; node_id = $(if ($Id) { $Id } else { $null }) }
    $before = Invoke-PmmanAcceptanceIpc $service @{ action = 'set_traffic_mode'; ipv4_mode = $Mode; ipv6_mode = $Mode }
    $null = Get-TxgzEntries $deployment $before
    $script:phase = 'account_idle'
    $previous = @(Invoke-PmmanMaster $master '/v1/admin/devices' $token |
        Where-Object { $_.user_id -ceq $account.userId })
    if ($previous.Count -gt 1 -or ($previous.Count -and $previous[0].status -ceq 'active')) {
        throw 'Refusing to replace a preexisting account connection.'
    }

    $script:phase = 'connect'
    $remoteStart = [long](Read-TxgzObservation 'clock')
    if ($remoteStart -le 0) { throw 'Invalid server clock.' }
    $started = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'connect' }
    if ($status.state -cne 'connected' -or $status.tunnelMode -cne 'wireguard' -or
        $status.userId -cne $account.userId -or $status.ipv4Mode -cne $Mode -or $status.ipv6Mode -cne $Mode) {
        throw 'Missing authenticated WireGuard connection or expected traffic mode.'
    }
    $entries = @(Get-TxgzEntries $deployment $status)
    $selected = $entries | Where-Object { $_.Id -ceq $status.selectedNodeId }
    if (!$selected -or ($Id -and ($selected.Id -cne $Id -or $status.nodeSelection -cne 'manual')) -or
        (!$Id -and ($status.nodeSelection -cne 'auto' -or $selected.Id -cne (Get-TxgzFastest $entries)))) {
        throw 'The selected entry does not match the request.'
    }
    $script:phase = 'lease'
    $key = (& $wg show $tunnel public-key | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read the tunnel key.' }
    $device = Get-TxgzLease $status $selected $key @(Invoke-PmmanMaster $master '/v1/admin/devices' $token)
    if ($previous.Count -and ($previous[0].public_key -ceq $key -or
        ($previous[0].device_id -ceq $device.device_id -and $previous[0].config_version -ge $device.config_version))) {
        throw 'No fresh connection generation.'
    }
    $script:phase = 'windows_handshake'
    $local = (& $wg show $tunnel latest-handshakes | Out-String)
    if ($LASTEXITCODE -ne 0 -or (Get-TxgzHandshake $local $selected.Node.public_key) -lt $started) {
        throw 'A new handshake from the expected server is required.'
    }
    $script:phase = 'traffic_modes'
    Test-TxgzModeRoutes $status $Mode
    $script:phase = 'gateway_traffic'
    Test-TxgzGatewayTraffic $selected.Node $status
    # Authenticated traffic confirms the handshake on the responder.
    $script:phase = 'node_handshake'
    $remote = Read-TxgzObservation 'peers' $selected.Node
    if ((Get-TxgzHandshake $remote $key) -lt $remoteStart) { throw 'Missing fresh node handshake.' }
    $script:phase = 'return_routes'
    if (!(Test-TxgzRoute $selected.Node $device 32) -or !(Test-TxgzRoute $selected.Node $device 128)) {
        throw 'Missing dual-stack return routes for this peer.'
    }

    if ($Revoke) {
        $script:phase = 'admin_revoke'
        # The master reuses device IDs across sessions. Recheck the exact
        # account, key, addresses and generation immediately before revocation.
        $current = Get-TxgzLease $status $selected $key @(Invoke-PmmanMaster $master '/v1/admin/devices' $token)
        $null = Assert-TxgzGeneration $device @($current)
        Invoke-PmmanMaster $master "/v1/admin/devices/$($device.device_id)/revoke" $token -ExpectedDevice $device
    } else {
        $script:phase = 'disconnect'
        $null = Invoke-PmmanAcceptanceIpc $service @{ action = 'disconnect' }
    }
    $script:phase = 'lease_cleanup'
    Wait-TxgzCleanup $device
    $selection = if ($Id) { 'manual' } else { 'auto' }
    $result.cases += [ordered]@{
        selection = $selection; mode = $Mode; probe = $selected.Probe; rtt_ms = [long]$selected.Entry.latencyMs
        dual_stack = $true; fresh_handshakes = $true; cleanup = $true; admin_revoke = [bool]$Revoke
    }
    Write-Output "selection=$selection mode=$Mode probe=$($selected.Probe) dual_stack_http=passed disconnect_cleanup=passed"
}

$result = [ordered]@{ passed = $false; cases = @(); error = $null }
$token = $service = $null
$phase = 'test_profile'
try {
    $root = Split-Path -Parent $PSScriptRoot
    if (!$DeploymentPath -or !$CredentialsPath) { throw 'Explicit acceptance files are required.' }
    if (!$ServicePath) { $ServicePath = Join-Path $root 'artifacts\standalone\pmman-network-service.exe' }
    $deployment = Get-Content -Raw -LiteralPath $DeploymentPath -Encoding UTF8 | ConvertFrom-Json
    $credentials = Get-Content -Raw -LiteralPath $CredentialsPath -Encoding UTF8 | ConvertFrom-Json
    $master = Assert-PmmanTestProfile $deployment $credentials
    if (!$deployment.nodes) { throw 'The acceptance profile must include dedicated nodes.' }
    foreach ($node in $deployment.nodes) { Assert-TxgzNode $node }
    $dnsName = if ($deployment.dns_probe_name) { $deployment.dns_probe_name } else { ([uri]$master).DnsSafeHost }
    $externalUrl = if (!$RevokeOnly) { Get-PmmanPublicBase $deployment.global_https_url }
    $wg = Join-Path $env:ProgramFiles 'WireGuard\wg.exe'
    if (!(Test-Path -LiteralPath $wg -PathType Leaf)) { throw 'The guest requires WireGuard.' }
    $phase = 'test_credentials'
    if (!$credentials.client_user -or !$credentials.client_password -or !$credentials.admin_user -or
        !$credentials.admin_password -or $credentials.client_user -eq $credentials.admin_user) {
        throw 'A dedicated test account and separate administrator are required.'
    }
    $phase = 'ssh_clock'
    if ([long](Read-TxgzObservation 'clock') -le 0) { throw 'Missing test host clock.' }
    $phase = 'admin_login'
    $admin = Invoke-PmmanMaster -Base $master -Path '/v1/auth/login' -Login @{
        username = $credentials.admin_user; password = $credentials.admin_password
    }
    $token = $admin.token
    if (!$token -or $admin.role -cne 'admin' -or $admin.must_change_password) { throw 'Test administrator is unavailable.' }
    $phase = 'client_login'
    $tunnel = 'pmman-qa-' + [Guid]::NewGuid().ToString('N').Substring(0,12)
    $service = Start-PmmanAcceptanceService $ServicePath $master $tunnel
    $account = Invoke-PmmanAcceptanceIpc $service @{
        action = 'login'; username = $credentials.client_user; password = $credentials.client_password
    }
    if (!$account.authenticated -or $account.role -cne 'user' -or !$account.userId -or
        $account.username -cne $credentials.client_user) { throw 'Test account login failed.' }
    $phase = 'access_directory'
    $null = Get-TxgzEntries $deployment $account -BeforeProbes
    $directory = Invoke-PmmanAcceptanceIpc $service @{ action = 'list_nodes' }
    $entries = @(Get-TxgzEntries $deployment $directory)
    if (!$RevokeOnly) {
        Invoke-TxgzCase -Mode 'internal'
        Write-Output 'automatic_lowest_latency=passed'
        foreach ($entry in $entries) { Invoke-TxgzCase -Id $entry.Id -Mode 'internal' }
        foreach ($mode in @('split','global')) { Invoke-TxgzCase -Id $entries[-1].Id -Mode $mode }
        Write-Output 'dual_stack_gateway_dns=passed'
        Write-Output 'global_forwarded_https=passed'
    }
    Invoke-TxgzCase -Mode 'internal' -Revoke
    Write-Output 'admin_remote_revoke=passed'
    $result.passed = $true
} catch {
    # Do not put raw IPC, HTTP, SSH or JSON parse errors in the guest evidence.
    $result.error = $phase
} finally {
    if ($service) {
        try {
            $null = Invoke-PmmanAcceptanceIpc $service @{ action = 'prepare_exit' }
            $loggedOut = Invoke-PmmanAcceptanceIpc $service @{ action = 'logout' }
            if ($loggedOut.authenticated -or $loggedOut.cleanupPending) { throw 'Logout failed.' }
            Stop-PmmanAcceptanceProcess $service
        } catch {
            # Parent-loss cleanup remains active if the helper could not
            # confirm teardown. The broker owns all remaining guest processes.
            $result.passed = $false
            if (!$result.error) { $result.error = 'service_cleanup' }
        }
    }
    if ($token) {
        try { Invoke-PmmanMaster $master '/v1/auth/logout' $token }
        catch { $result.passed = $false; if (!$result.error) { $result.error = 'admin_logout' } }
    }
    Write-PmmanAcceptanceResult $OutFile $result
}
if (!$result.passed) {
    Write-Output "public_wireguard_verification=failed stage=$($result.error)"
    exit 1
}
if (!$RevokeOnly) { Write-Output 'public_wireguard_verification=passed' }
