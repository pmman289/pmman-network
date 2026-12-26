# Pure contract tests for trusted host-side unit runners. Compile a fixed
# allowlist of pure function definitions from the AST, never dot-source a
# guest entry point or load deployment data, native IPC, or process wrappers.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$sources = @(Get-ChildItem -LiteralPath $root -Recurse -File | Where-Object { $_.Extension -in @('.ps1','.psm1') })
foreach ($file in $sources) {
    $tokens = $errors = $null
    $null = [Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw "Invalid PowerShell syntax: $($file.Name) at $($errors[0].Extent.StartLineNumber)" }
}
Write-Output "powershell_parse=passed files=$($sources.Count)"
$pure = @(
    'Assert-PmmanPublicHost', 'Get-PmmanPublicBase', 'Get-PmmanRequestKind', 'Get-PmmanReleaseIdentity', 'Wait-PmmanUpdate',
    'Assert-PmmanInstallerPath', 'Assert-PmmanUpdateHealth', 'Assert-PmmanTestProfile', 'Get-PmmanRatePayload',
    'Assert-TxgzTrafficMode',
    'Assert-TxgzNode', 'Get-TxgzEntries', 'Get-TxgzFastest', 'Get-TxgzAddress',
    'Get-TxgzLease', 'Assert-TxgzGeneration', 'Get-TxgzHandshake', 'Test-TxgzHostRoute', 'Get-TxgzGateway'
)
$loaded = @()
foreach ($name in @('windows-acceptance.psm1','verify-txgz.ps1','verify-client-update.ps1','updates\hyperv-update-acceptance.ps1')) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $root $name), [ref]$null, [ref]$errors)
    if ($errors.Count) { throw "Invalid PowerShell syntax in $name" }
    $source = $ast.Extent.Text
    if ($source -match 'Stop-Process|Start-Transcript|HostKeyAlias=|HostName=|\.Exception\.Message|update_log_tail|Remove-Item -[^\n]*Recurse') {
        throw "Unsafe cleanup, SSH override or unfiltered evidence in $name"
    }
    if ($name -like '*.ps1') {
        $calls = @($ast.FindAll({ param($node) $node -is [Management.Automation.Language.CommandAst] }, $true) |
            ForEach-Object { $_.GetCommandName() })
        if ($calls[0] -ne 'Import-Module' -or $calls[1] -ne 'Join-Path' -or
            $source.IndexOf('Assert-PmmanAcceptanceGuest') -lt 0 -or
            $source.IndexOf('Assert-PmmanAcceptanceGuest') -gt $source.IndexOf('Get-Content')) {
            throw "Missing early guest guard in $name"
        }
        if ($name -like 'verify-*' -and !$source.Contains('if (!$PublicAcceptance)')) {
            throw "Missing public-network opt-in in $name"
        }
    }
    foreach ($fn in $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)) {
        if ($fn.Name -in $pure) {
            $loaded += $fn.Name
            . ([scriptblock]::Create($fn.Extent.Text))
        }
    }
}
if (Compare-Object $loaded $pure) { throw 'The tested function allowlist is incomplete.' }

$script:count = 0
function Assert-Contract([bool]$Value, [string]$Case) {
    if (!$Value) { throw "Failed: $Case" }
    $script:count++
}
function Assert-Rejected([scriptblock]$Case, [string]$Name) {
    $rejected = $false
    try { $null = & $Case } catch { $rejected = $true }
    Assert-Contract $rejected $Name
}

