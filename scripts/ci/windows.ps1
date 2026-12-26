#requires -Version 7.4
# Build and test a clean Windows checkout. Never start the UAC client or service.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
foreach ($runner in 'pwsh', 'powershell') {
    & $runner -NoProfile -NonInteractive -File ./scripts/qa/windows-acceptance.tests.ps1
    & $runner -NoProfile -NonInteractive -File ./scripts/qa/rate-acceptance.tests.ps1
    & $runner -NoProfile -NonInteractive -File ./scripts/qa/p2p-acceptance.tests.ps1
    & $runner -NoProfile -NonInteractive -File ./scripts/txgz/test-release-version.ps1
}
$target = 'x86_64-pc-windows-msvc'
$sidecar = "src-tauri/binaries/pmman-network-service-$target.exe"
if (Test-Path -LiteralPath $sidecar) {
    throw 'Use a clean CI checkout. Refusing to overwrite an existing sidecar.'
}

if ($env:VSCMD_ARG_TGT_ARCH -notin 'x64', 'amd64' -or !(Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'No registered MSVC x64 toolchain. Use a Visual Studio x64 developer shell.' }
    & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -VsInstallationPath $vs -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
}
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --component 'clippy,rustfmt' --target $target

foreach ($crate in 'client-core', 'protocol', 'service', 'src-tauri', 'acceptance') {
    cargo fmt --manifest-path "$crate/Cargo.toml" --check
}
foreach ($crate in 'client-core', 'protocol', 'service') {
    cargo clippy --locked --manifest-path "$crate/Cargo.toml" --target $target --all-targets -- -D warnings
    cargo test --locked --manifest-path "$crate/Cargo.toml" --target $target
}

cargo clippy --locked --manifest-path acceptance/Cargo.toml --target $target --all-targets -- -D warnings
cargo test --locked --manifest-path acceptance/Cargo.toml --target $target --lib
cargo build --locked --manifest-path service/Cargo.toml --target $target --bin pmman-network-service
New-Item -ItemType Directory -Path src-tauri/binaries -Force | Out-Null
Copy-Item -LiteralPath "service/target/$target/debug/pmman-network-service.exe" -Destination $sidecar

# tauri-build needs a real sidecar even for library tests. The existing update
# profile has no offline installers. Scope it to this check and library tests.
$previousConfig = $env:TAURI_CONFIG
try {
    $env:TAURI_CONFIG = Get-Content -Raw -LiteralPath src-tauri/tauri-update.conf.json
    cargo clippy --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol --target $target --all-targets -- -D warnings
    cargo test --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol --target $target --lib
} finally {
    $env:TAURI_CONFIG = $previousConfig
    Remove-Item -LiteralPath $sidecar
}
