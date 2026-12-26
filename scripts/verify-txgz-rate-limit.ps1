# Dedicated test node, account and in-tunnel business host only. The guest
# never starts the fixture, logs in to a node or changes its own routes.
param(
    [switch]$PublicAcceptance,
    [string]$DeploymentPath,
    [string]$CredentialsPath,
    [string]$ServicePath,
    [string]$OutFile,
    [ValidateRange(2,100000)][int]$UploadMbps = 2,
    [ValidateRange(2,100000)][int]$DownloadMbps = 3,
    [ValidateRange(1048576,16777216)][int]$PayloadBytes = 8388608
)

$ErrorActionPreference = 'Stop'
if (!$PublicAcceptance) { throw 'Explicit -PublicAcceptance in a network-enabled broker guest is required.' }
if (!$DeploymentPath -or !$CredentialsPath) { throw 'Supply both test deployment and credentials paths.' }
Import-Module (Join-Path $PSScriptRoot 'windows-acceptance.psm1') -Force -Scope Local
Assert-PmmanAcceptanceGuest

function Get-RateAddress {
    param([string]$Value, [int]$Bits, [switch]$Probe)
    $parts = $Value.Split('/')
    $ip = [Net.IPAddress]::Parse($parts[0])
    $bytes = $ip.GetAddressBytes()
    if ($parts.Count -gt 2 -or ($parts.Count -eq 2 -and ($Probe -or $parts[1] -cne [string]$Bits)) -or
        $bytes.Length * 8 -ne $Bits -or $parts[0].Contains('%') -or ($Bits -eq 32 -and $parts[0] -cne $ip.ToString()) -or
        [Net.IPAddress]::IsLoopback($ip) -or $ip.IsIPv4MappedToIPv6 -or $ip.Equals([Net.IPAddress]::Any) -or
        $ip.Equals([Net.IPAddress]::IPv6Any)) { throw 'Expected a host address of the requested family.' }
    if ($Probe) {
        $private = if ($Bits -eq 32) {
            $bytes[0] -eq 10 -or ($bytes[0] -eq 172 -and $bytes[1] -in 16..31) -or ($bytes[0] -eq 192 -and $bytes[1] -eq 168)
        } else { ($bytes[0] -band 254) -eq 252 }
        if (!$private) { throw 'The business probe must use dedicated RFC 1918 and ULA addresses.' }
    }
    return $ip.ToString()
}

function Get-RateScenario {
    param($Deployment, $Credentials)
    $test = $Deployment.rate_test
    foreach ($field in @('client_user','client_password','admin_user','admin_password')) {
        if ($Credentials.$field -isnot [string] -or [string]::IsNullOrWhiteSpace($Credentials.$field)) {
            throw 'Missing dedicated test credentials.'
        }
    }
    if ($test.exclusive -isnot [bool] -or !$test.exclusive -or $test.client_user -isnot [string] -or
        $test.client_user -cne $Credentials.client_user -or $Credentials.admin_user -eq $Credentials.client_user -or
        $test.node_id -isnot [string] -or $test.node_id -cnotmatch '\A[A-Za-z0-9_-]{1,64}\z' -or $test.node_id -ceq 'legacy' -or
        $test.entry_id -isnot [string] -or $test.entry_id -cnotmatch '\A[A-Za-z0-9_-]{1,97}\z' -or
        ($test.probe_port -isnot [int] -and $test.probe_port -isnot [long]) -or
        $test.probe_port -lt 1024 -or $test.probe_port -gt 65535) {
        throw 'Expected an exclusive node, account, entry and business port.'
    }
    $rows = @($Deployment.nodes | Where-Object { $_.id -ceq $test.node_id })
    if ($rows.Count -ne 1 -or $rows[0].public_key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z') {
        throw 'The unique node identity and public key are required.'
    }
    $node = $rows[0]
    if ($null -ne $node.entries) {
        $entries = @($node.entries | Where-Object { $_.entry_id -ceq $test.entry_id })
        if ($entries.Count -ne 1) { throw 'Expected one matching entry.' }
        $entry = $entries[0]
    } else {
        if ($test.entry_id -cne "$($node.id)-default") { throw 'Unexpected default entry.' }
        $entry = $node
    }
    $mode = if ($null -eq $entry.probe_mode) { 'udp' } else { $entry.probe_mode }
    if ($mode -cnotin @('icmp','udp') -or ($null -ne $entry.enabled -and
        ($entry.enabled -isnot [bool] -or !$entry.enabled))) { throw 'The test entry is unavailable.' }
    foreach ($endpoint in @($entry.wireguard_endpoint, $entry.probe_endpoint)) {
        if ($endpoint -isnot [string] -or $endpoint -cnotmatch '\A(\[[0-9a-fA-F:]+\]|[A-Za-z0-9.-]+):([1-9][0-9]{0,4})\z' -or
            [int]$Matches[2] -gt 65535) { throw 'Invalid entry endpoint.' }
        Assert-PmmanPublicHost $Matches[1].Trim('[',']')
    }
    return [pscustomobject]@{
        Node = $node; Entry = $entry; EntryId = $test.entry_id; Mode = $mode; Port = $test.probe_port
        IPv4 = Get-RateAddress $test.probe_ipv4 32 -Probe
        IPv6 = Get-RateAddress $test.probe_ipv6 128 -Probe
    }
}

