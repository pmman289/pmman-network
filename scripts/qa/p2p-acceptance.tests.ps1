# Pure host-side contract tests. Never execute a scenario, read a private
# fixture, launch an application or make an IPC/network call.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tests = 0
function Assert-Case([bool]$Value,[string]$Message) {
    if (!$Value) { throw "Assertion failed ($Message)" }
    $script:tests++
}
function Assert-Rejected([scriptblock]$Block,[string]$Message) {
    $failed = $false
    try { $null = & $Block } catch { $failed = $true }
    Assert-Case $failed $Message
}
$pure = @('Get-PmmanPublicBase','Assert-PmmanPublicHost','Get-P2pTestMaster','Assert-P2pEndpoint',
    'Get-P2pEntries','Get-P2pDirectory','Get-P2pSelection','Assert-P2pInstaller','Get-P2pOwnedUser',
    'Assert-P2pQueue','Assert-P2pReceipt','Assert-P2pSession','Assert-P2pPairIdentities','Test-P2pCleared','Test-PreservedInventory')
$loaded = @()
foreach ($file in @('windows-acceptance.psm1','run-p2p-hyperv.ps1','p2p\guest-acceptance.ps1',
    'p2p\guest-offline-install.ps1','p2p\udp-diagnostic.ps1','p2p\run-udp-trace.ps1',
    'p2p\acceptance.psm1','p2p\evidence.psm1')) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $root $file),[ref]$null,[ref]$errors)
    Assert-Case (!$errors.Count) "$file syntax"
    $source = $ast.Extent.Text
    $commands = @($ast.FindAll({param($n) $n -is [Management.Automation.Language.CommandAst]}, $true) |
        ForEach-Object { $_.GetCommandName() })
    Assert-Case ($source -notmatch 'HostThirdClient|ThirdMayRelay|Start-Transcript|Invoke-RestMethod|Trace-RequestUdp|\.Exception\.Message|Stop-Process') "$file isolation"
    if ($file -like 'p2p\guest*.ps1' -or $file -like '*udp-diagnostic.ps1') {
        Assert-Case ($commands[0] -eq 'Import-Module' -and $commands[1] -eq 'Assert-PmmanAcceptanceGuest') "$file guard"
        Assert-Case ($commands -contains 'Write-P2pResult') "$file atomic evidence"
    }
    if ($file -eq 'run-p2p-hyperv.ps1') {
        Assert-Case ($source.Contains('-GroupId $group -GroupSize $count') -and $source.Contains('Assert-P2pQueue') -and
            $source.Contains('-NetworkProfile None') -and $source.Contains('[int]$ClientCount = 3') -and
            !$source.Contains('txgz-credentials') -and !$source.Contains('Get-ChildItem')) 'group and canonical installer'
        Assert-Case ($source.IndexOf('Assert-P2pQueue') -lt $source.IndexOf('Read-P2pProfile') -and
            $source.Contains('!$PublicAcceptance') -and $source.Contains('!$OfflineInstall')) 'opt-in before provision'
    }
    if ($file -eq 'p2p\guest-acceptance.ps1') {
        Assert-Case ($commands -notcontains 'Echo' -and $commands -contains 'Send-P2pEcho' -and
            $source.Contains('Send-P2pEcho $peerIp6') -and $source.Contains('Send-P2pDatagrams $peerIp6') -and
            $source.Contains('Send-P2pDatagrams $thirdIp6')) 'dual-stack data, no alias'
        Assert-Case ($source.Contains('Wait-DirectFlow') -and $source.Contains('Verify-Handshakes') -and
            $source.Contains('fallbackCount -gt') -and $source.Contains('list_port_forwards')) 'path and traffic evidence'
        Assert-Case ($source.IndexOf('$env:PMMAN_CONTROL_PLANE = $master') -lt $source.IndexOf('Start-Process')) 'test origin'
    }
    foreach ($fn in $ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst]},$false)) {
        if ($fn.Name -in $pure) {
            $loaded += $fn.Name
            . ([scriptblock]::Create($fn.Extent.Text))
        }
    }
}
Assert-Case (!(Compare-Object $pure $loaded)) 'all pure functions loaded'
Assert-Case ((Get-P2pTestMaster @{profile='test';master='https://qa.example/'}) -ceq 'https://qa.example') 'test base'
foreach ($bad in @('https://network.pmman.tech','https://NETWORK.pmman.tech.:443','http://qa.example',
    'https://127.0.0.1','https://user@qa.example','https://192.168.1.10','https://[::1]')) {
    Assert-Rejected { Get-P2pTestMaster @{profile='acceptance';master=$bad} } 'unsafe authority'
}
foreach ($profile in @('production','', 'dev')) {
    Assert-Rejected { Get-P2pTestMaster @{profile=$profile;master='https://qa.example'} } 'explicit test profile'
}
$node = @{
    id='physical'; interface='pmman-qa'; public_key=('A'*43+'=');route_table='51800'
    entries=@(
        @{entry_id='entry-b';probe_endpoint='qa.example:10';wireguard_endpoint='qa.example:11';probe_mode='icmp'},
        @{entry_id='entry-a';probe_endpoint='qa.example:20';wireguard_endpoint='qa.example:21'},
        @{entry_id='disabled';enabled=$false}
    )
}
$entrySet = @(Get-P2pEntries @{nodes=@($node)})
Assert-Case ($entrySet.Count -eq 2 -and $entrySet[1].mode -ceq 'udp') 'multiple entries'
$nodes = @(
    @{entryId='entry-b';nodeId='legacy';physicalNodeId='physical';probeEndpoint='qa.example:10';wireguardEndpoint='qa.example:11';probeMode='icmp';healthy=$true;latencyMs=5},
    @{entryId='entry-a';nodeId='legacy';physicalNodeId='physical';probeEndpoint='qa.example:20';wireguardEndpoint='qa.example:21';healthy=$true;latencyMs=5}
)
$directory = @(Get-P2pDirectory $entrySet @{nodes=$nodes})
Assert-Case ((Get-P2pSelection $directory).id -ceq 'entry-a') 'ordinal tiebreak'
$directory[0].sortOrder = -1
Assert-Case ((Get-P2pSelection $directory).id -ceq 'entry-b') 'sort order tiebreak'
$directory[0].latency = $null
Assert-Case ((Get-P2pSelection $directory).id -ceq 'entry-a') 'missing sample sorts last'
$directory[1].latency = $null
Assert-Case ((Get-P2pSelection $directory).id -ceq 'entry-b') 'filtered probes'
Assert-Case ((Get-P2pSelection $directory 'entry-a' 'physical').id -ceq 'entry-a') 'manual entry'
Assert-Rejected { Get-P2pSelection $directory '' 'other' } 'different node'
$nodes[0].physicalNodeId='other'
Assert-Rejected { Get-P2pDirectory $entrySet @{nodes=$nodes} } 'physical mismatch'
$nodes[0].physicalNodeId='physical'
$nodes[0].probeMode='udp'
Assert-Rejected { Get-P2pDirectory $entrySet @{nodes=$nodes} } 'incorrect probe mode'
$legacy = $node.Clone()
$legacy.Remove('entries')
$legacy.probe_endpoint='legacy.example:10'
$legacy.wireguard_endpoint='legacy.example:11'
$rows = @(Get-P2pEntries @{nodes=@($legacy)})
$live = @{nodeId='physical';entryId='physical-default';probeEndpoint=$legacy.probe_endpoint;wireguardEndpoint=$legacy.wireguard_endpoint;healthy=$true}
Assert-Case ((Get-P2pDirectory $rows @{nodes=@($live)}).id -ceq 'physical-default') 'legacy synthesized entry'
foreach ($table in @('0','main','254','123;bad','4294967296')) {
    $legacy.route_table = $table
    Assert-Rejected { Get-P2pEntries @{nodes=@($legacy)} } 'unsafe routing table'
}
foreach ($bad in @('1.14.226.49:51840','[::1]:9','qa.example:0','qa.example:65536','qa.example:500 evil')) {
    Assert-Rejected { Assert-P2pEndpoint $bad } 'unsafe endpoint'
}
$installer = @{
    Name='Pmman Network_1.0.0-alpha_x64-setup.exe'; Length=120MB; Attributes=0
    VersionInfo=@{ProductVersion='1.0.0-alpha';ProductName='Pmman Network'}
}
Assert-P2pInstaller $installer '1.0.0-alpha'
Assert-Rejected { Assert-P2pInstaller $installer '1.0.0' } 'stale package'
$installer.Length=5MB
Assert-Rejected { Assert-P2pInstaller $installer '1.0.0-alpha' } 'update replacing full installer'
$queue = @{BrokerHealthy=$true;PlatformHealthy=$true;PoolMaxWorkers=2}
Assert-P2pQueue $queue 2
Assert-Rejected { Assert-P2pQueue $queue 3 } 'no physical fallback'
$queue.BrokerHealthy='false'
Assert-Rejected { Assert-P2pQueue $queue 2 } 'strict broker flags'
$summary = @{HarnessSucceeded=$true;TestEvaluated=$true;TestPassed=$true;OverallSucceeded=$true;
    SystemPromptContractProven=$true;PayloadChildDeleted=$true;PoolWorkerId=1;RequestId='request'}
