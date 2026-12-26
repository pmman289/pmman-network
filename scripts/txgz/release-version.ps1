# Keep Windows packaging and publication consistent with the Linux activator
# and the server/node semver parser. The release is also a Docker image tag.
function Assert-ServerReleaseVersion([string]$Version) {
    $message = 'Expected SemVer with three UInt64 components, no build metadata and at most 100 characters.'
    if ($Version.Length -gt 100 -or
        $Version -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z') {
        throw $message
    }
    $core, $prerelease = $Version -split '-', 2
    foreach ($number in $core.Split('.')) {
        [uint64]$parsed = 0
        if ($number -cmatch '\A0[0-9]' -or ![uint64]::TryParse($number, [ref]$parsed)) {
            throw $message
        }
    }
    if ($prerelease -cmatch '(?:\A|\.)0[0-9]+(?:\.|\z)') { throw $message }
}