Assert-Contract ((Get-PmmanPublicBase 'https://master.example:443/v1/') -ceq 'https://master.example:443/v1') 'public prefix'
foreach ($bad in @('http://master.example','https://localhost','https://127.0.0.1','https://[::1]',
        'https://192.168.1.1', 'https://172.19.20.1', 'https://10.11.0.1', 'https://[fd12::1]',
        'https://[::ffff:7f00:1]', 'https://wsl', 'https://server.local', 'https://100.64.1.1',
        'https://user@master.example','https://master.example/a/../b','https://master.example/%2e',
        'https://master.example?q=secret','https://master.example#fragment','https://master.example:0')) {
    Assert-Rejected { Get-PmmanPublicBase $bad } 'invalid public master'
}
$manifestApi = '/v1/client/releases/beta/latest?platform=windows&arch=x64'
$qa = @{ profile='acceptance'; master='https://gateway.example.test/' }
Assert-Rejected { Assert-PmmanTestProfile $qa @{profile=@('acceptance');master=$qa.master} } 'profile must be a string'
Assert-Rejected { Assert-PmmanTestProfile @{profile=@('test');master=$qa.master} $qa } 'deployment profile must be a string'
Assert-Contract ((Assert-PmmanTestProfile $qa $qa) -ceq 'https://gateway.example.test') 'explicit test profile'
foreach ($other in @(@{profile='production';master=$qa.master},@{master=$qa.master},@{profile='acceptance'},
    @{profile='test';master=$qa.master},@{profile='acceptance';master='https://other.example.test'})) {
    Assert-Rejected { Assert-PmmanTestProfile $qa $other } 'mismatched profiles'
}
$live = @{ profile='test'; master='https://NETWORK.PMMAN.TECH.:443' }
Assert-Rejected { Assert-PmmanTestProfile $live $live } 'never send acceptance credentials to production'
$live.master = 'https://1.14.226.49'
Assert-Rejected { Assert-PmmanTestProfile $live $live } 'reject the production address too'
Assert-Contract ((Get-PmmanRequestKind '/v1/admin/nodes' $true $false $false) -ceq 'nodes') 'node list'
Assert-Contract ((Get-PmmanRequestKind '/v1/admin/nodes/test-1' $true $false $false $true) -ceq 'rate') 'rate update'
foreach ($endpoint in @('/v1/admin/nodes','/v1/admin/nodes/legacy','/v1/admin/nodes/../cancel','/v1/admin/nodes/test-1/update')) {
    Assert-Rejected { Get-PmmanRequestKind $endpoint $true $false $false $true } 'no other node mutation'
}
$limit = Get-PmmanRatePayload @{uploadMbps=0;downloadMbps=100000}
Assert-Contract ($limit.enabled -and $limit.rate_limit.uploadMbps -eq 0 -and $limit.rate_limit.downloadMbps -eq 100000) 'restore unlimited'
foreach ($bad in @(@{uploadMbps=10},@{uploadMbps=2;downloadMbps=1;route_table=0},
    @{uploadMbps=100001;downloadMbps=1},@{uploadMbps=-1;downloadMbps=0},@{uploadMbps=1;downloadMbps=$true})) {
    Assert-Rejected { Get-PmmanRatePayload $bad } 'only legal isolated rate updates'
}
$modes = @{allowedIps=@('0.0.0.0/1','128.0.0.0/1','::/1','8000::/1');dnsSplitEnabled=$true
    dnsServers=@('127.0.0.2');nodeDnsServers=@('10.88.0.1','fd88::1')}
Assert-TxgzTrafficMode $modes 'global'
Assert-Rejected { Assert-TxgzTrafficMode $modes 'split' } 'global selectors cannot stand in for split mode'
$modes.allowedIps = @('8.0.0.0/9','2600::/7','::/0')
$modes.splitRouteVersion = 'v1'
$modes.splitRouteSnapshot = 'fixture'
$modes.splitRouteSource = 'client_builtin_v1'
$modes.splitIpv4PrefixCount = 1
$modes.splitIpv6PrefixCount = 1
Assert-TxgzTrafficMode $modes 'split'
$modes.splitIpv6PrefixCount = 0
Assert-Rejected { Assert-TxgzTrafficMode $modes 'split' } 'missing IPv6 snapshot'
$packageApi = '/v1/client/releases/stable/2.0.0-alpha/download'
$revokeApi = '/v1/admin/devices/031e1f1e-3ebc-4419-9dd9-6630af1d90de/revoke'
Assert-Contract ((Get-PmmanRequestKind $manifestApi $false $false $false) -ceq 'manifest') 'public metadata scope'
Assert-Contract ((Get-PmmanRequestKind $packageApi $false $false $true) -ceq 'installer') 'public download scope'
Assert-Contract ((Get-PmmanRequestKind '/v1/auth/login' $false $true $false) -ceq 'login') 'password scope'
Assert-Contract ((Get-PmmanRequestKind '/v1/admin/devices' $true $false $false) -ceq 'devices') 'list admin devices'
Assert-Contract ((Get-PmmanRequestKind $revokeApi $true $false $false) -ceq 'revoke_or_logout') 'revoke test device'
Assert-Contract ((Get-PmmanRequestKind '/v1/auth/logout' $true $false $false) -ceq 'revoke_or_logout') 'end session'
Assert-Rejected { Get-PmmanRequestKind $manifestApi $true $false $false } 'no bearer on public metadata'
Assert-Rejected { Get-PmmanRequestKind $packageApi $true $false $true } 'no bearer on public download'
Assert-Rejected { Get-PmmanRequestKind $packageApi $false $true $true } 'no password on public download'
Assert-Rejected { Get-PmmanRequestKind '/v1/admin/devices' $false $false $false } 'do not omit administrator'
Assert-Rejected { Get-PmmanRequestKind '//node.example/v1/admin/devices' $true $false $false } 'no other authority'
Assert-Rejected { Get-PmmanRequestKind '/v1/admin/devices/../revoke' $true $false $false } 'invalid device identity'