function Get-RateLimit {
    param($Value)
    foreach ($field in @('uploadMbps','downloadMbps')) {
        if (($Value.$field -isnot [int] -and $Value.$field -isnot [long]) -or
            $Value.$field -lt 0 -or $Value.$field -gt 100000) { throw 'Invalid node limit.' }
    }
    return @{ uploadMbps = [int]$Value.uploadMbps; downloadMbps = [int]$Value.downloadMbps }
}

function Test-RateEqual {
    param($Left, $Right)
    return $null -ne $Left -and $null -ne $Right -and
        $Left.uploadMbps -eq $Right.uploadMbps -and $Left.downloadMbps -eq $Right.downloadMbps
}

function Get-RateNode {
    param($Scenario, [object[]]$Rows, $Original, [switch]$Restore)
    $nodes = @($Rows | Where-Object { $_.nodeId -ceq $Scenario.Node.id })
    $row = $nodes[0]
    if ($nodes.Count -ne 1 -or $row.serverPublicKey -cne $Scenario.Node.public_key -or
        ($Scenario.Node.interface -and $row.wireguardInterface -cne $Scenario.Node.interface) -or
        ($Scenario.Node.route_table -and $row.routeTable -cne $Scenario.Node.route_table)) {
        throw 'Unexpected physical node identity.'
    }
    foreach ($flag in @('registered','enabled','connectable','healthy')) {
        if ($row.$flag -isnot [bool] -or (!$row.$flag -and !($Restore -and $flag -eq 'healthy'))) {
            throw 'The node is unavailable.'
        }
    }
    if (!$Restore) {
        foreach ($network in $Rows.network) {
            foreach ($address in @($network.gateway_ipv4, $network.gateway_ipv6) + @($network.dns_servers)) {
                if ($address -and [Net.IPAddress]::Parse($address.Split('/')[0]).ToString() -in @($Scenario.IPv4, $Scenario.IPv6)) {
                    throw 'The probe must be a separate business host.'
                }
            }
        }
    }
    # Compare the stable administrator settings. Exclude the changing heartbeat,
    # health and rate fields, and never round-trip this snapshot through POST.
    $settings = $row | Select-Object nodeId,name,region,serverPublicKey,wireguardInterface,routeTable,network,
        wireguardEndpoint,probeEndpoint,portForwardSnatIpv4,enabled,connectable,registered | ConvertTo-Json -Depth 32 -Compress
    if ($Original -and $settings -cne $Original.Settings) { throw 'Node settings changed during acceptance.' }
    return [pscustomobject]@{ Settings = $settings; Limit = Get-RateLimit $row.rateLimit }
}

