param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$ArtifactDir,
    [switch]$Bootstrap,
    [switch]$DryRun,
    [switch]$SkipHealth
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'txgz\release-version.ps1')
Assert-ServerReleaseVersion -Version $Version
$root = Split-Path -Parent $PSScriptRoot
$remoteRoot = '/opt/pmman-network-dev'
$artifact = if ($ArtifactDir) { (Resolve-Path -LiteralPath $ArtifactDir).Path } else { Join-Path $root "artifacts\server-releases\$Version" }

if (!(Test-Path -LiteralPath $artifact -PathType Container)) { throw "Missing server release artifact directory: $artifact" }
$manifestPath = Join-Path $artifact 'release.json'
if (!(Test-Path -LiteralPath $manifestPath -PathType Leaf)) { throw "Missing server release manifest: $manifestPath" }
$manifest = Get-Content -Raw -LiteralPath $manifestPath -Encoding UTF8 | ConvertFrom-Json
if ($manifest.schemaVersion -ne 1) { throw 'Unsupported server release manifest schema.' }
if ($manifest.product -ne 'pmman-network-server' -or
    $manifest.releaseVersion -isnot [string] -or
    ![string]::Equals($manifest.releaseVersion, $Version, [StringComparison]::Ordinal)) {
    throw 'Server release manifest product/version mismatch.'
}
if ($manifest.target -ne 'x86_64-unknown-linux-musl') { throw 'Server release target must be x86_64-unknown-linux-musl.' }

function Assert-Payload($entry) {
    $name = [string]$entry.fileName
    if (!$name -or $name -notmatch '^[A-Za-z0-9_.-]+$' -or $name -in @('.', '..')) { throw "Invalid release payload name: $name" }
    $path = Join-Path $artifact $name
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing release payload: $path" }
    $item = Get-Item -LiteralPath $path
    if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -or $item.Length -le 0) {
        throw 'Release payload must be a nonempty regular file.'
    }
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ([int64]$item.Length -ne [int64]$entry.size -or $hash -ne ([string]$entry.sha256).ToLowerInvariant()) {
        throw "SHA-256/size mismatch for release payload: $name"
    }
    return $path
}

$master = Assert-Payload $manifest.master
$masterImage = Assert-Payload $manifest.masterImage
$migrator = Assert-Payload $manifest.migrator
$node = Assert-Payload $manifest.node
$resource = Assert-Payload $manifest.nodeResource
if ($manifest.master.fileName -cne 'pmman-control-plane' -or
    $manifest.masterImage.fileName -cne "pmman-master-$Version.tar" -or
    $manifest.migrator.fileName -cne 'pmman-migrate' -or
    $manifest.node.fileName -cne 'pmman-node' -or
    $manifest.nodeResource.fileName -cne "pmman-node-$Version" -or
    $manifest.nodeResource.sha256 -ne $manifest.node.sha256) {
    throw 'Manifest payloads do not match the server release contract.'
}
$helpers = @($manifest.helpers)
$expectedHelpers = @('activate-server-release.py', 'provision.py', 'probe.py', 'docker-compose.yml')
if ($helpers.Count -ne $expectedHelpers.Count -or @($helpers.fileName | Sort-Object -Unique).Count -ne $expectedHelpers.Count) {
    throw 'Missing/duplicate deployment helpers in artifact.'
}
foreach ($helper in $helpers) { $null = Assert-Payload $helper }
foreach ($name in $expectedHelpers) {
    if ($name -cnotin $helpers.fileName) { throw "Missing helper: $name" }
}
$releaseArchive = Join-Path $artifact "pmman-server-node-$Version.tar.gz"
if (!(Test-Path -LiteralPath $releaseArchive -PathType Leaf)) {
    throw "Missing reproducible release archive: $releaseArchive"
}

$clientKey = Join-Path $root 'artifacts\release-keys\client.key'
$stageKey = $Bootstrap -and (Test-Path -LiteralPath $clientKey -PathType Leaf)
if ($stageKey) {
    # Never transfer a private seed if it does not match the delivered master.
    if ($manifest.clientUpdatePublicKeySha256 -cnotmatch '^[0-9a-f]{64}$') {
        throw 'Build a new release with a public-key fingerprint before provisioning a signing key.'
    }
    node (Join-Path $PSScriptRoot 'release-keys.mjs') verify $manifest.clientUpdatePublicKeySha256
    if ($LASTEXITCODE -ne 0) { throw 'Bootstrap signing key preflight failed.' }
}

if ($DryRun) {
    Write-Output "server_release_artifact=$artifact"
    Write-Output "server_release_manifest_sha256=$((Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant())"
    Write-Output 'server_release_publish=dry-run-passed'
    return
}