$broker = @{HarnessSucceeded=$true;PoolWorkerId=1;RequestId='request';VmFinalState='Off';HostInputs=@(@{Name='fixture';SelectedTransport='Vhdx'})}
$guest = @{HarnessSucceeded=$true;ProcessCleanup=@{Success=$true}}
Assert-P2pReceipt $summary $broker $guest @('fixture')
foreach ($flag in @('TestPassed','TestEvaluated','HarnessSucceeded','PayloadChildDeleted')) {
    $bad = $summary.Clone()
    $bad[$flag] = 'false'
    Assert-Rejected { Assert-P2pReceipt $bad $broker $guest @('fixture') } 'strict flags'
}
$broker.HostInputs[0].SelectedTransport='Share'
Assert-Rejected { Assert-P2pReceipt $summary $broker $guest @('fixture') } 'no share'
$group = 'a'*32
$user = @{role='user';user_id='031e1f1e-3ebc-4419-9dd9-6630af1d90de';username="p2p-$group-a"}
$owned = Get-P2pOwnedUser $user $group 'a'
Assert-Rejected { Get-P2pOwnedUser $user $group 'c' } 'wrong role identity'
$user.role = 'admin'
Assert-Rejected { Get-P2pOwnedUser $user $group 'a' } 'no admin disable'
$session = @{publicKey=('B'*43+'=');gatewayPublicKey=$node.public_key;deviceId='device';entryId='entry-b';
    physicalNodeId='physical';ipv4='10.1.0.2/32';ipv6='fd00::2/128'}