$serverKey = ('A' * 43) + '='
$key = ('B' * 43) + '='
$node = @{
    id = 'physical'; interface = 'pmman0'; route_table = '51830'; public_key = $serverKey
    entries = @(
        @{ entry_id = 'entry-b'; probe_endpoint = 'b.example:18'; wireguard_endpoint = 'b.example:20'; probe_mode = 'icmp' },
        @{ entry_id = 'entry-a'; probe_endpoint = 'a.example:18'; wireguard_endpoint = 'a.example:20' }
    )
}
$profile = @{ nodes = @($node) }
$status = @{
    userId = 'user'; username = 'fixture'; deviceId = '031e1f1e-3ebc-4419-9dd9-6630af1d90de'
    ipv4 = '10.99.0.1/32'; ipv6 = 'fd99::1/128'; ipv4Mode = 'global'; ipv6Mode = 'global'
    nodeDnsServers = @('10.99.0.5','fd99::5')
    nodes = @(
        @{ entryId = 'entry-b'; nodeId = 'legacy'; physicalNodeId = 'physical'; healthy = $true; sortOrder = 0
            probeEndpoint = 'b.example:18'; wireguardEndpoint = 'b.example:20'; probeMode = 'icmp'; latencyMs = 12 },
        @{ entryId = 'entry-a'; nodeId = 'legacy'; physicalNodeId = 'physical'; healthy = $true; sortOrder = 0
            probeEndpoint = 'a.example:18'; wireguardEndpoint = 'a.example:20'; latencyMs = 12 }
    )
}
$entries = @(Get-TxgzEntries $profile $status)
Assert-Contract ($entries.Count -eq 2 -and $entries[0].Probe -ceq 'icmp' -and $entries[1].Probe -ceq 'udp') 'entry modes'
Assert-Contract ((Get-TxgzFastest $entries) -ceq 'entry-a') 'ordinal entry tie break'
$status.nodes[0].sortOrder = -1
Assert-Contract ((Get-TxgzFastest $entries) -ceq 'entry-b') 'sort order tie break'
$status.nodes[0].latencyMs = 20
Assert-Contract ((Get-TxgzFastest $entries) -ceq 'entry-a') 'RTT first'
$status.nodes[0].latencyMs = $null
Assert-Rejected { Get-TxgzEntries $profile $status } 'no fabricated RTT'
Assert-Contract (@(Get-TxgzEntries $profile $status -BeforeProbes).Count -eq 2) 'preflight before probing'
$status.nodes[0].latencyMs = 1
$status.nodes[0].physicalNodeId = 'different'
Assert-Rejected { Get-TxgzEntries $profile $status } 'physical mismatch'
$status.nodes[0].physicalNodeId = 'physical'
$status.nodes[0].probeMode = 'udp'
Assert-Rejected { Get-TxgzEntries $profile $status } 'probe mode mismatch'
$status.nodes[0].probeMode = 'icmp'
foreach ($badTable in @('0','00','254','main','0xFE','4294967296','1;true','1 hello')) {
    $badNode = $node.Clone()
    $badNode.route_table = $badTable
    Assert-Rejected { Assert-TxgzNode $badNode } 'unsafe route table'
}
$badNode = $node.Clone()
$badNode.interface = 'pmman0;id'
Assert-Rejected { Assert-TxgzNode $badNode } 'unsafe interface'
$legacy = $node.Clone()
$legacy.Remove('entries')
$legacy.probe_endpoint = 'legacy.example:18'
$legacy.wireguard_endpoint = 'legacy.example:20'
$legacyStatus = @{ nodes = @(@{ nodeId = 'physical'; probeEndpoint = $legacy.probe_endpoint
    wireguardEndpoint = $legacy.wireguard_endpoint; latencyMs = 0; healthy = $true }) }
