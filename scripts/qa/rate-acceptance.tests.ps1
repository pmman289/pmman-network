# Trusted host unit tests. Compile only approved pure definitions from the AST.
# No application, profile, IPC, process wrapper, network stack or service is run.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$allow = @(
    'Assert-PmmanPublicHost','Get-PmmanPublicBase','Assert-PmmanTestProfile','Get-PmmanRatePayload',
    'Get-PmmanExpectedHeaders','Assert-PmmanMasterStatus','Invoke-RateWrite','Get-RateGatewayRow',
    'Get-RateAddress','Get-RateScenario','Get-RateLimit','Test-RateEqual','Get-RateNode','Assert-RateEntry',
    'Get-RateLease','Assert-RateTransition','Assert-RateProxy','Get-RateTraffic','Assert-RateRoute','Read-RateResponse','Assert-Limited'
)
$loaded = @()
foreach ($name in @('windows-acceptance.psm1','verify-txgz-rate-limit.ps1')) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $root $name), [ref]$null, [ref]$errors)
    if ($errors.Count) { throw "Invalid PowerShell syntax in $name" }
    foreach ($fn in $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)) {
        if ($fn.Name -in $allow) {
            $loaded += $fn.Name
            . ([scriptblock]::Create($fn.Extent.Text))
        }
    }
}
if (Compare-Object $allow $loaded) { throw 'Incomplete function allowlist.' }

$script:count = 0
function Check([bool]$Value, [string]$Case) {
    if (!$Value) { throw "Failed $Case" }
    $script:count++
}
function Reject([scriptblock]$Case, [string]$Name) {
    $failed = $false
    try { $null = & $Case } catch { $failed = $true }
    Check $failed $Name
}

$source = $ast.Extent.Text
$calls = @($ast.FindAll({ param($node) $node -is [Management.Automation.Language.CommandAst] }, $true) |
    ForEach-Object { $_.GetCommandName() })
Check ($calls[0] -eq 'Import-Module' -and $calls[1] -eq 'Join-Path' -and $calls[2] -eq 'Assert-PmmanAcceptanceGuest') 'guest guard first'
Check ($source.Contains('if (!$PublicAcceptance)') -and $source.Contains('if (!$DeploymentPath -or !$CredentialsPath)')) 'explicit inputs'
Check ($source.IndexOf('Assert-PmmanTestProfile') -lt $source.IndexOf("phase = 'admin_login'")) 'validate both profiles first'
Check ($source -notmatch 'Start-Transcript|Start-Process|Stop-Process|Invoke-RestMethod|Invoke-WebRequest|ssh\.exe|RunAs|\.Exception\.Message|catch\s*\{\s*\}|txgz-a|txgz-credentials') 'no ambient targets or raw logging'
Check ($source.Contains('Set-RateLimit $run.Original.Limit -Restore') -and $source.Contains('$result.cleanup_errors') -and
       $source.IndexOf('txgz_rate_limit_verification=passed') -gt $source.IndexOf("action = 'logout'")) 'cleanup before success'
Check (@($calls -eq 'Measure-RatePair').Count -eq 2) 'repeat both transfers on heartbeat'
Check ($source.Contains('-NodeRate $Limit -ExpectedRate $before.Limit') -and @($calls -eq 'Invoke-RateWrite').Count -eq 1) 'conditional write and restore'

$serverKey = ('A' * 43) + '='
$clientKey = ('B' * 43) + '='
$entry = @{ entry_id = 'test-default'; wireguard_endpoint = 'wg.test.example:21000'; probe_endpoint = 'probe.test.example:21001' }
$node = @{ id = 'test'; public_key = $serverKey; interface = 'pmman1'; route_table = '123'; entries = @($entry) }
$spec = @{ exclusive = $true; node_id = 'test'; entry_id = 'test-default'; client_user = 'qa'
    probe_ipv4 = '172.22.1.4'; probe_ipv6 = 'fd88::4'; probe_port = 18081 }
$deployment = @{ profile = 'test'; master = 'https://master.test.example'; rate_test = $spec; nodes = @($node) }
$credentials = @{ profile = 'test'; master = $deployment.master; client_user = 'qa'; client_password = 'unit'
    admin_user = 'operator'; admin_password = 'unit' }
