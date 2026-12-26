# Trusted orchestrator. Every application and installer runs in a broker
# guest. An explicit offline run requires no profile and no credentials.
[CmdletBinding(DefaultParameterSetName='Public')]
param(
    [Parameter(ParameterSetName='Public')][switch]$PublicAcceptance,
    [Parameter(ParameterSetName='Public')][string]$DeploymentPath,
    [Parameter(ParameterSetName='Public')][string]$CredentialsPath,
    [Parameter(ParameterSetName='Public')][ValidateSet(2,3)][int]$ClientCount = 3,
    [Parameter(ParameterSetName='Public')][ValidateSet('PrivateNat')][string]$NetworkProfile = 'PrivateNat',
    [Parameter(ParameterSetName='Offline')][switch]$OfflineInstall,
    [Parameter(ParameterSetName='Offline')][switch]$RemoveExistingWebview,
    [string]$Installer,
    [string]$Version
)
$ErrorActionPreference = 'Stop'
if (!$OfflineInstall -and (!$PublicAcceptance -or !$DeploymentPath -or !$CredentialsPath)) {
    throw 'Specify -OfflineInstall or explicitly opt into -PublicAcceptance with test DeploymentPath and CredentialsPath.'
}
$root = Split-Path -Parent $PSScriptRoot
$artifacts = Join-Path $root 'artifacts'
$scenario = Join-Path $PSScriptRoot 'p2p'
$common = Join-Path $PSScriptRoot 'windows-acceptance.psm1'
Import-Module -Name $common -Scope Local -Force
Import-Module (Join-Path $PSScriptRoot 'windows-build.psm1') -Scope Local -Force
Import-Module (Join-Path $scenario 'acceptance.psm1') -Scope Local -Force -ArgumentList $common
Import-Module (Join-Path $scenario 'evidence.psm1') -Scope Local -Force
$skill = Join-Path $env:USERPROFILE '.agents\skills\hyperv-test-executables\scripts'
$runner = Join-Path $skill 'Invoke-HyperVExecutableTest.ps1'
$queueRunner = Join-Path $skill 'Get-HyperVExecutableTestQueue.ps1'
$artifact = Join-Path $root 'acceptance\target\x86_64-pc-windows-msvc\release\pmman-p2p-acceptance.exe'
$version = Get-PmmanClientVersion $Version
$canonical = Join-Path $artifacts "windows-installer\Pmman Network_$($version)_x64-setup.exe"
if ($Installer -and (Get-Item -LiteralPath $Installer).FullName -ine $canonical) {
    throw 'Submit the canonical full installer built by build-windows-installer.ps1.'
}
$installer = $canonical
foreach ($path in @($runner,$queueRunner,$artifact,$installer)) {
    if (!(Test-Path -LiteralPath $path -PathType Leaf) -or
        ((Get-Item -LiteralPath $path).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Missing canonical broker tools or build output.'
    }
}
Assert-P2pInstaller (Get-Item -LiteralPath $installer) $version
$needed = if ($OfflineInstall) { 1 } else { $ClientCount }
Assert-P2pQueue (& $queueRunner | ConvertFrom-Json) $needed
$hash = (Get-FileHash -LiteralPath $installer).Hash
Write-Output "client_version=$version artifact_sha256=$((Get-FileHash -LiteralPath $artifact).Hash) installer_sha256=$hash"

# Every action, screenshot and typed assertion applies independently to every member.
$actions = '[{"type":"wait_result_file","path":"{OUTDIR}\\application-result.json","timeoutMs":1050000},{"type":"screenshot","name":"client-result.png"}]'
$inputs = @(
    @{Name='scenario'; Path=$scenario; Mode='Vhdx'},
    @{Name='installer'; Path=$installer; Mode='Vhdx'},
    @{Name='common'; Path=$common; Mode='Vhdx'}
)
$arguments = ' -AcceptanceModule "{HOSTINPUT:common}" -Installer "{HOSTINPUT:installer}" -OutDir "{OUTDIR}" -Version ' + $version + ' -InstallerHash ' + $hash
if ($OfflineInstall) {
    $arguments = '"{HOSTINPUT:scenario}\guest-offline-install.ps1"' + $arguments
    if ($RemoveExistingWebview) { $arguments += ' -RemoveExistingWebview' }
    $summary = & $runner -ArtifactPath $artifact -Arguments $arguments -AcceptUacPrompt -ReadOnlyHostInput $inputs -NetworkProfile None -ActionsJson $actions -AssertResultFile '{OUTDIR}\application-result.json' -AssertResultJsonPointer '/passed' -AssertResultEqualsJson 'true' -ExecutionTimeoutSeconds 1200 | ConvertFrom-Json
    $app = Read-P2pReceipt $summary @('scenario','installer','common') 'client-result.png'
    if ($app.version -cne $version -or ($RemoveExistingWebview -and !$app.webviewMissingAtInstall)) {
        throw 'The requested offline installation case was not observed.'
    }
    Write-Output "offline_install_checks=passed result=$($summary.ResultPath) webview_missing_at_install=$($app.webviewMissingAtInstall) wireguard_preexisting=$($app.wireguardPresentBeforeInstall)"
    return
}

$deployment = Read-P2pProfile $artifacts $DeploymentPath
$master = Get-P2pTestMaster $deployment
$entries = @(Get-P2pEntries $deployment)
if (@($deployment.nodes).Count -lt 2) { throw 'Cross-node testing requires two distinct physical gateways.' }
$group = [Guid]::NewGuid().ToString('N')
$roles = @('a','b','c') | Select-Object -First $ClientCount
$jobs = @{}
$users = @{}
$receipts = [Collections.Generic.List[object]]::new()
$samples = [Collections.Generic.List[object]]::new()
$owned = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
$paths = [Collections.Generic.List[string]]::new()
$cleanupErrors = [Collections.Generic.List[string]]::new()
$directory = Join-Path $artifacts "p2p-$group-private"
$evidence = Join-Path $artifacts "p2p-$group-public-evidence.json"
$report = Join-Path $artifacts "p2p-$group-harness-results.json"
$phase = 'test_profile'
$admin = $secrets = $null
$createdDirectory = $false

function Read-GroupEvidence {
    $devices = @(Invoke-PmmanMaster $master '/v1/admin/devices' $admin.token |
        Where-Object { $_.user_id -cin @($users.Values.user_id) -and $_.username -cin @($users.Values.username) } |
        Select-Object device_id,user_id,username,public_key,node_id,entry_id,config_version,ipv4,ipv6,status)
    foreach ($device in $devices) {
        if ($device.public_key -cnotmatch '\A[A-Za-z0-9+/]{43}=\z') { throw 'Invalid public key.' }
        $owned[$device.public_key] = $device
    }
    $remote = Get-P2pPublicSample $deployment.nodes @($owned.Values)
    $sample = [pscustomobject]@{devices=$devices; remote=$remote}
    $samples.Add($sample)
    return $sample
}

try {
    # Reject mismatched deployments before even authenticating. Profiles and
    # credentials must independently attest the same dedicated HTTPS origin.
    $secrets = Read-P2pProfile $artifacts $CredentialsPath
    if ($secrets.profile -cne $deployment.profile -or (Get-P2pTestMaster $secrets) -cne $master -or
        !$secrets.admin_user -or !$secrets.admin_password -or $deployment.admin_password -or $secrets.nodes) {
        throw 'Expected separate, origin-bound test files.'
    }
    $baseline = Get-P2pPublicSample $deployment.nodes @()
    $phase = 'authenticate'
    $admin = Invoke-PmmanMaster -Base $master -Path '/v1/auth/login' -Login @{
        username = $secrets.admin_user; password = $secrets.admin_password
    }
    if (!$admin.token -or $admin.role -cne 'admin' -or $admin.username -cne $secrets.admin_user -or
        $admin.must_change_password) { throw 'Expected a dedicated test administrator.' }
    $secrets = $null
    $phase = 'private_inputs'
    $null = New-Item -ItemType Directory -Path $directory
    $createdDirectory = $true
    $acl = Get-Acl -LiteralPath $directory
    $acl.SetAccessRuleProtection($true,$false)
    foreach ($sid in @([Security.Principal.WindowsIdentity]::GetCurrent().User,[Security.Principal.SecurityIdentifier]::new('S-1-5-18'))) {
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'FullControl','ContainerInherit, ObjectInherit','None','Allow'))
    }
    Set-Acl -LiteralPath $directory -AclObject $acl
    $clients = [ordered]@{}
    foreach ($role in $roles) {
        $physical = if ($role -eq 'a') { $deployment.nodes[0].id } else { $deployment.nodes[1].id }
        $clients[$role] = @{ username = "p2p-$group-$role"; physical = $physical }
    }
    $phase = 'provision'
    Write-Output "p2p_group=$group vm_clients=$ClientCount"
    foreach ($role in $roles) {
        $password = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
        $created = Invoke-P2pMasterPost -Base $master -Token $admin.token -Operation create -Group $group -Role $role -Password $password
        $users[$role] = Get-P2pOwnedUser $created $group $role
        $fixture = [ordered]@{
            profile = $deployment.profile; master = $master; group = $group; role = $role
            clients = $clients; userId = $users[$role].user_id; password = $password; entries = $entries
        }
        $path = Join-Path $directory "$role.json"
        $paths.Add($path)
        Write-PmmanAcceptanceResult $path $fixture
        $fixture = $password = $null
    }
    $phase = 'submit'
    foreach ($role in $roles) {
        $memberInputs = $inputs + @(@{Name='credentials'; Path=(Join-Path $directory "$role.json"); Mode='Vhdx'})
        $memberArgs = '"{HOSTINPUT:scenario}\guest-acceptance.ps1"' + $arguments + ' -Credentials "{HOSTINPUT:credentials}" -Role ' + $role + ' -Group ' + $group
        $jobs[$role] = Start-Job -ScriptBlock {
            param($runner,$artifact,$memberArgs,$memberInputs,$actions,$profile,$group,$count)
            $ErrorActionPreference = 'Stop'
            & $runner -ArtifactPath $artifact -Arguments $memberArgs -GroupId $group -GroupSize $count -AcceptUacPrompt -ReadOnlyHostInput $memberInputs -NetworkProfile $profile -AllowNetworkWithHostInputs -ActionsJson $actions -AssertResultFile '{OUTDIR}\application-result.json' -AssertResultJsonPointer '/passed' -AssertResultEqualsJson 'true' -ExecutionTimeoutSeconds 1200
        } -ArgumentList $runner,$artifact,$memberArgs,$memberInputs,$actions,$NetworkProfile,$group,$ClientCount
    }
    $phase = 'observe'
    while (@($jobs.Values | Where-Object { $_.State -in @('Running','NotStarted') }).Count) {
        try { $null = Read-GroupEvidence }
        catch { Write-Warning 'Observation unavailable. Every session still requires independent public evidence.' }
        Start-Sleep -Seconds 2
    }
    $phase = 'application_evidence'
    $workers = [Collections.Generic.HashSet[int]]::new()
    $seenKeys = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $applications = @{}
    foreach ($role in $roles) {
        $summary = Receive-Job -Job $jobs[$role] | ConvertFrom-Json
        if ($jobs[$role].State -ne 'Completed' -or !$summary.RequestId -or !$workers.Add([int]$summary.PoolWorkerId)) {
            throw 'Each role requires its own completed broker worker.'
        }
        $receipts.Add(($summary | Select-Object RequestId,PoolWorkerId,HarnessSucceeded,TestEvaluated,TestPassed,OverallSucceeded,ResultPath))
        Write-Output "role=$role request=$($summary.RequestId) evidence=$($summary.ResultPath)"
        $app = Read-P2pReceipt $summary @('scenario','installer','common','credentials') 'client-result.png'
        $applications[$role] = $app
        if ($app.version -cne $version -or $app.group -cne $group -or $app.role -cne $role -or
            $app.sessions.Count -ne $(if ($role -eq 'a') { 2 } else { 1 }) -or
            $app.sessions[0].physicalNodeId -cne $clients[$role].physical) { throw 'Unexpected application evidence.' }
        $previous = $null
        foreach ($session in $app.sessions) {
            $node = @($deployment.nodes | Where-Object { $_.id -ceq $session.physicalNodeId })
            if ($node.Count -ne 1 -or $node[0].public_key -cne $session.gatewayPublicKey -or !$seenKeys.Add($session.publicKey)) {
                throw 'A guest key or gateway does not match this test.'
            }
            $device = Assert-P2pSession $session $users[$role] $samples.ToArray() $baseline.unix
            if ($previous -and $device.device_id -ceq $previous.device_id -and
                [long]$device.config_version -le [long]$previous.config_version) { throw 'Stale connection generation.' }
            $previous = $device
        }
    }
    Assert-P2pPairIdentities $applications $users
    if ($seenKeys.Count -ne $owned.Count) { throw 'Unexpected account device.' }
    $phase = 'disconnect_cleanup'
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $final = Read-GroupEvidence
        $clean = Test-P2pCleared $final @($owned.Values)
        if (!$clean) { Start-Sleep -Seconds 2 }
    } until ($clean -or $deadline.Elapsed.TotalSeconds -gt 60)
    if (!$clean) { throw 'A lease, peer or return route survived disconnect.' }
} catch {
    throw "P2P group $group failed during $phase. Review broker and public evidence."
} finally {
    # Never stop a worker, alter a network, or force-delete an active runner.
    # The SYSTEM broker owns admission, deadlines and cancellation for the group.
    foreach ($job in $jobs.Values) {
        if ($job.State -in @('Completed','Failed','Stopped')) { Remove-Job -Job $job -ErrorAction SilentlyContinue }
    }
    foreach ($role in $users.Keys) {
        try {
            Invoke-P2pMasterPost -Base $master -Token $admin.token -Operation disable -Identity $users[$role] -Group $group -Role $role
        } catch { $cleanupErrors.Add("disable-$role") }
    }
    if ($admin.token) {
        try { Invoke-PmmanMaster $master '/v1/auth/logout' $admin.token }
        catch { $cleanupErrors.Add('admin-logout') }
    }
    foreach ($path in $paths) {
        try { if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path } }
        catch { $cleanupErrors.Add('private-file') }
    }
    if ($createdDirectory) {
        try { [IO.Directory]::Delete($directory,$false) }
        catch { $cleanupErrors.Add('private-directory') }
    }
    if ($samples.Count) { ConvertTo-Json -InputObject $samples.ToArray() -Depth 9 | Set-Content -LiteralPath $evidence -Encoding UTF8 }
    if ($receipts.Count) { ConvertTo-Json -InputObject $receipts.ToArray() -Depth 5 | Set-Content -LiteralPath $report -Encoding UTF8 }
    if ($cleanupErrors.Count) { throw "P2P group $group cleanup failed during $phase ($($cleanupErrors -join ', '))." }
}
Write-Output 'application_handshakes_and_owned_peer_cleanup=passed'
Write-Output 'Review network boundary, broker cleanup and screenshots separately before declaring public acceptance.'
