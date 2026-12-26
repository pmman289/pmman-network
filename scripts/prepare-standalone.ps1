param(
    [Parameter(Position=0)][string]$OutputDirectory = '',
    [string]$Version = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Import-Module (Join-Path $PSScriptRoot 'windows-build.psm1') -Force -Scope Local
$Version = Get-PmmanClientVersion $Version
Assert-PmmanBuildIdentity $Version
$output = if ($OutputDirectory) { [IO.Path]::GetFullPath($OutputDirectory) } else { Join-Path $root 'artifacts\standalone' }
New-Item -ItemType Directory -Force -Path $output | Out-Null
$client = Join-Path $root 'src-tauri\target\release\pmman-client.exe'
$service = Join-Path $root 'service\target\x86_64-pc-windows-msvc\release\pmman-network-service.exe'
# Packaging an artifact must not stop the user's running executables or VPN.
foreach ($file in @($client,$service)) {
    $destination = Join-Path $output ([IO.Path]::GetFileName($file))
    Copy-Item -LiteralPath $file -Destination $destination -Force
    if ((Get-FileHash -LiteralPath $destination).Hash -ne (Get-FileHash -LiteralPath $file).Hash) { throw 'Package binary digest mismatch.' }
}
$settings = Join-Path $output 'pmman-client.json'
if (!(Test-Path -LiteralPath $settings)) {
    Copy-Item -LiteralPath (Join-Path $root 'config\pmman-client.json') -Destination $settings
}
Write-Output "standalone_package=$output"
Write-Output "standalone_version=$Version"