$lease = @{public_key=$session.publicKey;username=$owned.username;user_id=$owned.user_id;device_id='device';
    node_id='physical';entry_id='entry-b';ipv4='10.1.0.2';ipv6='fd00:0::2';status='active';config_version=4}
$observation = @{key=$session.publicKey;handshake=121;route4=$true;route6=$true}
$sample = @{remote=@{unix=125;nodes=@(@{id='physical';sessions=@($observation)})};devices=@($lease)}
Assert-Case ((Assert-P2pSession $session $owned @($sample) 120).config_version -eq 4) 'session and dual-stack route'
Assert-Rejected { Assert-P2pSession $session $owned @($sample) 122 } 'stale handshake'
$observation.route6=$false
Assert-Rejected { Assert-P2pSession $session $owned @($sample) 120 } 'missing IPv6 route'
$observation.route6=$true
$lease.public_key=$session.publicKey.ToLowerInvariant()
Assert-Rejected { Assert-P2pSession $session $owned @($sample) 120 } 'case-sensitive key'
$lease.public_key=$session.publicKey
$lease.status='revoked'
$observation.handshake=0
$observation.route6=$observation.route4=$false
Assert-Case (!(Test-P2pCleared $sample @($lease))) 'configured peer is not cleaned'
$observation.handshake=$null
Assert-Case (Test-P2pCleared $sample @($lease)) 'cleaned generation'
$observation.route4=$true
Assert-Case (!(Test-P2pCleared $sample @($lease))) 'leftover route'
Assert-Case (Test-PreservedInventory @('old','second') @('second','old')) 'preserve existing entries'
Assert-Case (!(Test-PreservedInventory @('old') @())) 'lost old shortcut'
Assert-Case (!(Test-PreservedInventory @() @('new'))) 'unexpected new shortcut'
$users = @{a=@{username='alice'};b=@{username='bob'};c=@{username='carol'}}
$a1 = @{username='alice';publicKey='a1';deviceId='a';ipv4='10.0.0.1';ipv6='fd00::1'}
$a2 = $a1.Clone()
$a2.publicKey = 'a2'
$b = @{username='bob';publicKey='b';deviceId='b';ipv4='10.0.0.2';ipv6='fd00::2'}
$c = @{username='carol';publicKey='c';deviceId='c';ipv4='10.0.0.3';ipv6='fd00::3'}
$apps = @{a=@{sessions=@($a1.Clone(),$a2.Clone())};b=@{sessions=@($b.Clone())};c=@{sessions=@($c.Clone())}}
$apps.a.sessions[0].demanded = @($b,$c)
$apps.a.sessions[1].demanded = @($b)
$apps.b.sessions[0].demanded = @($a2)
$apps.c.sessions[0].demanded = @($a1)
Assert-P2pPairIdentities $apps $users
$apps.b.sessions[0].demanded = @($a1)
Assert-Rejected { Assert-P2pPairIdentities $apps $users } 'old key after reconnect'
$apps.b.sessions[0].demanded = @($a2)
$apps.c.sessions[0].demanded = @($b)
Assert-Rejected { Assert-P2pPairIdentities $apps $users } 'wrong direction'
Write-Output "p2p_acceptance_contracts=passed assertions=$tests"
