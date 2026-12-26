[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string] $OutDir,
    [Parameter(Mandatory)][string] $AcceptanceModule,
    [Parameter(Mandatory)][string[]] $NodeEndpoint,
    [Parameter(Mandatory)][string[]] $DnsEndpoint,
    [switch] $Matrix,
    [ValidateRange(0, 60)]
    [int] $SendDelaySeconds = 0,
    [ValidateRange(1, 5)]
    [int] $Rounds = 1,
    [ValidateRange(0, 30)]
    [int] $RoundIntervalSeconds = 5,
    [ValidateRange(500, 30000)]
    [int] $ReceiveTimeoutMs = 4000
)

$ErrorActionPreference = 'Stop'
Import-Module -Name $AcceptanceModule -Scope Local -Force
Assert-PmmanAcceptanceGuest
Import-Module (Join-Path $PSScriptRoot 'acceptance.psm1') -Scope Local -Force -ArgumentList $AcceptanceModule
$NodeEndpoint = @($NodeEndpoint -split ',')
$DnsEndpoint = @($DnsEndpoint -split ',')
if (!$NodeEndpoint.Count -or !$DnsEndpoint.Count -or $NodeEndpoint.Count -gt 8 -or $DnsEndpoint.Count -gt 8) {
    throw 'Expected explicit approved UDP endpoints.'
}
foreach ($endpoint in @($NodeEndpoint) + @($DnsEndpoint)) { Assert-P2pEndpoint $endpoint }
$result = [ordered]@{
    passed = $false
    profile = 'PrivateNat'
    tests = @()
    addresses = @()
    routes = @()
    errors = @()
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
try {
    $result.addresses = @(Get-NetIPAddress -AddressFamily IPv4 |
            Select-Object InterfaceIndex, InterfaceAlias, IPAddress, PrefixLength, AddressState)
}
catch {
    $result.errors += 'IPv4 address inventory failed'
}
try {
    $result.routes = @(Get-NetRoute -DestinationPrefix '0.0.0.0/0' |
            Where-Object AddressFamily -eq 2 |
            Select-Object InterfaceIndex, InterfaceAlias, NextHop, RouteMetric, Publish, State)
}
catch {
    $result.errors += 'IPv4 default-route inventory failed'
}

function Resolve-UdpTarget([string] $Endpoint) {
    if ($Endpoint -notmatch '^(?<host>\[[^\]]+\]|[^:]+):(?<port>[0-9]{1,5})$') {
        throw "UDP endpoint must be host:port or [ipv6]:port: $Endpoint"
    }
    $hostName = $Matches.host.Trim('[', ']')
    $port = [int] $Matches.port
    if ($port -lt 1 -or $port -gt 65535) { throw "UDP endpoint port is invalid: $Endpoint" }
    $address = [Net.Dns]::GetHostAddresses($hostName) |
        Sort-Object { if ($_.AddressFamily -eq [Net.Sockets.AddressFamily]::InterNetwork) { 0 } else { 1 } } |
        Select-Object -First 1
    if (!$address) { throw 'The UDP endpoint has no address.' }
    Assert-PmmanPublicHost $address.ToString()
    [pscustomobject]@{ Host = $hostName; Port = $port; Address = $address }
}

function New-Payload([string] $Kind) {
    if ($Kind -eq 'node') {
        $bytes = New-Object byte[] 24
        [Text.Encoding]::ASCII.GetBytes('PMMPING1').CopyTo($bytes, 0)
        [Guid]::NewGuid().ToByteArray().CopyTo($bytes, 8)
        return $bytes
    }
    $id = [Guid]::NewGuid().ToByteArray()
    # An ordinary DNS query for the reserved example.org domain.
    return [byte[]] ($id[0], $id[1], 1, 0, 0, 1, 0, 0, 0, 0, 0, 0,
        7, 101, 120, 97, 109, 112, 108, 101, 3, 111, 114, 103, 0, 0, 1, 0, 1)
}

$targets = @()
$targets += @($NodeEndpoint | ForEach-Object { [pscustomobject] @{ Endpoint = $_; Kind = 'node' } })
$targets += @($DnsEndpoint | ForEach-Object { [pscustomobject] @{ Endpoint = $_; Kind = 'dns' } })
if ($Matrix) {
    # Non-service port/payload combinations are trace controls, never positive
    # response assertions. Send only to explicitly approved addresses and ports.
    $endpoints = @($NodeEndpoint) + @($DnsEndpoint)
    $targets = @()
    foreach ($endpoint in ($endpoints | Select-Object -Unique)) {
        foreach ($kind in @('node','dns')) {
            $expected = ($kind -eq 'node' -and $endpoint -in $NodeEndpoint) -or ($kind -eq 'dns' -and $endpoint -in $DnsEndpoint)
            $targets += [pscustomobject]@{Endpoint=$endpoint;Kind=$kind;ExpectedReply=$expected}
        }
    }
}

if ($SendDelaySeconds) { Start-Sleep -Seconds $SendDelaySeconds }
for ($round = 0; $round -lt $Rounds; $round++) {
foreach ($target in $targets) {
    $socket = $null
    $entry = [ordered]@{
        endpoint = $target.Endpoint
        round = $round
        kind = $target.Kind
        expectedReply = if ($Matrix) { $target.ExpectedReply } else { $true }
        received = $false
        error = $null
    }
    try {
        $resolved = Resolve-UdpTarget $target.Endpoint
        $entry.destination = "$($resolved.Address):$($resolved.Port)"
        $socket = [Net.Sockets.UdpClient]::new($resolved.Address.AddressFamily)
        $socket.Client.ReceiveTimeout = $ReceiveTimeoutMs
        [byte[]]$bytes = New-Payload $target.Kind
        $remote = [Net.IPEndPoint]::new($resolved.Address, $resolved.Port)
        $sentAt = [DateTimeOffset]::UtcNow
        $null = $socket.Send($bytes, $bytes.Length, $remote)
        $entry.sentUtc = $sentAt.ToString('o')
        $entry.local = $socket.Client.LocalEndPoint.ToString()
        $sender = [Net.IPEndPoint]::new($resolved.Address, 0)
        $reply = $socket.Receive([ref] $sender)
        if (!$sender.Address.Equals($resolved.Address) -or $sender.Port -ne $resolved.Port) {
            throw 'UDP response source did not match the requested endpoint'
        }
        if ($target.Kind -eq 'node') {
            if ([Convert]::ToBase64String($reply) -cne [Convert]::ToBase64String($bytes)) {
                throw 'UDP challenge echo did not match this request'
            }
        } elseif ($reply.Length -lt 12 -or $reply[0] -ne $bytes[0] -or $reply[1] -ne $bytes[1] -or ($reply[2] -band 128) -eq 0) {
            throw 'DNS UDP reply did not match the query transaction'
        }
        $entry.received = $true
        $entry.receivedUtc = [DateTimeOffset]::UtcNow.ToString('o')
        $entry.elapsedMs = ([DateTimeOffset]::UtcNow - $sentAt).TotalMilliseconds
        $entry.bytes = $reply.Length
        $entry.source = $sender.ToString()
    }
    catch {
        $entry.error = $_.Exception.GetType().Name
    }
    finally {
        if ($socket) { $socket.Dispose() }
    }
    $result.tests += [pscustomobject] $entry
    $result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $OutDir 'progress.json') -Encoding utf8
}
if ($round -lt $Rounds - 1 -and $RoundIntervalSeconds) { Start-Sleep -Seconds $RoundIntervalSeconds }
}

try {
    $result.nodePassed = @($result.tests | Where-Object { $_.expectedReply -and $_.kind -eq 'node' -and $_.received }).Count -eq (@($NodeEndpoint).Count * $Rounds)
    $result.dnsPassed = @($result.tests | Where-Object { $_.expectedReply -and $_.kind -eq 'dns' -and $_.received }).Count -eq (@($DnsEndpoint).Count * $Rounds)
    $result.passed = $result.nodePassed -and $result.dnsPassed
}
catch {
    $result.errors += 'UDP result aggregation failed'
}
finally {
    Write-P2pResult $OutDir $result
}
if (!$result.passed) { exit 1 }
