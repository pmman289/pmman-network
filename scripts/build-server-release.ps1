param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [switch]$SkipTests,
    [switch]$ImageOnly
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'txgz\release-version.ps1')
Assert-ServerReleaseVersion -Version $Version
$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-unknown-linux-musl'
$linuxRoot = '/mnt/' + $root.Substring(0, 1).ToLowerInvariant() + $root.Substring(2).Replace('\', '/')
$releaseDir = Join-Path $root "artifacts\server-releases\$Version"
$serverTarget = Join-Path $root "server\target\$target\release"
$pmmandnsSource = Join-Path $root 'vendor\pmmandns'
$pmmandnsBinary = Join-Path $pmmandnsSource 'pmmandns-linux-amd64'
if (!$ImageOnly -and (Test-Path -LiteralPath (Join-Path $releaseDir 'release.json'))) { throw 'Release version already exists; use a new version instead of overwriting an artifact.' }

function Invoke-Checked([string]$Label, [scriptblock]$Action) {
    & $Action
    if ($LASTEXITCODE -ne 0) { throw "$Label failed (exit code $LASTEXITCODE)" }
}

if ($linuxRoot.Contains("'") -or $linuxRoot -match "[\r\n]") { throw 'Unsupported checkout path for the WSL build.' }
if (!$ImageOnly) { New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null }

# Linux builds are intentionally executed in the local WSL checkout. The
# remote txgz host only receives finished artifacts from this directory.
Invoke-Checked 'Admin quality gate and embedded assets' {
    pnpm --dir (Join-Path $root 'admin') build
}
if (!$SkipTests) { Invoke-Checked 'Admin domain tests' { pnpm --dir (Join-Path $root 'admin') test } }
$runTests = if ($SkipTests) { 'no' } else { 'yes' }
$keyTool = Join-Path $PSScriptRoot 'release-keys.mjs'
$signerFingerprint = node $keyTool fingerprint
if ($LASTEXITCODE -ne 0 -or $signerFingerprint -cnotmatch '^[0-9a-f]{64}$') {
    throw 'Missing or invalid client update public key.'
}
Invoke-Checked 'WSL static build and quality gates' {
    ssh -o BatchMode=yes wsl "cd '$linuxRoot' && bash scripts/linux/build-static.sh '$Version' $runTests"
}
if (!(Test-Path -LiteralPath $pmmandnsBinary -PathType Leaf)) { throw 'Missing built DNS resource.' }

$master = Join-Path $serverTarget 'pmman-control-plane'
$node = Join-Path $serverTarget 'pmman-node'
$migrator = Join-Path $serverTarget 'pmman-migrate'
if (!(Test-Path -LiteralPath $master -PathType Leaf)) { throw "Missing master artifact: $master" }
if (!(Test-Path -LiteralPath $node -PathType Leaf)) { throw "Missing node artifact: $node" }
if (!(Test-Path -LiteralPath $migrator -PathType Leaf)) { throw "Missing migration artifact: $migrator" }
if ((node $keyTool fingerprint) -cne $signerFingerprint -or $LASTEXITCODE -ne 0) {
    throw 'The client update public key changed during compilation.'
}

# The master is deployed as a container. The image is assembled locally from
# the already-built musl binary; txgz only receives and loads this tarball.
$imageTag = "pmman-network/master:$Version"
$imageTar = Join-Path $releaseDir "pmman-master-$Version.tar"
$linuxImageTar = $linuxRoot + "/artifacts/server-releases/$Version/pmman-master-$Version.tar"
Invoke-Checked 'WSL master image build' {
    ssh -o BatchMode=yes wsl "cd '$linuxRoot' && docker --host unix:///var/run/docker.sock build --file docker/master.Dockerfile --tag '$imageTag' --tag 'pmman-network/master:local' ."
}
if ($ImageOnly) {
    Write-Output "master_image=$imageTag"
    Write-Output 'master_image_build=passed'
    return
}
Invoke-Checked 'WSL master image export' {
    ssh -o BatchMode=yes wsl "docker --host unix:///var/run/docker.sock image save --output '$linuxImageTar' '$imageTag'"
}

Copy-Item -LiteralPath $master -Destination (Join-Path $releaseDir 'pmman-control-plane') -Force
Copy-Item -LiteralPath $node -Destination (Join-Path $releaseDir 'pmman-node') -Force
Copy-Item -LiteralPath $migrator -Destination (Join-Path $releaseDir 'pmman-migrate') -Force
# The node self-update endpoint serves this resource. Keep the payload name
# versioned while the systemd executable remains /bin/pmman-node.
$nodeResourceName = "pmman-node-$Version"
Copy-Item -LiteralPath $node -Destination (Join-Path $releaseDir $nodeResourceName) -Force
foreach ($helper in @('activate-server-release.py', 'provision.py', 'probe.py')) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "txgz\$helper") -Destination (Join-Path $releaseDir $helper)
}

function File-Entry([string]$Path, [string]$Name) {
    $item = Get-Item -LiteralPath $Path
    [ordered]@{
        fileName = $Name
        size = [int64]$item.Length
        sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

$nodeManifest = File-Entry (Join-Path $releaseDir 'pmman-node') 'pmman-node'
$nodeManifest['pmmandnsSha256'] = (Get-FileHash -LiteralPath $pmmandnsBinary -Algorithm SHA256).Hash.ToLowerInvariant()
Copy-Item -LiteralPath (Join-Path $root 'docker-compose.yml') -Destination (Join-Path $releaseDir 'docker-compose.yml')
$manifest = [ordered]@{
    schemaVersion = 1
    product = 'pmman-network-server'
    releaseVersion = $Version
    target = $target
    clientUpdatePublicKeySha256 = $signerFingerprint
    builtAt = [DateTimeOffset]::UtcNow.ToString('o')
    master = File-Entry (Join-Path $releaseDir 'pmman-control-plane') 'pmman-control-plane'
    migrator = File-Entry (Join-Path $releaseDir 'pmman-migrate') 'pmman-migrate'
    masterImage = File-Entry $imageTar "pmman-master-$Version.tar"
    node = $nodeManifest
    nodeResource = File-Entry (Join-Path $releaseDir $nodeResourceName) $nodeResourceName
    helpers = @('activate-server-release.py', 'provision.py', 'probe.py', 'docker-compose.yml') | ForEach-Object { File-Entry (Join-Path $releaseDir $_) $_ }
}
$manifestPath = Join-Path $releaseDir 'release.json'
[IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))

$archive = Join-Path $releaseDir "pmman-server-node-$Version.tar.gz"
if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive -Force }
Invoke-Checked 'Server release archive' {
    tar.exe -czf $archive -C $releaseDir pmman-control-plane pmman-node pmman-migrate $nodeResourceName (Split-Path -Leaf $imageTar) release.json activate-server-release.py provision.py probe.py docker-compose.yml
}

$archiveHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
$archiveSize = (Get-Item -LiteralPath $archive).Length
Write-Output "server_release_dir=$releaseDir"
Write-Output "server_release_manifest=$manifestPath"
Write-Output "server_release_archive=$archive"
Write-Output "server_release_archive_size=$archiveSize"
Write-Output "server_release_archive_sha256=$archiveHash"
Write-Output "server_release_version=$Version"
Write-Output 'server_release_build=passed'
