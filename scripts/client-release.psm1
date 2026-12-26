# Inspect Windows version resources without starting the package. Only local
# metadata crosses stdin. Tokens and passwords never appear on the command line.
function Invoke-PmmanClientRelease {
    [CmdletBinding()]
    param([Parameter(Mandatory = $true)][hashtable]$Request)

    $ErrorActionPreference = 'Stop'
    $root = Split-Path -Parent $PSScriptRoot
    $version = $Request.version
    if (!$Request.artifact) {
        $Request.artifact = Join-Path $root "artifacts\client-updates\Pmman-Network-$version-x64-update.exe"
    }
    $item = Get-Item -LiteralPath $Request.artifact -ErrorAction Stop
    if ($item -isnot [IO.FileInfo] -or $item.Extension -ine '.exe' -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.Length -le 0 -or $item.Length -gt 64MB) {
        throw 'Expected a regular, nonempty update .exe no larger than 64 MiB.'
    }
    # Hold a read-only share through the check and handoff. Also compare hashes
    # in Node before creating the multipart body.
    $stream = [IO.File]::Open($item.FullName, 'Open', 'Read', 'Read')
    try {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($item.FullName)
        if ($info.ProductName -cne 'Pmman Network' -or $info.ProductVersion -cne $version) {
            throw 'Installer product/version does not match the requested client release.'
        }
        $Request.artifact = $item.FullName
        $Request.sha256 = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($Request.credentialPath -and !$Request.dryRun) {
            $Request.credentialPath = (Resolve-Path -LiteralPath $Request.credentialPath).ProviderPath
        }
        $OutputEncoding = [Text.UTF8Encoding]::new($false)
        $Request | ConvertTo-Json -Depth 6 -Compress | node (Join-Path $PSScriptRoot 'client-release.mjs')
        if ($LASTEXITCODE -ne 0) { throw 'Client release checks failed. See the preceding status.' }
    } finally {
        $stream.Dispose()
    }
}
Export-ModuleMember -Function Invoke-PmmanClientRelease