Assert-Contract ((Get-TxgzEntries @{ nodes = @($legacy) } $legacyStatus).Id -ceq 'physical') 'old alias and UDP'
$legacy.probe_endpoint = $legacyStatus.nodes[0].probeEndpoint = '127.0.0.1:9999'
Assert-Rejected { Get-TxgzEntries @{ nodes = @($legacy) } $legacyStatus } 'loopback endpoint'
Assert-Contract ((Get-TxgzGateway $node $profile $status 128) -ceq 'fd99::5') 'node DNS gateway fallback'
$node.gateway_ipv6 = 'fd99::2'
Assert-Contract ((Get-TxgzGateway $node $profile $status 128) -ceq 'fd99::2') 'prefer configured gateway'
$node.Remove('gateway_ipv6')
$node.network = @{ gateway_ipv6 = 'fd99::3/64'; gateway_ipv4 = '10.99.0.3/24' }
Assert-Contract ((Get-TxgzGateway $node $profile $status 128) -ceq 'fd99::3') 'v6 interface CIDR'
Assert-Contract ((Get-TxgzGateway $node $profile $status 32) -ceq '10.99.0.3') 'v4 interface CIDR'
Assert-Rejected { Get-TxgzAddress '10.99.0.1/0' 32 -Gateway } 'invalid zero prefix'
Assert-Rejected { Get-TxgzAddress 'fd99::1/129' 128 -Gateway } 'invalid v6 prefix'
Assert-Rejected { Get-TxgzAddress 'fd99::1/64' 128 } 'lease is always a host'

$device = @{
    device_id = $status.deviceId; user_id = 'user'; username = 'fixture'; node_id = 'physical'; entry_id = 'entry-b'
    public_key = $key; config_version = 42; status = 'active'; ipv4 = '10.99.0.1'; ipv6 = 'fd99:0:0:0::1'
    ipv4_mode = 'global'; ipv6_mode = 'global'
}
Assert-Contract ((Get-TxgzLease $status $entries[0] $key @($device)).config_version -eq 42) 'exact lease'
$deviceFromJson = $device | ConvertTo-Json | ConvertFrom-Json
Assert-Contract ((Assert-TxgzGeneration $device @(@{device_id='other'},$deviceFromJson)).public_key -ceq $key) 'ignore other devices'
Assert-Rejected { Assert-TxgzGeneration $device @($device,$deviceFromJson) } 'duplicate device id'
$deviceFromJson.config_version++
Assert-Rejected { Assert-TxgzGeneration $device @($deviceFromJson) } 'same user and device with newer lease'
Assert-Rejected { Assert-TxgzGeneration $device @() } 'no proof of cleanup for a missing generation'
foreach ($field in @('device_id','entry_id','node_id','public_key','user_id','status','ipv4','ipv6','ipv6_mode')) {
    $changed = $device.Clone()
    $changed[$field] = 'changed'
    Assert-Rejected { Get-TxgzLease $status $entries[0] $key @($changed) } "lease mismatch $field"
}
Assert-Rejected { Get-TxgzLease $status $entries[0] $key.ToLowerInvariant() @($device) } 'case sensitive public key'
Assert-Contract ((Get-TxgzHandshake ("$serverKey 99" + [char]10 + "$key 0") $key) -eq 0) 'zero means configured'
Assert-Contract ($null -eq (Get-TxgzHandshake "$serverKey 99" $key)) 'other peer is unrelated'
Assert-Contract ((Get-TxgzHandshake "$key 1710000000" $key) -eq 1710000000) 'own handshake'
Assert-Rejected { Get-TxgzHandshake 'malformed' $key } 'malformed evidence is not absence'
$otherRoutes = @(@{ dev = 'pmman0'; dst = '10.99.0.10' }, @{ dev = 'pmman0'; dst = '10.99.0.0/24' },
    @{ dev = 'pmman1'; dst = '10.99.0.1/32' }, @{ dev = 'pmman0'; dst = 'default' })
Assert-Contract (!(Test-TxgzHostRoute $otherRoutes 'pmman0' '10.99.0.1' 32)) 'no substring, aggregate or unrelated route'
Assert-Contract (Test-TxgzHostRoute @(@{ dev = 'pmman0'; dst = 'fd99::1/128' }) 'pmman0' 'fd99:0:0:0::1' 128) 'exact v6 host'
Assert-Contract (Test-TxgzHostRoute @(@{ dev = 'pmman0'; dst = '10.99.0.1' }) 'pmman0' '10.99.0.1/32' 32) 'exact v4 host'

$metadata = @{ product = 'pmman-network-client'; channel = 'beta'; platform = 'windows'; arch = 'x64'
    size = 647; version = '2.9.0-rc.4'; signature = ('A' * 86) + '=='; sha256 = 'a' * 64 }