function Assert-RateEntry {
    param($Scenario, $Status)
    $entries = @($Status.nodes | Where-Object { $_.entryId -ceq $Scenario.EntryId })
    $entry = $entries[0]
    if ($entries.Count -ne 1 -or $entry.physicalNodeId -cne $Scenario.Node.id -or
        $entry.nodeId -cne $Scenario.EntryId -or $entry.wireguardEndpoint -cne $Scenario.Entry.wireguard_endpoint -or
        $entry.probeEndpoint -cne $Scenario.Entry.probe_endpoint -or $entry.probeMode -cne $Scenario.Mode -or
        $entry.healthy -isnot [bool] -or !$entry.healthy -or $entry.nodeHealthy -isnot [bool] -or !$entry.nodeHealthy -or
        $Status.selectedNodeId -cne $Scenario.EntryId -or $Status.nodeSelection -cne 'manual') {
        throw 'Unexpected selected access entry.'
    }
}

function Get-RateLease {
    param($Scenario, $Account, [object[]]$Devices, $Status, [string]$Key, $Previous, [switch]$Revoked, [switch]$AllowIdle)
    $active = @($Devices | Where-Object {
        if ($_.status -isnot [string] -or $_.status -cnotin @('active','revoked','released') -or
            !$_.user_id -or !$_.username -or !$_.node_id -or !$_.device_id) { throw 'Ambiguous device directory.' }
        $_.status -ceq 'active' -and ($_.node_id -ceq $Scenario.Node.id -or
            $_.user_id -ceq $Account.userId -or $_.username -ceq $Account.username)
    })
    if ($AllowIdle -and !$active.Count) { return }
    if (!$Status) {
        if ($active.Count) { throw 'The dedicated node or account is in use.' }
        return
    }
    $rows = @($Devices | Where-Object { $_.device_id -ceq $Status.deviceId })
    $device = $rows[0]
    $expected = if ($Revoked) { 'revoked' } else { 'active' }
    if ($rows.Count -ne 1 -or $device.status -cne $expected -or $active.Count -ne [int](!$Revoked) -or
        $Status.deviceId -cnotmatch '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z' -or
        $device.node_id -cne $Scenario.Node.id -or $device.entry_id -cne $Scenario.EntryId -or
        $device.user_id -cne $Account.userId -or $device.username -cne $Account.username -or
        $Key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or $device.public_key -cne $Key -or
        $device.ipv4_mode -cne 'internal' -or $device.ipv6_mode -cne 'internal' -or
        (Get-RateAddress $device.ipv4 32) -cne (Get-RateAddress $Status.ipv4 32) -or
        (Get-RateAddress $device.ipv6 128) -cne (Get-RateAddress $Status.ipv6 128) -or
        [long]$device.config_version -lt 1 -or ($Previous -and ($device.config_version -ne $Previous.config_version -or
            $device.public_key -cne $Previous.public_key -or $device.device_id -cne $Previous.device_id))) {
        throw 'The exclusive test device or its generation changed.'
    }
    return $device
}

function Assert-RateTransition {
    param($Current, $Run, [switch]$Restore)
    # A timed-out POST may have committed. Roll back only a value this run
    # confirmed or attempted, never an intervening operator's new value.
    if ($Restore -and (Test-RateEqual $Current $Run.Original.Limit)) { return }
    if ($Run.Conflict -or (!(Test-RateEqual $Current $Run.Confirmed) -and
        !($Restore -and (Test-RateEqual $Current $Run.Pending)))) {
        throw 'Unexpected node rate change.'
    }
}

function Invoke-RateWrite {
    param($Run, $Observed, $Requested, [scriptblock]$Write)
    # A timeout is ambiguous. A failed precondition means the concurrent
    # administrator owns the value, even if it equals what we tried to write.
    $Run.Confirmed = $Observed
    $Run.Pending = $Requested
    $Run.Attempted = $true
    try { return & $Write }
    catch {
        if ($_.Exception.Data['PmmanPreconditionFailed']) {
            $Run.Conflict = $true
            $Run.Pending = $null
        }
        throw
    }
}

