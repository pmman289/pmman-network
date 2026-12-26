# Retain per-request UDP trace evidence without configuring host packet
# capture, changing the NAT gateway or approving a privileged maintenance plan.
[CmdletBinding()]
param([switch]$PublicAcceptance,[string]$DeploymentPath,[switch]$Matrix)
$ErrorActionPreference = 'Stop'
if (!$PublicAcceptance -or !$DeploymentPath) { throw 'Explicit test profile and public acceptance opt-in required.' }
$scripts = Split-Path -Parent $PSScriptRoot
$root = Split-Path -Parent $scripts
$common = Join-Path $scripts 'windows-acceptance.psm1'
Import-Module -Name $common -Scope Local -Force
Import-Module (Join-Path $PSScriptRoot 'acceptance.psm1') -Scope Local -Force -ArgumentList $common
Import-Module (Join-Path $PSScriptRoot 'evidence.psm1') -Scope Local -Force
$runnerRoot = Join-Path $env:USERPROFILE '.agents\skills\hyperv-test-executables\scripts'
$runner = Join-Path $runnerRoot 'Invoke-HyperVExecutableTest.ps1'
$artifact = Join-Path $root 'acceptance\target\x86_64-pc-windows-msvc\release\pmman-p2p-acceptance.exe'
Assert-P2pQueue (& (Join-Path $runnerRoot 'Get-HyperVExecutableTestQueue.ps1') | ConvertFrom-Json) 1
$config = Read-P2pProfile (Join-Path $root 'artifacts') $DeploymentPath
$null = Get-P2pTestMaster $config
$nodes = @(Get-P2pEntries $config | Where-Object mode -eq 'udp' | ForEach-Object probe | Sort-Object -Unique)
$dns = @($config.dns_endpoints | Sort-Object -Unique)
foreach ($targets in @($nodes,$dns)) {
    if (!$targets.Count -or $targets.Count -gt 8) { throw 'Expected 1-8 approved UDP probes and DNS controls per type.' }
    foreach ($endpoint in $targets) { Assert-P2pEndpoint $endpoint }
}
$arguments = '"{HOSTINPUT:scenario}\udp-diagnostic.ps1" -AcceptanceModule "{HOSTINPUT:common}" -OutDir "{OUTDIR}" -NodeEndpoint "' + ($nodes -join ',') + '" -DnsEndpoint "' + ($dns -join ',') + '"'
$arguments += if ($Matrix) { ' -Matrix -Rounds 1 -ReceiveTimeoutMs 2000' } else { ' -Rounds 3' }
$inputs = @(@{Name='common';Path=$common;Mode='Vhdx'},@{Name='scenario';Path=$PSScriptRoot;Mode='Vhdx'})
$summary = & $runner -ArtifactPath $artifact -AcceptUacPrompt -Arguments $arguments -ReadOnlyHostInput $inputs -AllowNetworkWithHostInputs -NetworkProfile PrivateNat -ActionsJson '[{"type":"wait_result_file","path":"{OUTDIR}\\application-result.json","timeoutMs":300000},{"type":"screenshot","name":"udp-diagnostic.png"}]' -AssertResultFile '{OUTDIR}\application-result.json' -AssertResultJsonPointer '/passed' -AssertResultEqualsJson 'true' -ExecutionTimeoutSeconds 420 | ConvertFrom-Json
Write-Output "request_id=$($summary.RequestId) result=$($summary.ResultPath)"
$null = Read-P2pReceipt $summary @('scenario','common') 'udp-diagnostic.png'
Write-Output 'guest_udp_diagnostics=passed'
