# Two or three disposable, simultaneous SYSTEM broker guests.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$AcceptanceModule,
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Credentials,
    [Parameter(Mandatory)][ValidateSet('a','b','c')][string]$Role,
    [Parameter(Mandatory)][string]$Group,
    [Parameter(Mandatory)][string]$OutDir,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$InstallerHash
)
$ErrorActionPreference = 'Stop'
Import-Module -Name $AcceptanceModule -Scope Local -Force
Assert-PmmanAcceptanceGuest
Import-Module (Join-Path $PSScriptRoot 'acceptance.psm1') -Scope Local -Force -ArgumentList $AcceptanceModule

$result = [ordered]@{
    passed=$false; group=$Group; role=$Role; version=$Version
    phase='preflight'; sessions=@(); checks=@(); error=$null
}
$appRoot = Join-Path $env:ProgramFiles 'Pmman Network'
$log = Join-Path $OutDir 'application.log'
$service = $client = $install = $echoJob = $udpJob = $null
$firewallPrefix = 'pmman-acceptance-' + [Guid]::NewGuid().ToString('N')
$firewallNames = @("$firewallPrefix-tcp","$firewallPrefix-udp")
$wg = Join-Path $env:ProgramFiles 'WireGuard\wg.exe'
function Write-ScenarioLog([string]$Message) {
    Add-Content -LiteralPath $log -Value "$(Get-Date -Format o) $Message" -Encoding utf8
}
function Ipc([hashtable]$Request) {
    return Invoke-PmmanAcceptanceIpc $service $Request
}
function Save-Progress {
    $result | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath (Join-Path $OutDir 'progress.json') -Encoding utf8
}
function Check([bool]$Ok,[string]$Name) {
    if (!$Ok) { $result.failedCheck = $Name; throw 'Verification failed.' }
    $result.checks += $Name
    Write-ScenarioLog "passed=$Name"
    Save-Progress
}

function Wait-Peer([string]$Username,[string]$Path,[int]$Seconds=20) {
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    do {
        $state = Ipc @{action='status'}
        $found = @($state.p2pPeers | Where-Object { $_.username -ceq $Username })
        if ($found.Count -gt 1) { throw 'Ambiguous peer identity.' }
        if ($found.Count -eq 1 -and (!$Path -or $found[0].path -ceq $Path)) { return $found[0] }
        Start-Sleep -Milliseconds 100
    } while ($elapsed.Elapsed.TotalSeconds -lt $Seconds)
    throw 'Peer path deadline exceeded.'
}

function Get-PeerCandidates($Identity) {
    # The authenticated partner independently reports our directory identity.
    $ownId = [Guid]::Parse((Get-Content -Raw -LiteralPath (Join-Path $OutDir "device-id-$Role")).Trim()).ToString('D')
    if ($ownId -cne $result.deviceId) { throw 'Peer and service device identities differ.' }
    $auth = $null
    try {
        $auth = Invoke-PmmanMaster -Base $master -Path '/v1/auth/login' -Login @{
            username = $me.username; password = $settings.password
        }
        if ($auth.user_id -cne $settings.userId -or $auth.role -cne 'user') { throw 'Wrong test principal.' }
        $directory = Invoke-P2pMasterPost -Base $master -Token $auth.token -Operation directory -Identity $result
        if ($directory.device_id -cne $ownId) { throw 'Own directory identity mismatch.' }
        $target = @($directory.peers | Where-Object {
            $_.device_id -ceq $Identity.deviceId -and $_.public_key -ceq $Identity.publicKey -and $_.username -ceq $Identity.username
        })
        if ($target.Count -ne 1 -or !$target[0].candidates.Count) { throw 'Missing direct candidates.' }
        # Never log or return the relay token or pair secrets.
        return [pscustomobject]@{candidates=@($target[0].candidates);relay=$directory.relay_endpoint}
    } finally {
        if ($auth.token) { Invoke-PmmanMaster $master '/v1/auth/logout' $auth.token }
    }
}

function Send-P2pEcho([string]$Ip,[string]$Payload) {
    $address = [Net.IPAddress]::Parse($Ip)
    $tcp = [Net.Sockets.TcpClient]::new($address.AddressFamily)
    try {
        if (!$tcp.ConnectAsync($address,45880).Wait(5000)) { throw 'TCP connect timeout.' }
        $stream = $tcp.GetStream()
        $stream.ReadTimeout = $stream.WriteTimeout = 5000
        Send-P2pFrame $stream ([Text.Encoding]::UTF8.GetBytes($Payload))
    } finally { $tcp.Dispose() }
}