function Set-RateLimit {
    param([hashtable]$Limit, [switch]$Restore)
    $devices = @(Invoke-PmmanMaster $master '/v1/admin/devices' $token)
    if (!$lease) { Get-RateLease $scenario $account $devices }
    else { $null = Get-RateLease $scenario $account $devices $connected $key $lease -AllowIdle:$Restore }
    $before = Get-RateNode $scenario @(Invoke-PmmanMaster $master '/v1/admin/nodes' $token) $run.Original -Restore:$Restore
    Assert-RateTransition $before.Limit $run -Restore:$Restore
    if (Test-RateEqual $before.Limit $Limit) { return }
    $response = Invoke-RateWrite $run $before.Limit $Limit {
        Invoke-PmmanMaster -Base $master -Path "/v1/admin/nodes/$($scenario.Node.id)" -Token $token -NodeRate $Limit -ExpectedRate $before.Limit
    }
    $posted = Get-RateNode $scenario @($response) $run.Original -Restore:$Restore
    $after = Get-RateNode $scenario @(Invoke-PmmanMaster $master '/v1/admin/nodes' $token) $run.Original -Restore:$Restore
    if (!(Test-RateEqual $posted.Limit $Limit) -or !(Test-RateEqual $after.Limit $Limit)) {
        throw 'The updated rate was not confirmed.'
    }
    $run.Confirmed = $Limit
    $run.Pending = $null
}

function Get-RateGatewayRow {
    param([string]$Observation, [string]$ServerKey, [ValidateSet('endpoints','transfer')][string]$Field)
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $gateway = $null
    # wg show prints one row per peer. Parse the entire table, including
    # relay peers after the gateway, before accepting any observation.
    foreach ($line in (($Observation -creplace '\r?\n\z','') -split '\r?\n')) {
        $columns = $line -split '[ \t]+'
        $peer = $columns[0]
        if ($peer -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or !$seen.Add($peer)) {
            throw 'Invalid or duplicate WireGuard peer.'
        }
        if ($Field -eq 'transfer') {
            if ($columns.Count -ne 3 -or $columns[1] -cnotmatch '\A(0|[1-9][0-9]{0,19})\z' -or
                $columns[2] -cnotmatch '\A(0|[1-9][0-9]{0,19})\z') { throw 'Invalid WireGuard counters.' }
            $value = @{ Rx = [uint64]::Parse($columns[1]); Tx = [uint64]::Parse($columns[2]) }
        } else {
            if ($columns.Count -ne 2) { throw 'Invalid WireGuard endpoint row.' }
            $value = $columns[1]
            if ($value -cne '(none)') {
                if ($value -cnotmatch '\A([0-9.]+|\[[0-9a-fA-F:.]+(?:%[0-9]+)?\]):([1-9][0-9]{0,4})\z' -or
                    [int]$Matches[2] -gt 65535) { throw 'Invalid WireGuard endpoint.' }
                $address = $Matches[1]
                $ip = [Net.IPAddress]::Parse($address.Trim('[',']'))
                if (($address.StartsWith('[') -and $ip.AddressFamily -ne 'InterNetworkV6') -or
                    (!$address.StartsWith('[') -and $ip.ToString() -cne $address)) { throw 'Invalid WireGuard address.' }
            }
        }
        if ($peer -ceq $ServerKey) { $gateway = $value }
    }
    if ($null -eq $gateway) { throw 'The WireGuard gateway peer is missing.' }
    return $gateway
}

function Assert-RateProxy {
    param([string]$Endpoints, [string]$ServerKey)
    $gateway = Get-RateGatewayRow $Endpoints $ServerKey endpoints
    if (!$gateway.StartsWith('127.0.0.1:', [StringComparison]::Ordinal)) {
        throw 'Expected the gateway peer to use the local limiter.'
    }
}

