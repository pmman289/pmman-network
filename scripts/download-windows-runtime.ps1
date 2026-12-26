param(
    [switch]$Force,
    [switch]$WireGuardOnly
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$vendor = Join-Path $root 'vendor\windows'
New-Item -ItemType Directory -Force -Path $vendor | Out-Null

# These are deliberately pinned. The hashes make a build fail closed if an
# upstream URL is changed or intercepted; update both the version and hash in
# this file when refreshing a dependency.
$packages = @(
    @{
        Name = 'wireguard-amd64-0.5.3.msi'
        Publisher = 'WireGuard LLC'
        Url = 'https://download.wireguard.com/windows-client/wireguard-amd64-0.5.3.msi'
        Sha256 = '76FCEC042C5989C5B816CD32EAED1E5B1C3B998A4B1C9ECA55F299E3314EF7E4'
    },
    @{
        # Microsoft Edge WebView2 Evergreen Standalone Installer (x64).
        # LinkId=2124701 is the official full offline installer; do not replace
        # this with LinkId=2124703, which is the ~2 MB online bootstrapper.
        Name = 'MicrosoftEdgeWebView2RuntimeInstallerX64-3676000d.exe'
        Channel = 'Evergreen Standalone x64'
        Publisher = 'Microsoft Corporation'
        Url = 'https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/dce095bb-66f3-4fd6-b0f0-fe4592ee7bc4/MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
        Sha256 = '3676000D661EF2532B384D985C4E508862F3F7C0426A9E7C66895C28D9F0C8AC'
    }
)

function Assert-RuntimePublisher([string]$Path, [string]$Publisher) {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    $expected = '^CN=' + [regex]::Escape($Publisher) + '(,|$)'
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch $expected) {
        throw "Invalid runtime signature or publisher. Expected $Publisher."
    }
}

foreach ($package in $packages) {
    if ($WireGuardOnly -and $package.Name -notlike '*.msi') { continue }
    $target = Join-Path $vendor $package.Name
    $valid = Test-Path $target -PathType Leaf
    if ($valid) {
        $actual = (Get-FileHash $target -Algorithm SHA256).Hash.ToUpperInvariant()
        $valid = $actual -eq $package.Sha256
        if (!$valid -and !$Force) {
            throw "Pinned runtime hash mismatch for $target. Delete it or rerun with -Force. expected=$($package.Sha256) actual=$actual"
        }
    }
    if (!$valid) {
        $partial = Join-Path $vendor ("download-" + [Guid]::NewGuid().ToString('N') + [IO.Path]::GetExtension($target))
        Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
        Write-Host "Downloading $($package.Name)..."
        & curl.exe --proto "=https" --proto-redir "=https" -L --fail --retry 3 --connect-timeout 20 --max-time 600 -o $partial $package.Url
        if ($LASTEXITCODE -ne 0) { throw "Download failed: $($package.Url)" }
        $actual = (Get-FileHash $partial -Algorithm SHA256).Hash.ToUpperInvariant()
        if ($actual -ne $package.Sha256) {
            Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
            throw "Downloaded runtime hash mismatch for $($package.Name). expected=$($package.Sha256) actual=$actual"
        }
        Assert-RuntimePublisher $partial $package.Publisher
        Move-Item -LiteralPath $partial -Destination $target -Force
    }
    Assert-RuntimePublisher $target $package.Publisher
    $file = Get-Item -LiteralPath $target
    $channel = if ($package.Channel) { $package.Channel } else { $package.Name }
    Write-Output "runtime=$($file.Name) channel=$channel sha256=$($package.Sha256) bytes=$($file.Length)"
}
