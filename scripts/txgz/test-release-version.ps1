# Offline tests for the shared Windows server build and publication guard.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-version.ps1')

$valid = @(
    '0.0.0', '0.0.0-rc.0.00a.1-z.-', '1.2.3-rc.4',
    '18446744073709551615.18446744073709551615.18446744073709551615',
    ('1.2.3-' + ('9' * 94))
)
$invalid = @(
    '', ('a' * 64), '1.2', '01.2.3', '1.02.3', '1.2.03',
    '18446744073709551616.0.0', '0.18446744073709551616.0', '0.0.18446744073709551616',
    '1.2.3-rc.01', '1.2.3-01', '1.2.3-rc..2', '1.2.3-rc.', '1.2.3-.a', '1.2.3-',
    '1.2.3+build', '1.2.3-alpha+build', ('{0}.{1}.{2}' -f [char]0xff11, [char]0xff12, [char]0xff13),
    ('1.2.3' + [char]10),
    ('1.2.3-' + ('9' * 95))
)
foreach ($version in $valid) { Assert-ServerReleaseVersion -Version $version }
foreach ($version in $invalid) {
    try { Assert-ServerReleaseVersion -Version $version }
    catch {
        if ($_.Exception.Message -notlike 'Expected SemVer*') { throw }
        continue
    }
    throw "Accepted an invalid server release version: $version"
}
Write-Output "server_release_version_tests=$($valid.Length + $invalid.Length)"