function Send-P2pFrame($Stream,[byte[]]$Bytes) {
    $Stream.Write($Bytes,0,$Bytes.Length)
    $buffer = [byte[]]::new($Bytes.Length)
    $offset = 0
    while ($offset -lt $Bytes.Length) {
        $n = $Stream.Read($buffer,$offset,$Bytes.Length-$offset)
        if ($n -eq 0) { throw 'TCP connection closed.' }
        $offset += $n
    }
    if ([Convert]::ToBase64String($buffer) -cne [Convert]::ToBase64String($Bytes)) { throw 'TCP data mismatch.' }
}

function Wait-DirectFlow([string]$Username,[string]$Ip,[int]$Seconds=20) {
    # Probes can only reach "probing". Sustained DATA/ACK is required to reach
    # "direct", including after toggles and recovery from a blocked endpoint.
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    do {
        Send-P2pEcho $Ip 'verify-direct-data'
        $target = Wait-Peer $Username '' 2
        if ($target.path -ceq 'direct' -and $target.directTxBytes -gt 0 -and $target.directRxBytes -gt 0) {
            return $target
        }
        Start-Sleep -Milliseconds 100
    } while ($elapsed.Elapsed.TotalSeconds -lt $Seconds)
    throw 'No bidirectional direct path.'
}

function Set-P2pPreference([bool]$Enabled) {
    $changed = Ipc @{action='set_p2p';p2p_enabled=$Enabled}
    if ($changed.p2pEnabled -isnot [bool] -or $changed.p2pEnabled -ne $Enabled) {
        throw 'The changed preference was not applied.'
    }
}

function Test-IndependentProbe($Entry) {
    if ($Entry.mode -ceq 'icmp') {
        # The service owns configured ICMP measurements. No synthetic UDP
        # measurement is substituted for that entry.
        $result.independentProbeMode = 'icmp-service-only'
        return
    }
    $result.independentProbeMode = 'udp'
    if ($Entry.probe -cnotmatch '\A(\[[0-9a-fA-F:]+\]|[^:]+):([0-9]+)\z') { throw 'Invalid UDP endpoint.' }
    $hostName = $Matches[1].Trim('[',']')
    $port = [int]$Matches[2]
    $address = [Net.Dns]::GetHostAddresses($hostName) |
        Sort-Object { if ($_.AddressFamily -eq [Net.Sockets.AddressFamily]::InterNetwork) { 0 } else { 1 } } |
        Select-Object -First 1
    Assert-PmmanPublicHost $address.ToString()
    $probe = [Net.Sockets.UdpClient]::new($address.AddressFamily)
    $probe.Client.ReceiveTimeout = 2500
    try {
        $result.independentUdpTarget = $Entry.probe
        $packet = [byte[]]::new(24)
        [Text.Encoding]::ASCII.GetBytes('PMMPING1').CopyTo($packet,0)
        [Guid]::NewGuid().ToByteArray().CopyTo($packet,8)
        $target = [Net.IPEndPoint]::new($address,$port)
        $probeStarted = [DateTimeOffset]::UtcNow
        $result.independentUdpSentUtc = $probeStarted.ToString('o')
        $null = $probe.Send($packet,24,$target)
        $result.independentUdpLocal = $probe.Client.LocalEndPoint.ToString()
        Save-Progress
        $source = [Net.IPEndPoint]::new($address,0)
        $response = $probe.Receive([ref]$source)
        if (!$source.Equals($target) -or [Convert]::ToBase64String($response) -cne [Convert]::ToBase64String($packet)) {
            throw 'UDP echo identity mismatch.'
        }
        $result.independentUdpBytes = $response.Length
        $result.independentUdpReceivedUtc = [DateTimeOffset]::UtcNow.ToString('o')
        $result.independentUdpElapsedMs = ([DateTimeOffset]::UtcNow-$probeStarted).TotalMilliseconds
    } finally { $probe.Dispose() }
}

function Add-P2pSession($Status,[string]$SelectedId) {
    $directory = @(Get-P2pDirectory $settings.entries $Status)
    $expected = Get-P2pSelection $directory $SelectedId
    $selection = if ($SelectedId) { 'manual' } else { 'auto' }
    Check ($Status.authenticated -and $Status.userId -ceq $settings.userId -and $Status.username -ceq $me.username -and
        $Status.deviceId -and $Status.nodeSelection -ceq $selection -and $Status.selectedNodeId -ceq $expected.id -and
        $Status.state -ceq 'connected' -and $Status.tunnelMode -ceq 'wireguard' -and $Status.p2pEnabled) "$selection-real-gateway-wireguard"
    $key = (& $wg show pmman-client public-key | Out-String).Trim()
    Check ($LASTEXITCODE -eq 0 -and $key -cmatch '\A[A-Za-z0-9+/]{43}=\z') "$selection-session-client-public-key"
    $result.ipv4 = $Status.ipv4
    $result.ipv6 = $Status.ipv6
    $result.publicKey = $key
    $result.deviceId = $Status.deviceId
    $result.gatewayPublicKey = $expected.gateway
    $result.sessions += [pscustomobject]@{
        deviceId = $Status.deviceId; publicKey = $key; gatewayPublicKey = $expected.gateway
        entryId = $expected.id; physicalNodeId = $expected.physical; probeMode = $expected.mode
        ipv4 = $Status.ipv4; ipv6 = $Status.ipv6; latencyMs = $expected.latency; demanded = @()
    }
}