function Read-RateWireGuard {
    param([ValidateSet('public-key','endpoints','transfer')][string]$Field)
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $wg
    $info.Arguments = "show $tunnel $Field"
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $child = [Diagnostics.Process]::Start($info)
    try {
        $output = $child.StandardOutput.ReadToEndAsync()
        $diagnostic = $child.StandardError.ReadToEndAsync()
        if (!$child.WaitForExit(10000)) {
            $child.Kill()
            $null = $child.WaitForExit(3000)
            throw 'WireGuard observation timed out.'
        }
        if ($child.ExitCode -ne 0 -or $diagnostic.Result -or !$output.Result) { throw 'WireGuard observation failed.' }
        if ($Field -eq 'public-key') { return $output.Result.Trim() }
        return $output.Result
    } finally { $child.Dispose() }
}

function Get-RateTraffic {
    param([string]$Observation, [string]$ServerKey)
    return Get-RateGatewayRow $Observation $ServerKey transfer
}

function Assert-RateRoute {
    param([object[]]$Rows, [string]$Tunnel, [string]$Source)
    $sourceRows = @($Rows | Where-Object { $_.IPAddress -and [Net.IPAddress]::Parse($_.IPAddress).ToString() -ceq $Source })
    $routes = @($Rows | Where-Object { $_.DestinationPrefix })
    if ($sourceRows.Count -ne 1 -or !$routes.Count -or @($Rows | Where-Object { $_.InterfaceAlias -cne $Tunnel }).Count) {
        throw 'The business host is not routed through this tunnel and source address.'
    }
}

function Read-RateResponse {
    param([IO.Stream]$Stream, [string]$Challenge, [int]$Bytes, [switch]$Upload)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $header = [Text.StringBuilder]::new()
    $end = [string][char]13 + [char]10 + [char]13 + [char]10
    do {
        $next = $Stream.ReadByte()
        if ($next -lt 0 -or $next -gt 127 -or $header.Length -ge 4096 -or $timer.Elapsed.TotalSeconds -gt 30) {
            throw 'Incomplete or invalid probe response.'
        }
        $null = $header.Append([char]$next)
    } until ($header.Length -ge 4 -and $header.ToString($header.Length - 4, 4) -ceq $end)
    $lines = $header.ToString() -split '\r\n'
    if ($lines[0] -cnotmatch '\AHTTP/1\.[01] 200 ' -or ($lines -match '^Transfer-Encoding\s*:')) {
        throw 'Probe request was not acknowledged.'
    }
    $expected = @{
        'Content-Length' = if ($Upload) { '0' } else { [string]$Bytes }
        'X-Pmman-Request' = $Challenge
        'X-Pmman-Bytes' = [string]$Bytes
    }
    foreach ($field in $expected.Keys) {
        $rows = @($lines -match "^$field\s*:")
        if ($rows.Count -ne 1 -or $rows[0].Split(':',2)[1].Trim() -cne $expected[$field]) {
            throw 'Probe byte count, framing or request identity mismatch.'
        }
    }
}