$release = Get-PmmanReleaseIdentity $metadata
Assert-Contract ($release.Version -ceq $metadata.version -and $release.Channel -ceq 'beta') 'manifest version and channel'
Assert-Rejected { Get-PmmanReleaseIdentity $metadata '2.9.0' } 'target mismatch'
Assert-Rejected { Get-PmmanReleaseIdentity $metadata '' 'stable' } 'wrong channel'
foreach ($badVersion in @('2.0','..','../2.0.1','02.3.1','1.2.3-01','2.3.4-rc.','1.2.3/ready.exe')) {
    $bad = $metadata.Clone()
    $bad.version = $badVersion
    Assert-Rejected { Get-PmmanReleaseIdentity $bad } 'invalid release version'
}
$stage = 'C:\ProgramData\PMMan\updates\2.9.0-rc.4'
$generation = '031e1f1e-3ebc-4419-9dd9-6630af1d90de'
$path = "$stage\beta-$generation\ready.exe"
Assert-PmmanInstallerPath $path 'C:\ProgramData' $release
Assert-Rejected { Assert-PmmanInstallerPath "$stage\ready.exe" 'C:\ProgramData' $release } 'legacy beta staging'
Assert-Rejected { Assert-PmmanInstallerPath "$stage\stable-$generation\ready.exe" 'C:\ProgramData' $release } 'stale channel'
Assert-Rejected { Assert-PmmanInstallerPath "$stage\beta-$generation\..\ready.exe" 'C:\ProgramData' $release } 'path escape'
$release.Channel = 'stable'
Assert-PmmanInstallerPath "$stage\ready.exe" 'C:\ProgramData' $release

$current = '2.8.0'
$target = $metadata.version
$checking = @{ state = 'checking'; currentVersion = $current; progress = 0; ready = $false }
$available = @{ state = 'available'; currentVersion = $current; availableVersion = $target; progress = 0; ready = $false }
$downloading = @{ state = 'downloading'; currentVersion = $current; availableVersion = $target; progress = 19; ready = $false }
$ready = @{ state = 'ready'; currentVersion = $current; availableVersion = $target; progress = 100; ready = $true
    installerPath = $path; sha256 = $metadata.sha256 }
Assert-Contract ((Wait-PmmanUpdate $checking 'available' $target $current { $available }).state -ceq 'available') 'async check'
Assert-Contract ((Wait-PmmanUpdate $downloading 'ready' $target $current { $ready }).progress -eq 100) 'async download'
Assert-Contract ((Wait-PmmanUpdate $ready 'ready' $target $current { throw 'unexpected poll' }).ready) 'synchronous completion'
Assert-Contract ((Wait-PmmanUpdate @{ state = 'current'; ready = $false; progress = 0; currentVersion = $target } 'current' $target $target {}).state -ceq 'current') 'already current'
Assert-Rejected { Wait-PmmanUpdate $checking 'available' $target $current { @{ state = 'current'; ready = $false; currentVersion = $current; progress = 0 } } } 'no download claim if current'
Assert-Rejected { Wait-PmmanUpdate $downloading 'ready' $target $current { @{ state = 'downloading'; currentVersion = $current; progress = 10 } } } 'non-monotonic progress'
Assert-Rejected { Wait-PmmanUpdate $downloading 'ready' $target $current { @{ state = 'error' } } } 'download failure'
Assert-Rejected { Wait-PmmanUpdate $ready 'ready' '9.9.9' $current {} } 'release changed'
$ready.progress = 99
Assert-Rejected { Wait-PmmanUpdate $ready 'ready' $target $current {} } 'incomplete package'
$health = @{ version = $target; ui = $true; ipc = $true; ready = $true }
Assert-PmmanUpdateHealth @{ phase = 'complete' } $health $target
Assert-Rejected { Assert-PmmanUpdateHealth @{ phase = 'rolled_back' } $health $target } 'rollback is not success'
foreach ($field in @('version','ready','ui','ipc')) {
    $incomplete = $health.Clone()
    $incomplete.Remove($field)
    Assert-Rejected { Assert-PmmanUpdateHealth @{ phase = 'complete' } $incomplete $target } "missing health $field"
}
$health.ready = 'true'
Assert-Rejected { Assert-PmmanUpdateHealth @{ phase = 'complete' } $health $target } 'nonboolean health marker'
Write-Output "windows_acceptance_contracts=passed assertions=$count"