function Test-PeerKeys([object[]]$Peers) {
    $keys = @(& $wg show pmman-client peers)
    $expected = @($result.gatewayPublicKey) + @($Peers | ForEach-Object publicKey)
    Check ($LASTEXITCODE -eq 0 -and $keys.Count -eq $expected.Count -and
        !@($expected | Where-Object { $_ -cnotin $keys }).Count) 'exact-installed-gateway-and-peer-keys'
}

function Send-P2pDatagrams([string]$ip){
    $address=[Net.IPAddress]::Parse($ip)
    $udp=[Net.Sockets.UdpClient]::new($address.AddressFamily);$udp.Client.ReceiveTimeout=5000;$udp.Connect($address,45881)
    try{
        for($i=0;$i -lt 200;$i++){
            if($i -eq 50){Set-P2pPreference $false}
            if($i -eq 100){Set-P2pPreference $true}
            # Fill the configured 1280-byte tunnel MTU, including IP/UDP.
            # Tiny payloads would miss relay encapsulation fragmentation bugs.
            $size=if($address.AddressFamily -eq [Net.Sockets.AddressFamily]::InterNetworkV6){1232}else{1252}
            $text="udp-$Role-$i-"+('data'*400)
            $payload=[Text.Encoding]::UTF8.GetBytes($text.Substring(0,$size));$null=$udp.Send($payload,$payload.Length)
            $any=if($address.AddressFamily -eq [Net.Sockets.AddressFamily]::InterNetworkV6){[Net.IPAddress]::IPv6Any}else{[Net.IPAddress]::Any}
            $source=[Net.IPEndPoint]::new($any,0);$received=$udp.Receive([ref]$source)
            if([Convert]::ToBase64String($received) -cne [Convert]::ToBase64String($payload)){throw "UDP loss/duplicate/corruption at $i"}
            Start-Sleep -Milliseconds 20
        }
    }finally{$udp.Dispose()}
}
function Verify-Handshakes {
    $dump = @(& $wg show pmman-client latest-handshakes)
    Check ($LASTEXITCODE -eq 0) 'wireguard-handshake-query'
    $handshakes = [Collections.Generic.Dictionary[string,long]]::new([StringComparer]::Ordinal)
    foreach ($line in $dump) {
        $fields = $line.Trim() -split '\s+'
        if ($fields.Count -ne 2 -or $fields[0] -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or
            $fields[1] -cnotmatch '\A[0-9]+\z') { throw 'Malformed handshake observation.' }
        $handshakes.Add($fields[0],[long]$fields[1])
    }
    $demanded = @($result.peerIdentities | Where-Object { $_.username -cin $result.demandedUsers })
    $result.sessions[-1].demanded = @($demanded | Select-Object username,deviceId,publicKey,ipv4,ipv6)
    Check ($demanded.Count -eq $result.demandedUsers.Count) 'every-demanded-user-has-an-exact-identity'
    foreach ($key in @($result.gatewayPublicKey) + @($demanded | ForEach-Object publicKey)) {
        Check ($key -and $handshakes.ContainsKey($key) -and $handshakes[$key] -ge $result.connectionStartedUnix -and
            $handshakes[$key] -le [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()) "fresh-handshake-$key"
    }
    foreach ($unvisited in @($result.peerIdentities | Where-Object { $_.username -cnotin $result.demandedUsers })) {
        $stillIdle = if ($handshakes.ContainsKey($unvisited.publicKey)) {
            $handshakes[$unvisited.publicKey] -eq 0
        } else {
            $unvisited.publicKey -cnotin @((Ipc @{action='status'}).p2pPeers | ForEach-Object publicKey)
        }
        Check $stillIdle 'unvisited-pair-has-no-wireguard-handshake'
    }
    $result.handshakes = $dump
    Save-Progress
}

try {
    $null = New-Item -ItemType Directory -Force -Path $OutDir
    if ($env:PMMAN_SERVICE_PATH -or $env:PMMAN_WG_TUNNEL_NAME -or $env:PMMAN_CONTROL_PLANE -or $env:PMMAN_AUTH_STATE_PATH -or
        (Test-Path -LiteralPath $appRoot) -or (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'Pmman Network'))) {
        throw 'The test guest is not clean.'
    }
    Assert-P2pInstaller (Get-Item -LiteralPath $Installer) $Version
    Check ((Get-FileHash -LiteralPath $Installer).Hash -ceq $InstallerHash) 'full-installer-identity'
    $settings = Get-Content -Raw -LiteralPath $Credentials -Encoding UTF8 | ConvertFrom-Json
    $master = Get-P2pTestMaster $settings
    $me = $settings.clients.$Role
    $otherRole = if ($Role -eq 'a') { 'b' } else { 'a' }
    $other = $settings.clients.$otherRole
    if ($settings.role -cne $Role -or $settings.group -cne $Group -or !$settings.password -or $settings.admin_password -or
        !$settings.entries -or !$me -or !$other -or $Group -cnotmatch '\A[a-f0-9]{32}\z') { throw 'Unexpected guest fixture.' }
    foreach ($member in $settings.clients.PSObject.Properties) {
        if ($member.Name -cnotin @('a','b','c') -or $member.Value.username -cne "p2p-$Group-$($member.Name)" -or
            !$member.Value.physical -or $member.Value.password) { throw 'Unexpected peer fixture.' }
    }
    foreach ($entry in $settings.entries) {
        Assert-P2pEndpoint $entry.probe
        Assert-P2pEndpoint $entry.wireguard
    }
    $result.demandedUsers = @($other.username)
    if ($Role -eq 'a' -and $settings.clients.c) { $result.demandedUsers += $settings.clients.c.username }

    $result.phase = 'install'
    # Install and launch inherit the test origin. The packaged default must
    # never receive an acceptance credential, even during automatic startup.
    $env:PMMAN_CONTROL_PLANE = $master
    $install = Start-Process -FilePath $Installer -ArgumentList '/S' -PassThru -WindowStyle Hidden
    $null = $install.Handle
    Check ($install.WaitForExit(420000) -and $install.ExitCode -eq 0) 'bundled-runtime-install'
    $clientPath = Join-Path $appRoot 'pmman-client.exe'
    $servicePath = Join-Path $appRoot 'pmman-network-service.exe'
    Check ((Get-Item -LiteralPath $clientPath).VersionInfo.ProductVersion -ceq $Version) 'installed-client-version'
    # The fresh disposable installation also receives a test-only config so
    # no later relaunch can fall through to a packaged production origin.
    $config = Join-Path $appRoot 'pmman-client.json'
    if (!(Test-Path -LiteralPath $config -PathType Leaf)) { throw 'Installed master configuration is missing.' }
    [IO.File]::WriteAllText($config,(@{control_plane=$master} | ConvertTo-Json -Compress),[Text.UTF8Encoding]::new($false))
    $client = Start-Process -FilePath $clientPath -PassThru
    $null = $client.Handle
    $service = Wait-P2pService $client $servicePath
    $status = Wait-P2pReady $service $Version
    Check (!$status.authenticated -and !$status.authRestorePending -and $status.state -ceq 'disconnected' -and
        $status.clientUpdate.currentVersion -ceq $Version) 'clean-matching-service'

    $result.phase = 'connect'
    $status = Ipc @{action='login';username=$me.username;password=$settings.password}
    Check ($status.authenticated -and $status.userId -ceq $settings.userId -and
        $status.username -ceq $me.username -and $status.role -ceq 'user') 'test-account-login'
    Set-P2pPreference $true
    $status = Ipc @{action='list_nodes'}
    $directory = @(Get-P2pDirectory $settings.entries $status)
    $selection = Get-P2pSelection $directory '' $me.physical
    Test-IndependentProbe $selection
    $result.nodes = $directory
    $null = Ipc @{action='select_node';node_id=$selection.id}
    $result.connectionStartedUnix = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $status = Ipc @{action='connect'}
    Add-P2pSession $status $selection.id
    # An overlay peer connection must not create a public port allocation.
    # Only the authoritative forwarding list can establish the current state.
    $forwarding = Ipc @{action='list_port_forwards'}
    Check ($null -ne $forwarding.portForwards -and @($forwarding.portForwards).Count -eq 0 -and
        !$forwarding.portForwardFirewallWarning) 'fresh-test-account-no-port-allocations'

    foreach ($entry in $settings.clients.PSObject.Properties) {
        if ($entry.Name -cne $Role) { $null = Wait-Peer $entry.Value.username '' 120 }
    }
    $initialStatus = Ipc @{action='status'}
    $expectedUsers = @($settings.clients.PSObject.Properties | Where-Object Name -ne $Role | ForEach-Object { $_.Value.username })
    $identities = @($initialStatus.p2pPeers | Where-Object { $_.username -cin $expectedUsers })
    Check ($identities.Count -eq $expectedUsers.Count -and $identities.Count -eq $initialStatus.p2pPeers.Count) 'isolated-test-peer-directory'
    $result.peerIdentities = @($identities | Select-Object deviceId,username,publicKey,ipv4,ipv6,path)
    Test-PeerKeys $identities
    $peer = Wait-Peer $other.username ''
    $peerIp = $peer.ipv4.Split('/')[0]
    $peerIp6 = $peer.ipv6.Split('/')[0]
    $localAddresses = @($status.ipv4.Split('/')[0],$status.ipv6.Split('/')[0])
    $addresses = @($identities | ForEach-Object { $_.ipv4.Split('/')[0]; $_.ipv6.Split('/')[0] })
    $filter = @{
        Direction='Inbound'; Action='Allow'; Profile='Any'; Program=(Join-Path $PSHOME 'powershell.exe')
        LocalAddress=$localAddresses; RemoteAddress=$addresses; InterfaceAlias='pmman-client'
    }
    $null = New-NetFirewallRule @filter -Name $firewallNames[0] -DisplayName 'PMMan acceptance TCP echo' -Protocol TCP -LocalPort 45880
    $null = New-NetFirewallRule @filter -Name $firewallNames[1] -DisplayName 'PMMan acceptance UDP echo' -Protocol UDP -LocalPort 45881
    $udpJob = Start-Job -ArgumentList $OutDir,$addresses -ScriptBlock {
        param($out,$allowed)
        $ErrorActionPreference = 'Stop'
        $udp = [Net.Sockets.UdpClient]::new([Net.Sockets.AddressFamily]::InterNetworkV6)
        $udp.Client.DualMode = $true
        $udp.Client.Bind([Net.IPEndPoint]::new([Net.IPAddress]::IPv6Any,45881))
        Set-Content (Join-Path $out 'udp-ready') 'ready'
        while ($true) {
            $source = [Net.IPEndPoint]::new([Net.IPAddress]::IPv6Any,0)
            $bytes = $udp.Receive([ref]$source)
            $ip = if ($source.Address.IsIPv4MappedToIPv6) { $source.Address.MapToIPv4() } else { $source.Address }
            if ($ip.ToString() -in $allowed) { $null = $udp.Send($bytes,$bytes.Length,$source) }
        }
    }
    $echoJob = Start-Job -ArgumentList $OutDir,$Role,$addresses -ScriptBlock {
        param($out,$localRole,$allowed)
        $ErrorActionPreference = 'Stop'
        $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::IPv6Any,45880)
        $listener.Server.DualMode = $true
        $listener.Start()
        Set-Content (Join-Path $out 'tcp-ready') 'ready'
        while ($true) {
            $tcp = $listener.AcceptTcpClient()
            try {
                $source = $tcp.Client.RemoteEndPoint.Address
                $ip = if ($source.IsIPv4MappedToIPv6) { $source.MapToIPv4() } else { $source }
                if ($ip.ToString() -notin $allowed) { continue }
                $stream = $tcp.GetStream()
                $stream.ReadTimeout = $stream.WriteTimeout = 30000
                $buffer = [byte[]]::new(65536)
                $suffix = ''
                while (($n = $stream.Read($buffer,0,$buffer.Length)) -gt 0) {
                    # TCP can split control markers anywhere, so retain a bounded suffix.
                    $text = $suffix + [Text.Encoding]::UTF8.GetString($buffer,0,$n)
                    $suffix = $text.Substring([Math]::Max(0,$text.Length-80))
                    if ($text -cmatch "acceptance-device-$localRole-([0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12})") {
                        Set-Content -LiteralPath (Join-Path $out "device-id-$localRole") $Matches[1]
                        $suffix = ''
                    }
                    $markers = @{
                        'pmman-acceptance-done'='peer-done'; 'p2p-peer-disable'='peer-disable'; 'p2p-peer-enable'='peer-enable'
                        'reverse-demand-b'='peer-reverse-b'; 'reverse-demand-c'='peer-reverse-c'
                    }
                    foreach ($name in $markers.Keys) {
                        if ($text.Contains($name)) {
                            Set-Content -LiteralPath (Join-Path $out $markers[$name]) 'done'
                            $suffix = ''
                        }
                    }
                    $stream.Write($buffer,0,$n)
                }
            } finally { $tcp.Dispose() }
        }
    }
    $readyDeadline=[DateTime]::UtcNow.AddSeconds(15)
    while((!(Test-Path (Join-Path $OutDir 'tcp-ready')) -or !(Test-Path (Join-Path $OutDir 'udp-ready'))) -and [DateTime]::UtcNow -lt $readyDeadline){Start-Sleep -Milliseconds 100}
    Check ((Test-Path (Join-Path $OutDir 'tcp-ready')) -and (Test-Path (Join-Path $OutDir 'udp-ready'))) 'dual-stack-echo-listeners-ready'
    Start-Sleep -Seconds 3
    $result.phase = 'demand'
    if ($Role -eq 'a') {
        if ($settings.clients.c) {
            $third = Wait-Peer $settings.clients.c.username '' 90
            Check ($third.path -ceq 'idle') 'third-client-remains-idle-before-demand'
        }
        Check ((Wait-Peer $other.username '').path -ceq 'idle') 'no-proactive-full-mesh'
        Start-Sleep -Seconds 5
        $started = [Diagnostics.Stopwatch]::StartNew()
        Send-P2pEcho $peerIp 'first-demand'
        $result.firstPacketMs = $started.ElapsedMilliseconds
        $peer = Wait-DirectFlow $other.username $peerIp 5
        $result.direct = $peer
        $result.directEstablishedMs = $started.ElapsedMilliseconds
        Check ($result.firstPacketMs -lt 5000) 'first-flow-under-5s'
        Check ($result.directEstablishedMs -lt 5000 -and $peer.relayTxBytes -gt 0) 'initial-relay-and-direct-under-5s'
        Send-P2pEcho $peerIp6 'ipv6-direct'
        Check $true 'ipv6-peer-data'

        $result.phase = 'continuous-switch'
        $tcp = [Net.Sockets.TcpClient]::new($peerIp,45880)
        try {
            $stream = $tcp.GetStream()
            $stream.ReadTimeout = $stream.WriteTimeout = 5000
            for ($i=0; $i -lt 750; $i++) {
                if ($i -eq 30) { Set-P2pPreference $false }
                if ($i -eq 80) { Set-P2pPreference $true }
                $text = switch ($i) {
                    130 { 'p2p-peer-disable' }
                    200 { 'p2p-peer-enable' }
                    default { "$i-" + ('pmman-data-' * 300) }
                }
                Send-P2pFrame $stream ([Text.Encoding]::UTF8.GetBytes($text))
                if ($i -in @(70,120,190,290,749)) {
                    $path = if ($i -in @(70,190)) { 'relay' } else { 'direct' }
                    $current = Wait-Peer $other.username $path 3
                    $counter = if ($path -ceq 'direct') { 'directTxBytes' } else { 'relayTxBytes' }
                    Check ($current.$counter -gt $peer.$counter -and $current.publicKey -ceq $peer.publicKey) "active-tcp-$path-$i"
                    $peer = $current
                }
                Start-Sleep -Milliseconds 50
            }
        } finally { $tcp.Dispose() }
        Check $true 'same-tcp-survives-live-toggle-and-active-idle-deadline'
        Send-P2pDatagrams $peerIp
        Check $true 'udp-socket-survives-live-toggle'
        Send-P2pDatagrams $peerIp6
        Check $true 'ipv6-udp-socket-survives-live-toggle'
        $peer = Wait-DirectFlow $other.username $peerIp
        Check ($peer.relayTxBytes -gt 0 -and $peer.directTxBytes -gt 0) 'direct-and-relay-real-traffic'

        $result.phase = 'forced-direct-failure'
        $endpoints = Get-PeerCandidates $peer
        # The service repopulates its regular advertisement after our POST.
        Start-Sleep -Seconds 2
        $peer = Wait-DirectFlow $other.username $peerIp
        $candidates = @(@($endpoints.candidates) + @($peer.directEndpoint) | Sort-Object -Unique)
        $relay = [Uri]("udp://"+$endpoints.relay)
        $result.failureBlockedCandidates = $candidates
        $result.failurePreservedRelay = $endpoints.relay
        $directRuleNames = @()
        $beforeFailure = $peer
        $result.failureBaseline = $beforeFailure
        $tcp = [Net.Sockets.TcpClient]::new($peerIp,45880)
        try {
            $stream = $tcp.GetStream()
            $stream.ReadTimeout = $stream.WriteTimeout = 5000
            foreach ($candidate in $candidates) {
                $target = [Uri]("udp://"+$candidate)
                $address = [Net.IPAddress]::Parse($target.DnsSafeHost).ToString()
                if ($target.Port -lt 1 -or $target.Port -gt 65535) { throw 'Invalid direct port.' }
                if ($address -eq [Net.IPAddress]::Parse($relay.DnsSafeHost).ToString() -and $target.Port -eq $relay.Port) {
                    throw 'Cannot isolate this candidate from the relay.'
                }
                foreach ($direction in @('Inbound','Outbound')) {
                    $name = "$firewallPrefix-direct-$($directRuleNames.Count)"
                    $directRuleNames += $name
                    $firewallNames += $name
                    $null = New-NetFirewallRule -Name $name -DisplayName 'PMMan acceptance block direct' -Direction $direction -Action Block -Protocol UDP -RemoteAddress $address -RemotePort $target.Port -Program $servicePath -Profile Any
                }
            }
            # Three consecutive repairs trigger fallback. Keep the established
            # stream active through repair, cooldown and direct recovery.
            $deadline = [Diagnostics.Stopwatch]::StartNew()
            $sent = 0
            do {
                Send-P2pFrame $stream ([Text.Encoding]::UTF8.GetBytes("must-survive-blocked-direct-$sent"))
                $sent++
                $fallback = Wait-Peer $other.username '' 2
                Start-Sleep -Milliseconds 100
            } until (($sent -ge 3 -and $fallback.path -ceq 'relay') -or $deadline.Elapsed.TotalSeconds -gt 20)
            Check ($sent -ge 3 -and $fallback.path -ceq 'relay' -and $fallback.fallbackCount -gt $beforeFailure.fallbackCount -and
                $fallback.relayTxBytes -gt $beforeFailure.relayTxBytes) 'blocked-direct-new-fallback-and-relay-traffic'
            $result.failureFallback = $fallback
            Remove-NetFirewallRule -Name $directRuleNames
            $deadline.Restart()
            do {
                Send-P2pFrame $stream ([Text.Encoding]::UTF8.GetBytes('same-tcp-during-direct-recovery'))
                $peer = Wait-Peer $other.username '' 2
                if ($peer.path -ne 'direct') { Start-Sleep -Milliseconds 100 }
            } until ($peer.path -ceq 'direct' -or $deadline.Elapsed.TotalSeconds -gt 20)
            Check ($peer.path -ceq 'direct') 'automatic-direct-recovery-preserves-same-tcp'
            Check ($peer.directTxBytes -gt $fallback.directTxBytes -and $peer.publicKey -ceq $beforeFailure.publicKey) 'recovered-direct-data-with-same-peer-key'
        } finally { $tcp.Dispose() }
        $result.finalPeer=$peer
        $result.phase='idle'
        Start-Sleep -Seconds 33
        Check ((Wait-Peer $other.username 'idle' 10).path -eq 'idle') 'idle-session-reclaimed'
        Send-P2pEcho $peerIp 'after-idle';$peer=Wait-DirectFlow $other.username $peerIp;Check $true 'demand-after-idle'
        if($settings.clients.c){
            $third=Wait-Peer $settings.clients.c.username 'idle' 10
            $thirdIp=$third.ipv4.Split('/')[0];$thirdIp6=$third.ipv6.Split('/')[0]
            $result.phase='third-client-demand';Send-P2pEcho $thirdIp 'third-demand';$third=Wait-DirectFlow $settings.clients.c.username $thirdIp
            Check ($third.path -ceq 'direct') 'third-client-direct-path'
            Send-P2pEcho $thirdIp6 'third-ipv6';Send-P2pDatagrams $thirdIp;Send-P2pDatagrams $thirdIp6
            $null=Wait-DirectFlow $settings.clients.c.username $thirdIp
            Check $true 'third-client-dual-stack-tcp-udp-demand'
            # Capture exact demanded-peer handshakes before notifying peers to
            # disconnect; directory cleanup legitimately removes their WG rows.
            Verify-Handshakes
            Send-P2pEcho $thirdIp 'pmman-acceptance-done'
            $deadline=[DateTime]::UtcNow.AddSeconds(30);while(!(Test-Path (Join-Path $OutDir 'peer-reverse-c')) -and [DateTime]::UtcNow -lt $deadline){Start-Sleep -Milliseconds 200}
            Check (Test-Path (Join-Path $OutDir 'peer-reverse-c')) 'third-client-reverse-direction-received'
        }
        if(!$settings.clients.c){Verify-Handshakes}
        $result.phase='reconnect-key-rotation'
        $result.firstSessionPublicKey=$result.publicKey;$result.firstSessionHandshakes=$result.handshakes;$result.firstSessionGatewayPublicKey=$result.gatewayPublicKey
        $previousIpv4=$result.ipv4;$previousIpv6=$result.ipv6
        $status=Ipc @{action='disconnect'};Check ($status.state -eq 'disconnected') 'first-session-disconnect'
        Check (!(Get-Service 'WireGuardTunnel$pmman-client' -ErrorAction SilentlyContinue)) 'first-session-tunnel-service-cleaned'
        $status=Ipc @{action='select_node';node_id=$null};Check ($status.nodeSelection -eq 'auto') 'reconnect-selects-automatic-node'
        $result.connectionStartedUnix=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $status = Ipc @{action='connect'}
        Add-P2pSession $status ''
        Check ($status.ipv4 -ceq $previousIpv4 -and $status.ipv6 -ceq $previousIpv6) 'reconnect-reuses-dual-stack-lease'
        Check ($result.publicKey -cne $result.firstSessionPublicKey) 'reconnect-rotates-client-key'
        $peer = Wait-Peer $other.username '' 30
        $current = Ipc @{action='status'}
        Test-PeerKeys $current.p2pPeers
        $null = Wait-DirectFlow $other.username $peerIp
        Send-P2pEcho $peerIp6 'new-session-ipv6'
        Check $true 'p2p-demand-after-key-rotation'
        $result.peerIdentities = @((Ipc @{action='status'}).p2pPeers | Select-Object deviceId,username,publicKey,ipv4,ipv6,path)
        $result.demandedUsers = @($other.username)
        Verify-Handshakes
        Start-Sleep -Seconds 15
        Send-P2pEcho $peerIp 'pmman-acceptance-done'
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        while (!(Test-Path (Join-Path $OutDir 'peer-reverse-b')) -and [DateTime]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 200
        }
        Check (Test-Path (Join-Path $OutDir 'peer-reverse-b')) 'reverse-direction-received'
    } else {
        $peer = Wait-Peer $other.username 'direct' 300
        Check ($peer.directRxBytes -gt 0) 'inbound-demand-direct'
        if ($Role -eq 'b') { Send-P2pEcho $peerIp "acceptance-device-a-$($peer.deviceId)" }
        if ($Role -eq 'c') { Check ((Wait-Peer $settings.clients.b.username '').path -ceq 'idle') 'unvisited-b-c-pair-remains-idle' }
        $deadline = [DateTime]::UtcNow.AddSeconds(360)
        while (!(Test-Path (Join-Path $OutDir 'peer-done')) -and [DateTime]::UtcNow -lt $deadline) {
            foreach ($change in @(@{name='disable';enabled=$false},@{name='enable';enabled=$true})) {
                $marker = Join-Path $OutDir "peer-$($change.name)"
                if (Test-Path $marker) {
                    Set-P2pPreference $change.enabled
                    Remove-Item -LiteralPath $marker
                    Check $true "remote-toggle-$($change.name)-applied"
                }
            }
            Start-Sleep -Milliseconds 200
        }
        Check (Test-Path (Join-Path $OutDir 'peer-done')) 'remote-scenario-finished'
        if ($Role -eq 'b') {
            Check ('remote-toggle-disable-applied' -in $result.checks -and
                'remote-toggle-enable-applied' -in $result.checks) 'remote-toggle-both-confirmed'
            $oldKey = ($result.peerIdentities | Where-Object username -eq $other.username).publicKey
            $updated = Wait-Peer $other.username 'direct' 20
            Check ($updated.publicKey -cne $oldKey) 'remote-reconnect-key-rotation-observed'
            $keys = @(& $wg show pmman-client peers)
            Check ($LASTEXITCODE -eq 0 -and $oldKey -cnotin $keys) 'revoked-old-peer-key-removed'
            $result.peerIdentities = @((Ipc @{action='status'}).p2pPeers | Select-Object deviceId,username,publicKey,ipv4,ipv6,path)
        }
        Verify-Handshakes
        Send-P2pEcho $peerIp6 "reverse-ipv6-$Role"
        Send-P2pEcho $peerIp "reverse-demand-$Role"
        Check $true 'reverse-direction-peer-data'
        Start-Sleep -Seconds 3
    }
    $result.phase = 'disconnect'
    $status = Ipc @{action='disconnect'}
    Check ($status.state -ceq 'disconnected' -and !$status.cleanupPending) 'disconnect'
    Check (!(Get-Service 'WireGuardTunnel$pmman-client' -ErrorAction SilentlyContinue)) 'tunnel-service-cleaned'
    Set-P2pPreference $false
    $status = Ipc @{action='logout'}
    Check (!$status.authenticated) 'test-account-logout'
    Stop-PmmanAcceptanceProcess $client
    $client = $null
    Stop-PmmanAcceptanceProcess $service
    $service = $null
    $client = Start-Process -FilePath $clientPath -PassThru
    $null = $client.Handle
    $service = Wait-P2pService $client $servicePath
    $status = Wait-P2pReady $service $Version
    Check ($status.p2pEnabled -is [bool] -and !$status.p2pEnabled -and !$status.authenticated) 'p2p-preference-survives-service-restart'
    Set-P2pPreference $true
    $result.passed = $true
    $result.phase = 'complete'
} catch {
    $result.error = "Guest verification failed during $($result.phase)."
    Write-ScenarioLog "failed_phase=$($result.phase)"
} finally {
    foreach ($job in @($echoJob,$udpJob)) {
        if ($job) {
            if ($job.State -ne 'Running') { $result.passed=$false; $result.error='Echo listener exited prematurely.' }
            Remove-Job -Job $job -Force
        }
    }
    if (!$result.passed -and $service -and !$service.HasExited) {
        try { $null = Ipc @{action='logout'} } catch { $result.logoutFailed=$true }
    }
    foreach ($name in $firewallNames) {
        Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    }
    foreach ($process in @($install,$service,$client)) { if ($process) { $process.Dispose() } }
    Write-P2pResult $OutDir $result
}
if (!$result.passed) { exit 1 }