function Measure-RateTransfer {
    param([switch]$Upload)
    if ($Upload) {
        $target = $scenario.IPv6
        $source = Get-RateAddress $connected.ipv6 128
        $authority = "[$target]"
        $method = 'POST /upload'
    } else {
        $target = $scenario.IPv4
        $source = Get-RateAddress $connected.ipv4 32
        $authority = $target
        $method = 'GET /download'
    }
    if ($source -ceq $target) { throw 'The probe is the local client.' }
    Assert-RateRoute @(Find-NetRoute -RemoteIPAddress $target) $tunnel $source
    $client = [Net.Sockets.TcpClient]::new([Net.IPEndPoint]::new([Net.IPAddress]::Parse($source), 0))
    try {
        $client.ReceiveTimeout = 30000
        $client.SendTimeout = 30000
        if (!$client.ConnectAsync([Net.IPAddress]::Parse($target), $scenario.Port).Wait(10000)) { throw 'Probe connect timeout.' }
        $stream = $client.GetStream()
        $challenge = [guid]::NewGuid().ToString('N')
        $lines = @("$method HTTP/1.1", "Host: $($authority):$($scenario.Port)", "X-Pmman-Request: $challenge", 'Connection: close')
        if ($Upload) { $lines += "Content-Length: $PayloadBytes" }
        $request = [Text.Encoding]::ASCII.GetBytes((($lines + @('', '')) -join [Environment]::NewLine))
        $buffer = [byte[]]::new(65536)
        $done = 0
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $stream.Write($request, 0, $request.Length)
        if (!$Upload) { Read-RateResponse $stream $challenge $PayloadBytes }
        while ($done -lt $PayloadBytes) {
            if ($timer.Elapsed.TotalSeconds -gt 900) { throw 'Transfer deadline exceeded.' }
            $chunk = [Math]::Min($buffer.Length, $PayloadBytes - $done)
            if ($Upload) { $stream.Write($buffer, 0, $chunk) }
            else {
                $chunk = $stream.Read($buffer, 0, $chunk)
                if (!$chunk) { throw 'Truncated download.' }
            }
            $done += $chunk
        }
        # Socket writes can complete before the peer drains its receive buffer.
        if ($Upload) { Read-RateResponse $stream $challenge $PayloadBytes -Upload }
        $timer.Stop()
        if ($stream.ReadByte() -ne -1) { throw 'Trailing probe data.' }
        return $done * 8.0 / $timer.Elapsed.TotalSeconds / 1000000.0
    } finally { $client.Dispose() }
}

function Assert-Limited {
    param([double]$Mbps, [double]$Limit, [double]$Previous)
    if ([double]::IsNaN($Mbps) -or $Mbps -gt ($Limit * 1.35 + 0.25) -or
        $Mbps -lt [Math]::Max(0.05, $Limit * 0.15) -or ($Previous -and $Mbps -ge $Previous)) {
        throw 'The transfer does not demonstrate the expected rate limit.'
    }
}

function Assert-RateConnection {
    param($Status, $Expected)
    Assert-RateEntry $scenario $Status
    if ($Status.state -cne 'connected' -or $Status.tunnelMode -cne 'wireguard' -or $Status.p2pEnabled -isnot [bool] -or
        $Status.p2pEnabled -or !$Status.authenticated -or $Status.cleanupPending -or $Status.serviceUnavailable -or
        $Status.userId -cne $account.userId -or $Status.username -cne $account.username -or
        $Status.deviceId -cne $connected.deviceId -or $Status.ipv4Mode -cne 'internal' -or $Status.ipv6Mode -cne 'internal' -or
        $Status.ipv4 -cne $connected.ipv4 -or $Status.ipv6 -cne $connected.ipv6 -or
        !(Test-RateEqual (Get-RateLimit $Status.nodeRateLimit) $Expected)) {
        throw 'Unexpected live WireGuard session or rate.'
    }
    Assert-RateProxy (Read-RateWireGuard endpoints) $scenario.Node.public_key
}

function Measure-RatePair {
    param($Limit, $Previous)
    $sample = if ($Previous) { 'online' } else { 'initial' }
    Assert-RateConnection (Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }) $Limit
    $before = Get-RateTraffic (Read-RateWireGuard transfer) $scenario.Node.public_key
    $script:phase = "$($sample)_ipv4_download"
    $download = Measure-RateTransfer
    Assert-Limited $download $Limit.downloadMbps $Previous.download_mbps
    $script:phase = "$($sample)_ipv6_upload"
    $upload = Measure-RateTransfer -Upload
    Assert-Limited $upload $Limit.uploadMbps $Previous.upload_mbps
    $script:phase = "$($sample)_gateway_counters"
    $after = Get-RateTraffic (Read-RateWireGuard transfer) $scenario.Node.public_key
    if ($after.Rx - $before.Rx -lt $PayloadBytes -or $after.Tx - $before.Tx -lt $PayloadBytes) {
        throw 'Gateway traffic counters do not cover both payloads.'
    }
    $script:phase = "$($sample)_session"
    Assert-RateConnection (Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }) $Limit
    $null = Get-RateLease $scenario $account @(Invoke-PmmanMaster $master '/v1/admin/devices' $token) $connected $key $lease
    return [ordered]@{
        download_limit = $Limit.downloadMbps; upload_limit = $Limit.uploadMbps
        gateway_rx_bytes = $after.Rx - $before.Rx; gateway_tx_bytes = $after.Tx - $before.Tx
        download_mbps = [Math]::Round($download, 3); upload_mbps = [Math]::Round($upload, 3)
    }
}