Check ((Assert-PmmanTestProfile $deployment $credentials) -ceq $deployment.master) 'matching test credentials'
foreach ($bad in @('https://NETWORK.PMMAN.TECH./test','http://test.example','https://localhost','https://[::1]')) {
    $a = $deployment.Clone()
    $b = $credentials.Clone()
    $a.master = $b.master = $bad
    Reject { Assert-PmmanTestProfile $a $b } 'forbidden master'
}
foreach ($bad in @(@{profile = 'test'; master = 'https://different.example'}, @{profile = 'production'; master = $deployment.master},
        @{master = $deployment.master}, @{profile = 'test'})) {
    Reject { Assert-PmmanTestProfile $deployment $bad } 'mismatched credential scope'
}
$scenario = Get-RateScenario $deployment $credentials
Check ($scenario.Node.id -ceq 'test' -and $scenario.EntryId -ceq 'test-default' -and $scenario.IPv6 -ceq 'fd88::4') 'declared endpoints'
$inferred = $deployment.Clone()
$inferred.nodes = @(@{id = 'test'; public_key = $serverKey; wireguard_endpoint = $entry.wireguard_endpoint
    probe_endpoint = $entry.probe_endpoint })
Check ((Get-RateScenario $inferred $credentials).EntryId -ceq 'test-default') 'implicit default entry'
$inferred.nodes[0].entries = @()
Reject { Get-RateScenario $inferred $credentials } 'explicitly empty entry list'
foreach ($patch in @(@{exclusive = $false}, @{exclusive = 'true'}, @{client_user = 'other'}, @{entry_id = 'missing'},
        @{node_id = 'test/other'}, @{probe_ipv4 = '127.0.0.1'}, @{probe_ipv4 = '10.1'}, @{probe_ipv4 = '172.32.0.1'},
        @{probe_ipv6 = '::ffff:10.0.0.1'}, @{probe_ipv6 = 'fd88::4%2'}, @{probe_ipv6 = '2001:db8::1'},
        @{probe_port = 80}, @{probe_port = '18081'}, @{probe_port = 65536})) {
    $bad = $deployment.Clone()
    $bad.rate_test = $spec.Clone()
    foreach ($field in $patch.Keys) { $bad.rate_test[$field] = $patch[$field] }
    Reject { Get-RateScenario $bad $credentials } 'invalid exclusive scenario'
}

$zero = @{ uploadMbps = 0; downloadMbps = 0 }
$initial = @{ uploadMbps = 2; downloadMbps = 3 }
$online = @{ uploadMbps = 1; downloadMbps = 1 }
$nodePath = '/v1/admin/nodes/test'
$headers = Get-PmmanExpectedHeaders rate $nodePath -ExpectedRate $initial
Check ($headers.Count -eq 1 -and $headers['x-pmman-expected-node-rate'] -ceq '2:3') 'expected upload then download'
$headers = Get-PmmanExpectedHeaders rate $nodePath -ExpectedRate @{ uploadMbps = 0; downloadMbps = [long]100000 }
Check ($headers['x-pmman-expected-node-rate'] -ceq '0:100000') 'unlimited and maximum expected rates'
Reject { Get-PmmanExpectedHeaders rate $nodePath } 'missing rate condition'
Reject { Get-PmmanExpectedHeaders nodes '/v1/admin/nodes' -ExpectedRate $zero } 'no rate condition on node list'
Reject { Get-PmmanExpectedHeaders rate $nodePath -ExpectedDevice @{} -ExpectedRate $zero } 'mixed preconditions'
foreach ($bad in @(@{uploadMbps=0},@{uploadMbps=0;downloadMbps=1;enabled=$true},@{uploadMbps=100001;downloadMbps=1},
    @{uploadMbps=0;downloadMbps=-1},@{uploadMbps=1;downloadMbps=$false},@{uploadMbps='0';downloadMbps=0},
    @{uploadMbps=1;downloadMbps=@(0)},@{uploadMbps=1;downloadMbps=1.5})) {
    Reject { Get-PmmanExpectedHeaders rate $nodePath -ExpectedRate $bad } 'invalid rate precondition'
}
$row = [pscustomobject]@{ nodeId = 'test'; serverPublicKey = $serverKey; rateLimit = $zero; wireguardInterface = 'pmman1'
    routeTable = '123'; enabled = $true; connectable = $true; healthy = $true; registered = $true
    network = @{ gateway_ipv4 = '172.22.1.1/24'; gateway_ipv6 = 'fd88::1/64'; dns_servers = @('fd88::1') } }