$stamp = [Guid]::NewGuid().ToString('N')
$stage = "$remoteRoot/.staging/server-$Version-$stamp"
ssh -4 -o BatchMode=yes txgz "umask 077 && mkdir -p '$remoteRoot/.staging' && test ! -L '$remoteRoot/.staging' && mkdir '$stage'"
if ($LASTEXITCODE -ne 0) { throw 'Remote release staging preparation failed.' }
try {
    scp -4 -q -o BatchMode=yes $manifestPath "txgz:$stage/release.json"
    if ($LASTEXITCODE -ne 0) { throw 'Server release manifest upload failed.' }
    scp -4 -q -o BatchMode=yes $master "txgz:$stage/$([IO.Path]::GetFileName($master))"
    if ($LASTEXITCODE -ne 0) { throw 'Master binary upload failed.' }
    scp -4 -q -o BatchMode=yes $masterImage "txgz:$stage/$([IO.Path]::GetFileName($masterImage))"
    if ($LASTEXITCODE -ne 0) { throw 'Master image upload failed.' }
    scp -4 -q -o BatchMode=yes $migrator "txgz:$stage/$([IO.Path]::GetFileName($migrator))"
    if ($LASTEXITCODE -ne 0) { throw 'Migration binary upload failed.' }
    scp -4 -q -o BatchMode=yes $node "txgz:$stage/$([IO.Path]::GetFileName($node))"
    if ($LASTEXITCODE -ne 0) { throw 'Node binary upload failed.' }
    scp -4 -q -o BatchMode=yes $resource "txgz:$stage/$([IO.Path]::GetFileName($resource))"
    if ($LASTEXITCODE -ne 0) { throw 'Node resource upload failed.' }
    foreach ($helper in $helpers) {
        scp -4 -q -o BatchMode=yes (Join-Path $artifact $helper.fileName) "txgz:$stage/$($helper.fileName)"
        if ($LASTEXITCODE -ne 0) { throw 'Artifact deployment helper upload failed.' }
    }
    if ($Bootstrap) {
        # Stage privately. Activation compares an existing key and never
        # replaces it merely because the bootstrap command was repeated.
        if ($stageKey) {
            scp -4 -q -o BatchMode=yes $clientKey "txgz:$stage/bootstrap-client.key"
            if ($LASTEXITCODE -ne 0) { throw 'Bootstrap key staging failed.' }
        } else {
            Write-Warning 'No local release key. A fresh installation will have online signing disabled.'
        }
    }
    $bootstrapArgument = if ($Bootstrap) { ' --bootstrap' } else { '' }
    ssh -4 -o BatchMode=yes txgz "python3 '$stage/activate-server-release.py' '$stage' '$Version'$bootstrapArgument"
    if ($LASTEXITCODE -ne 0) { throw 'Remote server release activation failed; previous release rollback was attempted.' }
}
catch {
    if ($Bootstrap) {
        ssh -4 -o BatchMode=yes txgz "if test -f '$stage/bootstrap-client.key'; then unlink '$stage/bootstrap-client.key'; fi" 2>$null
    }
    throw "Server publication failed. Inspect the project release status and private staging at $stage."
}

if ($Bootstrap) {
    $credentialPath = Join-Path $root 'artifacts\txgz-credentials.json'
    if (!(Test-Path -LiteralPath $credentialPath -PathType Leaf)) {
        $privateDir = [System.IO.Path]::GetFullPath((Join-Path $root 'artifacts'))
        New-Item -ItemType Directory -Force -Path $privateDir | Out-Null
        $temporary = Join-Path $privateDir "bootstrap-$stamp.tmp"
        try {
            scp -4 -q -o BatchMode=yes "txgz:$remoteRoot/credentials.json" $temporary
            if ($LASTEXITCODE -ne 0) { throw 'Unable to retrieve bootstrap credentials.' }
            try {
                $credentials = Get-Content -LiteralPath $temporary -Raw -Encoding UTF8 | ConvertFrom-Json
            } catch { throw 'Invalid private bootstrap credentials file.' }
            if (!$credentials.admin_user -or !$credentials.admin_password) { throw 'Incomplete bootstrap credentials.' }
            [System.IO.File]::Move($temporary, $credentialPath)
        } finally {
            if (Test-Path -LiteralPath $temporary -PathType Leaf) { Remove-Item -LiteralPath $temporary }
        }
    }
}

if (!$SkipHealth) {
    & (Join-Path $PSScriptRoot 'verify-server-release.ps1') -Version $Version -ArtifactDir $artifact
    if ($LASTEXITCODE -ne 0) { throw 'Public server release verification failed.' }
}
Write-Output "server_release_version=$Version"
Write-Output 'server_release_publish=passed'