$result = [ordered]@{
    passed = $false; payload_bytes = $PayloadBytes; initial = $null; online = $null
    restored = $null; cleanup_errors = @(); error = $null
}
$phase = 'test_profile'
$service = $token = $lease = $connected = $null
$run = @{ Attempted = $false; Pending = $null; Conflict = $false }
try {
    $deployment = Get-Content -LiteralPath $DeploymentPath -Encoding UTF8 -Raw | ConvertFrom-Json
    $credentials = Get-Content -LiteralPath $CredentialsPath -Encoding UTF8 -Raw | ConvertFrom-Json
    $master = Assert-PmmanTestProfile $deployment $credentials
    $scenario = Get-RateScenario $deployment $credentials
    $initial = @{ uploadMbps = $UploadMbps; downloadMbps = $DownloadMbps }
    $online = @{ uploadMbps = 1; downloadMbps = 1 }
    $phase = 'guest_tools'
    if (!$ServicePath) { $ServicePath = Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts\standalone\pmman-network-service.exe' }
    $wg = Join-Path $env:ProgramFiles 'WireGuard\wg.exe'
    if (!(Test-Path -LiteralPath $wg -PathType Leaf)) { throw 'WireGuard is required.' }
    $tunnel = 'pmman-rate-' + [Guid]::NewGuid().ToString('N').Substring(0,12)
    $phase = 'admin_login'
    $admin = Invoke-PmmanMaster -Base $master -Path '/v1/auth/login' -Login @{
        username = $credentials.admin_user; password = $credentials.admin_password
    }
    $token = $admin.token
    if (!$token -or $admin.role -cne 'admin' -or $admin.username -cne $credentials.admin_user -or $admin.must_change_password) {
        throw 'Test administrator unavailable.'
    }
    $phase = 'node_identity'
    $run.Original = Get-RateNode $scenario @(Invoke-PmmanMaster $master '/v1/admin/nodes' $token)
    $run.Confirmed = $run.Original.Limit
    $phase = 'client_login'
    $service = Start-PmmanAcceptanceService $ServicePath $master $tunnel
    $account = Invoke-PmmanAcceptanceIpc $service @{
        action = 'login'; username = $credentials.client_user; password = $credentials.client_password
    }
    if (!$account.authenticated -or $account.role -cne 'user' -or !$account.userId -or
        $account.username -cne $credentials.client_user -or $account.userId -ceq $admin.user_id) {
        throw 'Dedicated test account unavailable.'
    }
    $phase = 'access_entry'
    $null = Invoke-PmmanAcceptanceIpc $service @{ action = 'set_p2p'; p2p_enabled = $false }
    $null = Invoke-PmmanAcceptanceIpc $service @{ action = 'set_traffic_mode'; ipv4_mode = 'internal'; ipv6_mode = 'internal' }
    $selected = Invoke-PmmanAcceptanceIpc $service @{ action = 'select_node'; node_id = $scenario.EntryId }
    Assert-RateEntry $scenario $selected
    $phase = 'initial_limit'
    Set-RateLimit $initial
    $phase = 'exclusive_node'
    Get-RateLease $scenario $account @(Invoke-PmmanMaster $master '/v1/admin/devices' $token)
    $phase = 'connect'
    $connected = Invoke-PmmanAcceptanceIpc $service @{ action = 'connect' }
    Assert-RateConnection $connected $initial
    $phase = 'device_generation'
    $key = Read-RateWireGuard public-key
    $lease = Get-RateLease $scenario $account @(Invoke-PmmanMaster $master '/v1/admin/devices' $token) $connected $key
    $phase = 'initial_transfer'
    $result.initial = Measure-RatePair $initial
    Write-Output "initial_limit_passed upload_mbps=$($result.initial.upload_mbps) download_mbps=$($result.initial.download_mbps)"

    $phase = 'online_limit'
    Set-RateLimit $online
    $phase = 'online_heartbeat'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Seconds 1
        $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'status' }
        if ($status.state -cne 'connected' -or $status.deviceId -cne $connected.deviceId) {
            throw 'The connection changed before the heartbeat.'
        }
        if (Test-RateEqual (Get-RateLimit $status.nodeRateLimit) $online) { break }
    } while ($timer.Elapsed.TotalSeconds -lt 30)
    Assert-RateConnection $status $online
    $phase = 'online_transfer'
    $result.online = Measure-RatePair $online $result.initial
    Write-Output "online_update_passed upload_mbps=$($result.online.upload_mbps) download_mbps=$($result.online.download_mbps)"
} catch {
    # Never expose credentials, raw HTTP/IPC error bodies or JSON parse errors.
    $result.error = $phase
} finally {
    if ($service) {
        try {
            $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'disconnect' }
            if ($status.state -cne 'disconnected' -or $status.cleanupPending) { throw 'Disconnect incomplete.' }
        } catch { $result.cleanup_errors += 'disconnect' }
        try {
            $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'prepare_exit' }
            if ($status.cleanupPending -or $status.tunnelMode) { throw 'Local cleanup incomplete.' }
        } catch { $result.cleanup_errors += 'prepare_exit' }
        try {
            $status = Invoke-PmmanAcceptanceIpc $service @{ action = 'logout' }
            if ($status.authenticated -or $status.cleanupPending -or $status.tunnelMode) { throw 'Logout incomplete.' }
            Stop-PmmanAcceptanceProcess $service
        } catch {
            # Preserve parent-loss recovery if teardown could not be verified.
            $result.cleanup_errors += 'service_logout'
        }
        if ($lease) {
            try {
                $null = Get-RateLease $scenario $account @(Invoke-PmmanMaster $master '/v1/admin/devices' $token) $connected $key $lease -Revoked
                $name = 'WireGuardTunnel$' + $tunnel
                if (Get-CimInstance -ClassName Win32_Service -Filter "Name='$name'") { throw 'The test tunnel remains.' }
            } catch { $result.cleanup_errors += 'lease_or_tunnel' }
        }
    }
    if ($run.Attempted) {
        $result.restored = $false
        foreach ($attempt in 1..3) {
            try {
                Set-RateLimit $run.Original.Limit -Restore
                $result.restored = $true
                break
            } catch {
                if ($run.Conflict) { $result.cleanup_errors += 'rate_conflict'; break }
                if ($attempt -eq 3) { $result.cleanup_errors += 'restore_limit' }
                else { Start-Sleep -Seconds 2 }
            }
        }
    }
    if ($token) {
        try { Invoke-PmmanMaster $master '/v1/auth/logout' $token }
        catch { $result.cleanup_errors += 'admin_logout' }
    }
    if (!$result.error -and $result.cleanup_errors.Count) { $result.error = 'cleanup' }
    $result.passed = !$result.error -and !$result.cleanup_errors.Count -and $result.restored -and $null -ne $result.online
    Write-PmmanAcceptanceResult $OutFile $result
}
if (!$result.passed) {
    Write-Output "txgz_rate_limit_verification=failed stage=$($result.error) cleanup=$($result.cleanup_errors -join ',')"
    exit 1
}
Write-Output 'txgz_rate_limit_verification=passed'