$baseline = Get-RateNode $scenario @($row, [pscustomobject]@{ nodeId='other' })
Check (Test-RateEqual $baseline.Limit $zero) 'unlimited original'
$fromJson = ConvertFrom-Json -InputObject (ConvertTo-Json -InputObject @($row) -Depth 6)
Check (Test-RateEqual (Get-RateNode $scenario $fromJson).Limit $zero) 'JSON node list'
Reject { Get-RateNode $scenario @($row,$row) } 'ambiguous node'
Reject { Get-RateNode $scenario @($row,[pscustomobject]@{ nodeId='other';network=@{gateway_ipv4='172.22.1.4/24'} }) } 'another gateway'
foreach ($field in @('enabled','connectable','healthy','registered','serverPublicKey','routeTable','wireguardInterface')) {
    $bad = $row.PSObject.Copy()
    $bad.$field = $false
    Reject { Get-RateNode $scenario @($bad) $baseline } "unsafe setting $field"
}
$row.network.gateway_ipv6 = 'fd88::4/64'
Reject { Get-RateNode $scenario @($row) $baseline } 'probe on gateway'
$row.network.gateway_ipv6 = 'fd88::1/64'
$row.rateLimit = $online
Check (Test-RateEqual (Get-RateNode $scenario @($row) $baseline).Limit $online) 'rate may change'
$row.network.dns_servers = @('fd88::2')
Reject { Get-RateNode $scenario @($row) $baseline -Restore } 'reject changed admin settings'
$row.network.dns_servers = @('fd88::1')
$row.healthy = $false
Check (Test-RateEqual (Get-RateNode $scenario @($row) $baseline -Restore).Limit $online) 'rollback tolerates stale health'
$row.enabled = $false
Reject { Get-RateNode $scenario @($row) $baseline -Restore } 'rollback cannot re-enable a disabled node'
$row.enabled = $true
foreach ($bad in @($null, @{ uploadMbps = 1 }, @{ uploadMbps = -1; downloadMbps = 1 },
        @{ uploadMbps = 100001; downloadMbps = 1 }, @{ uploadMbps = 1.5; downloadMbps = 1 })) {
    Reject { Get-RateLimit $bad } 'malformed node limit'
}
$run = @{ Original = $baseline; Confirmed = $initial; Pending = $online }
Assert-RateTransition $initial $run
Assert-RateTransition $initial $run -Restore
Assert-RateTransition $online $run -Restore
Assert-RateTransition $zero $run -Restore
Reject { Assert-RateTransition $online $run } 'unconfirmed update cannot proceed'
Reject { Assert-RateTransition @{uploadMbps=2; downloadMbps=8} $run -Restore } 'do not overwrite third-party settings'
$write = @{ Original = $baseline; Confirmed = $initial }
Reject { Invoke-RateWrite $write $initial $online { throw [TimeoutException]::new() } } 'ambiguous write'
Check ($write.Attempted -and !$write.Conflict -and (Test-RateEqual $write.Pending $online)) 'timeout preserves possible committed value'
Assert-RateTransition $online $write -Restore
Reject { Invoke-RateWrite $write $online $zero { throw [TimeoutException]::new() } } 'ambiguous restore'
Check ((Test-RateEqual $write.Confirmed $online) -and (Test-RateEqual $write.Pending $zero)) 'remember observed limit during restore'
Assert-RateTransition $online $write -Restore
foreach ($restore in @($true,$false)) {
    $write = @{ Original = $baseline; Confirmed = $initial }
    $destination = if ($restore) { $zero } else { $online }
    Reject { Invoke-RateWrite $write $initial $destination { Assert-PmmanMasterStatus rate 412 } } 'concurrent change during POST'
    Check ($write.Attempted -and $write.Conflict -and $null -eq $write.Pending) 'conflict is a definite refusal'
    Reject { Assert-RateTransition $initial $write -Restore } 'do not overwrite an intervening matching value'
    Reject { Assert-RateTransition $online $write -Restore } 'do not restore a rejected mutation'
    Assert-RateTransition $zero $write -Restore
}
Assert-PmmanMasterStatus rate 200
Reject { Assert-PmmanMasterStatus rate 204 } 'write response must include node settings'
$body = Get-PmmanRatePayload $baseline.Limit
Check ($body.Count -eq 2 -and $body.enabled -and (Test-RateEqual $body.rate_limit $zero)) 'minimal restore payload'
$directoryEntry = @{ entryId = 'test-default'; nodeId = 'test-default'; physicalNodeId = 'test'; healthy = $true
    nodeHealthy = $true; wireguardEndpoint = $entry.wireguard_endpoint; probeEndpoint = $entry.probe_endpoint; probeMode = 'udp' }
