# Trusted host-side evidence processing. Never run the desktop, installer,
# WireGuard tools, or a guest script on the workstation.
$ErrorActionPreference = 'Stop'

function Read-P2pProfile {
    param([string]$Artifacts,[string]$Path)
    $base = [IO.Path]::GetFullPath($Artifacts).TrimEnd('\') + '\'
    $file = Get-Item -LiteralPath $Path
    if ($file -isnot [IO.FileInfo] -or $file.Extension -ine '.json' -or
        !$file.FullName.StartsWith($base,[StringComparison]::OrdinalIgnoreCase) -or
        $file.Name -in @('txgz-deployment.json','txgz-credentials.json')) {
        throw 'Use dedicated acceptance JSON files under artifacts.'
    }
    for ($item = $file; $item; $item = $(if ($item -is [IO.FileInfo]) { $item.Directory } else { $item.Parent })) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected test profile link.' }
        if ($item.FullName -ieq $base.TrimEnd('\')) { break }
    }
    try { return (Get-Content -LiteralPath $file.FullName -Raw -Encoding UTF8 | ConvertFrom-Json) }
    catch { throw 'Invalid test profile JSON.' }
}

function Assert-P2pQueue {
    param($Queue,[int]$Count)
    if ($Queue.BrokerHealthy -isnot [bool] -or !$Queue.BrokerHealthy -or
        $Queue.PlatformHealthy -isnot [bool] -or !$Queue.PlatformHealthy -or
        [int]$Queue.PoolMaxWorkers -lt $Count) {
        throw "An available SYSTEM broker with capacity for $Count simultaneous workers is required."
    }
}

function Assert-P2pReceipt {
    param($Summary,$Broker,$Guest,[string[]]$InputNames)
    foreach ($flag in @('HarnessSucceeded','TestEvaluated','TestPassed','OverallSucceeded','SystemPromptContractProven','PayloadChildDeleted')) {
        if ($Summary.$flag -isnot [bool] -or !$Summary.$flag) { throw 'Missing harness or application success evidence.' }
    }
    if (!$Summary.RequestId -or $Summary.RequestId -cne $Broker.RequestId -or $null -eq $Broker.PoolWorkerId -or
        $Summary.PoolWorkerId -ne $Broker.PoolWorkerId -or $Broker.VmFinalState -cne 'Off' -or
        $Broker.HarnessSucceeded -isnot [bool] -or !$Broker.HarnessSucceeded -or
        $Guest.HarnessSucceeded -isnot [bool] -or !$Guest.HarnessSucceeded -or
        $Guest.ProcessCleanup.Success -isnot [bool] -or !$Guest.ProcessCleanup.Success -or
        $Broker.EvidenceWarnings -or $Summary.MissingEvidence) { throw 'Incomplete broker or guest cleanup evidence.' }
    if (@($Broker.HostInputs).Count -ne $InputNames.Count) { throw 'Unexpected host input count.' }
    foreach ($name in $InputNames) {
        $found = @($Broker.HostInputs | Where-Object { $_.Name -ceq $name })
        if ($found.Count -ne 1 -or $found[0].SelectedTransport -ine 'Vhdx') {
            throw 'Immutable guest input evidence is missing.'
        }
    }
}

function Read-P2pReceipt {
    param($Summary,[string[]]$InputNames,[string]$Screenshot)
    if (!$Summary.ResultPath -or [IO.Path]::GetFileName($Summary.ResultPath) -cne $Summary.RequestId) {
        throw 'No bounded broker result.'
    }
    $broker = Get-Content -Raw -LiteralPath (Join-Path $Summary.ResultPath 'broker-result.json') -Encoding UTF8 | ConvertFrom-Json
    $guest = Get-Content -Raw -LiteralPath (Join-Path $Summary.ResultPath 'result.json') -Encoding UTF8 | ConvertFrom-Json
    Assert-P2pReceipt $Summary $broker $guest $InputNames
    $image = Get-Item -LiteralPath (Join-Path $Summary.ResultPath $Screenshot)
    if (!$image.Length) { throw 'Missing guest screenshot.' }
    $app = Get-Content -Raw -LiteralPath (Join-Path $Summary.ResultPath 'application-result.json') -Encoding UTF8 | ConvertFrom-Json
    if ($app.passed -isnot [bool] -or !$app.passed) { throw 'Guest verification failed.' }
    return $app
}

function Get-P2pPublicSample {
    param([object[]]$Nodes,[object[]]$Sessions)
    $payload = @{
        nodes = @($Nodes | Select-Object id,interface,route_table,public_key)
        sessions = @($Sessions | Select-Object public_key,ipv4,ipv6)
    }
    # Constant program with JSON on stdin. No secrets, user-controlled shell
    # syntax, or wg dump. Check each gateway's public key before collecting.
    $program = [Convert]::ToBase64String([IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'observe.py')))
    $command = "python3 -c 'import base64;exec(base64.b64decode(" + '"' + $program + '"' + "))'"
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = (Get-Command ssh.exe -CommandType Application).Source
    $info.Arguments = '-T -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=5 -o ServerAliveInterval=2 -o ServerAliveCountMax=2 txgz "' + $command.Replace('"','\"') + '"'
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $child = [Diagnostics.Process]::Start($info)
    try {
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        $child.StandardInput.WriteLine(($payload | ConvertTo-Json -Depth 5 -Compress))
        $child.StandardInput.Close()
        if (!$child.WaitForExit(15000)) { $child.Kill(); throw 'Observation timed out.' }
        if ($child.ExitCode -ne 0) { throw 'Read-only public observation failed.' }
        $sample = $stdout.Result | ConvertFrom-Json
        if ([long]$sample.unix -lt 1 -or @($sample.nodes).Count -ne $Nodes.Count) { throw 'Incomplete gateway evidence.' }
        foreach ($node in $Nodes) {
            $row = @($sample.nodes | Where-Object { $_.id -ceq $node.id })
            if ($row.Count -ne 1 -or @($row[0].sessions).Count -ne $Sessions.Count) { throw 'Missing gateway evidence.' }
            foreach ($session in $Sessions) {
                $observed = @($row[0].sessions | Where-Object { $_.key -ceq $session.public_key })
                if ($observed.Count -ne 1 -or $observed[0].route4 -isnot [bool] -or $observed[0].route6 -isnot [bool] -or
                    !$observed[0].PSObject.Properties['handshake']) { throw 'Missing per-session gateway evidence.' }
            }
        }
        return $sample
    } finally { $child.Dispose() }
}

function Assert-P2pSession {
    param($Session,$User,[object[]]$Samples,[long]$Baseline)
    if ($Session.publicKey -cnotmatch '\A[A-Za-z0-9+/]{43}=\z' -or !$Session.deviceId -or !$Session.entryId -or
        !$Session.physicalNodeId -or !$Session.gatewayPublicKey -or !$Session.ipv4 -or !$Session.ipv6) {
        throw 'Missing guest identities.'
    }
    foreach ($sample in $Samples) {
        $devices = @($sample.devices | Where-Object { $_.public_key -ceq $Session.publicKey })
        if ($devices.Count -ne 1) { continue }
        $device = $devices[0]
        $entry = if ($device.entry_id) { $device.entry_id } else { $device.node_id }
        if ($device.status -cne 'active' -or $device.user_id -cne $User.user_id -or
            $device.username -cne $User.username -or $device.device_id -cne $Session.deviceId -or
            $device.node_id -cne $Session.physicalNodeId -or $entry -cne $Session.entryId -or
            [long]$device.config_version -lt 1 -or
            !([Net.IPAddress]::Parse($device.ipv4.Split('/')[0])).Equals([Net.IPAddress]::Parse($Session.ipv4.Split('/')[0])) -or
            !([Net.IPAddress]::Parse($device.ipv6.Split('/')[0])).Equals([Net.IPAddress]::Parse($Session.ipv6.Split('/')[0]))) { continue }
        $node = @($sample.remote.nodes | Where-Object { $_.id -ceq $device.node_id })
        $matchesKey = @($node.sessions | Where-Object { $_.key -ceq $Session.publicKey })
        if ($node.Count -eq 1 -and $matchesKey.Count -eq 1 -and $Baseline -gt 0 -and
            [long]$matchesKey[0].handshake -ge $Baseline -and [long]$matchesKey[0].handshake -le [long]$sample.remote.unix -and
            $matchesKey[0].route4 -and $matchesKey[0].route6) { return $device }
    }
    throw 'No matching fresh public handshake and dual-stack routes for this exact lease.'
}

function Assert-P2pPairIdentities {
    param([hashtable]$Apps,[hashtable]$Users)
    # C completes before A reconnects. B stays online and must attest A's
    # rotated key. Each peer independently reports its own key and addresses.
    foreach ($role in $Users.Keys) {
        $sessions = $Apps[$role].sessions
        for ($i = 0; $i -lt $sessions.Count; $i++) {
            $expected = if ($role -ne 'a') { 'a' } elseif ($i -eq 0 -and $Users.c) { 'b','c' } else { 'b' }
            $demanded = @($sessions[$i].demanded)
            if ($demanded.Count -ne @($expected).Count) { throw 'Missing pair evidence.' }
            foreach ($peer in $expected) {
                $remote = if ($role -eq 'b') { $Apps[$peer].sessions[-1] } else { $Apps[$peer].sessions[0] }
                $seen = @($demanded | Where-Object { $_.username -ceq $Users[$peer].username })
                if ($seen.Count -ne 1 -or $seen[0].deviceId -cne $remote.deviceId -or
                    $seen[0].publicKey -cne $remote.publicKey -or
                    !([Net.IPAddress]::Parse($seen[0].ipv4.Split('/')[0])).Equals([Net.IPAddress]::Parse($remote.ipv4.Split('/')[0])) -or
                    !([Net.IPAddress]::Parse($seen[0].ipv6.Split('/')[0])).Equals([Net.IPAddress]::Parse($remote.ipv6.Split('/')[0]))) {
                    throw 'The demanded handshake identity differs from its counterpart.'
                }
            }
        }
    }
}

function Test-P2pCleared {
    param($Final,[object[]]$Sessions)
    foreach ($session in $Sessions) {
        $generation = @($Final.devices | Where-Object { $_.device_id -ceq $session.device_id })
        if ($generation.Count -ne 1 -or $generation[0].user_id -cne $session.user_id -or
            $generation[0].status -cnotin @('revoked','released') -or
            [long]$generation[0].config_version -lt [long]$session.config_version -or
            ([long]$generation[0].config_version -eq [long]$session.config_version -and
                $generation[0].public_key -cne $session.public_key)) { return $false }
    }
    foreach ($node in $Final.remote.nodes) {
        foreach ($session in $Sessions) {
            $found = @($node.sessions | Where-Object { $_.key -ceq $session.public_key })
            if ($found.Count -ne 1 -or $null -ne $found[0].handshake -or $found[0].route4 -or $found[0].route6) {
                return $false
            }
        }
    }
    return [bool]$Final.remote.nodes
}