$status = @{ nodes = @($directoryEntry); selectedNodeId = 'test-default'; nodeSelection = 'manual'
    deviceId = '031e1f1e-3ebc-4419-9dd9-6630af1d90de'; ipv4 = '172.22.1.7/32'; ipv6 = 'fd88::7/128' }
Assert-RateEntry $scenario $status
foreach ($field in @('entryId','physicalNodeId','wireguardEndpoint','probeEndpoint','probeMode','healthy','nodeHealthy')) {
    $bad = $status.Clone()
    $bad.nodes = @($directoryEntry.Clone())
    $bad.nodes[0][$field] = 'unexpected'
    Reject { Assert-RateEntry $scenario $bad } "mismatched entry $field"
}
$account = @{ userId = 'id'; username = 'qa' }
$device = @{ device_id = $status.deviceId; user_id = 'id'; username = 'qa'; node_id = 'test'; entry_id = 'test-default'
    ipv4 = '172.22.1.7'; ipv6 = 'fd88::7'; ipv4_mode = 'internal'; ipv6_mode = 'internal'
    public_key = $clientKey; config_version = 1; status = 'active' }
$foreign = @{ device_id = 'other'; user_id = 'other'; username = 'other'; node_id = 'other'; status = 'active' }
Get-RateLease $scenario $account @($foreign)
Reject { Get-RateLease $scenario $account @(@{}) } 'unknown record'
Reject { Get-RateLease $scenario $account @(@{status='active'; user_id='other'}) } 'incomplete device identity'
Reject { Get-RateLease $scenario $account @($device) } 'busy account'
$foreign.node_id = 'test'
Reject { Get-RateLease $scenario $account @($foreign) } 'other user on target'
Reject { Get-RateLease $scenario $account @($device,$foreign) $status $clientKey } 'other active device before change'
$lease = Get-RateLease $scenario $account @($device) $status $clientKey
Check ($lease.config_version -eq 1) 'confirmed device'
$null = Get-RateLease $scenario $account @($device) $status $clientKey $lease -AllowIdle
$null = Get-RateLease $scenario $account @() $status $clientKey $lease -AllowIdle
Reject { Get-RateLease $scenario $account @($foreign) $status $clientKey $lease -AllowIdle } 'rollback with unrelated lease'
foreach ($field in @('device_id','user_id','username','node_id','entry_id','ipv4','ipv6','public_key','config_version')) {
    $changed = $device.Clone()
    $changed[$field] = '2'
    Reject { Get-RateLease $scenario $account @($changed) $status $clientKey $lease } "wrong lease $field"
}
Reject { Get-RateLease $scenario $account @($device) $status $clientKey $lease -Revoked } 'still active'
$revoked = $device.Clone()
$revoked.status = 'revoked'
$null = Get-RateLease $scenario $account @($revoked) $status $clientKey $lease -Revoked
Assert-RateProxy "$serverKey 127.0.0.1:33000" $serverKey
Reject { Assert-RateProxy "$serverKey 127.0.0.1:0" $serverKey } 'invalid endpoint port'
Reject { Assert-RateProxy "$clientKey 127.0.0.1:33000" $serverKey } 'wrong peer'
Reject { Assert-RateProxy "$serverKey 192.0.2.1:33000" $serverKey } 'bypass'
$traffic = Get-RateTraffic "$serverKey 12345678901 6789" $serverKey
Check ($traffic.Rx -eq 12345678901 -and $traffic.Tx -eq 6789) 'dual-direction gateway counters'
Reject { Get-RateTraffic "$clientKey 0 0" $serverKey } 'wrong traffic peer'
Reject { Get-RateTraffic "$serverKey 123 456 $clientKey 0 0" $serverKey } 'unexpected peer'
$otherKey = $serverKey.ToLowerInvariant()
$line = [string][char]10
$tab = [string][char]9
$crlf = [string][char]13 + $line
$proxy = "$serverKey$($tab)127.0.0.1:33000"
$relay = "$clientKey$($tab)127.0.0.1:11000"
$gatewayCounters = "$serverKey$($tab)17$($tab)23"
$relayCounters = "$clientKey 9999999999 8888888888"
Assert-RateProxy (@($relay,$proxy,"$otherKey [2001:db8::1]:65535",'') -join $crlf) $serverKey
Assert-RateProxy (@("$otherKey (none)",$proxy,"$clientKey 192.0.2.2:87") -join $line) $serverKey
$mixed = Get-RateTraffic (@($relayCounters,$gatewayCounters,"$otherKey 77 66",'') -join $crlf) $serverKey
Check ($mixed.Rx -eq 17 -and $mixed.Tx -eq 23) 'gateway only, case sensitive and independent of row order'
$mixed = Get-RateTraffic (@("$serverKey 0 0","$clientKey 18446744073709551615 0") -join $line) $serverKey
Check ($mixed.Rx -eq 0 -and $mixed.Tx -eq 0) 'relay counters do not establish gateway traffic'
foreach ($bad in @("$serverKey 127.0.0.1:65536","$serverKey 127.0.0.1:01","$serverKey 127.0.0.2:80",
    "$serverKey (none)","$serverKey [::1]:99","$serverKey 192.0.2.1:33000","$otherKey 127.0.0.1:33000",
    "$proxy$line$proxy","$proxy$line$relay","$proxy$line$line$otherKey (none)","$proxy$line$otherKey 10.1:2",
    "$proxy$line$otherKey [::fffg]:100","$proxy$line$otherKey 127.0.0.1:0","$proxy$line$otherKey 1 2",
    "$serverKey$($line)127.0.0.1:33000","$proxy$line$otherKey 127.0.0.1:24 extra")) {
    Reject { Assert-RateProxy "$relay$line$bad" $serverKey } 'ambiguous endpoint, gateway bypass or malformed row'
}
foreach ($bad in @("$otherKey 1 2","$gatewayCounters$line$gatewayCounters","$gatewayCounters$line$relayCounters",
    "$gatewayCounters$line$otherKey 0 -1","$gatewayCounters$line$otherKey 1 18446744073709551616",
    "$gatewayCounters$line$otherKey 0 1 tail","$gatewayCounters$line$line$otherKey 0 1","$gatewayCounters$line$otherKey 0",
    "$gatewayCounters$line$otherKey 1.5 4","$serverKey 1$($line)2","$gatewayCounters$line! 0 0")) {
    Reject { Get-RateTraffic "$relayCounters$line$bad" $serverKey } 'missing, duplicate, truncated or malformed counter row'
}
$routes = @(@{ InterfaceAlias='pmman'; IPAddress='fd88::7' }, @{ InterfaceAlias='pmman'; DestinationPrefix='fd88::/64' })
Assert-RateRoute $routes 'pmman' 'fd88::7'
$routes[1].InterfaceAlias = 'Ethernet'
Reject { Assert-RateRoute $routes 'pmman' 'fd88::7' } 'unrelated route'
$nonce = '1' * 32
$headers = "HTTP/1.0 200 OK$($crlf)X-Pmman-Request: $nonce$($crlf)X-Pmman-Bytes: 128$($crlf)Content-Length: 128$crlf$crlf"
function Check-Reply([string]$Text, [switch]$Upload) {
    $stream = [IO.MemoryStream]::new([Text.Encoding]::ASCII.GetBytes($Text))
    try { Read-RateResponse $stream $nonce 128 -Upload:$Upload }
    finally { $stream.Dispose() }
}
Check-Reply $headers
Check-Reply ($headers.Replace('Length: 128','Length: 0')) -Upload
foreach ($bad in @($headers.Trim(), $headers.Replace('200','404'), $headers.Replace($nonce,'other'),
        $headers.Replace('Length: 128','Length: 127'), $headers.Replace('Bytes: 128','Bytes: 0'),
        $headers.Replace('Content-Length:',"Content-Length: 128$($crlf)Content-Length:"))) {
    Reject { Check-Reply $bad } 'reject wrong acknowledgement'
}
Assert-Limited 2.87 3
Assert-Limited 0.94 1 1.88
foreach ($bad in @(0.1,1.7,[double]::NaN)) { Reject { Assert-Limited $bad 1 } 'implausible speed' }
Reject { Assert-Limited 1.1 1 1.0 } 'must slow down'
Write-Output "rate_acceptance_contracts=passed assertions=$count"
