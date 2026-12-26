#!/usr/bin/env bash
# Invoked through ssh wsl after the host has built the embedded admin files.
set -euo pipefail
version=${1:?missing server version}
run_tests=${2:-yes}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[[:alnum:].-]+)?$ ]] || { echo 'Invalid release version' >&2; exit 2; }
[[ $run_tests == yes || $run_tests == no ]] || exit 2
if [[ -r "$HOME/.cargo/env" ]]; then . "$HOME/.cargo/env"; fi
target=x86_64-unknown-linux-musl
root="$(cd "$(dirname "$0")/../.." && pwd -P)"
cd "$root"
test -s server/admin-dist/index.html && test -s server/admin-dist/register.html || {
    echo 'Build the master admin and registration bundles first' >&2
    exit 1
}
export PMMAN_SERVER_VERSION="$version"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
export GOMAXPROCS="${GOMAXPROCS:-3}"
# Keep compiler intermediates on the WSL filesystem and give the Windows
# packaging tools only the final three static executable outputs.
cache_base="${XDG_CACHE_HOME:-$HOME/.cache}"
checkout_id="$(printf '%s' "$root" | sha256sum | cut -c1-16)"
export CARGO_TARGET_DIR="$cache_base/pmman-network/$checkout_id/target"
export CARGO_PROFILE_TEST_DEBUG=0
(
    cd vendor/pmmandns
    export CGO_ENABLED=0 GOOS=linux GOARCH=amd64
    go mod verify
    if [[ $run_tests == yes ]]; then
        go vet ./...
        go test -count=1 ./...
    fi
    go build -mod=readonly -buildvcs=false -trimpath -ldflags='-s -w' -o pmmandns-linux-amd64 ./cmd/pmmandns
)
manifest=(--locked --manifest-path server/Cargo.toml --target "$target")
if [[ $run_tests == yes ]]; then
    cargo fmt --check --manifest-path server/Cargo.toml
    cargo clippy "${manifest[@]}" --features legacy-migration --all-targets -- -D warnings
    cargo test "${manifest[@]}" --features legacy-migration -- --test-threads=2
fi
cargo build --release "${manifest[@]}" --bin pmman-control-plane --bin pmman-node
cargo build --release "${manifest[@]}" --features legacy-migration --bin pmman-migrate
destination="server/target/$target/release"
mkdir -p "$destination"
for bin in pmman-control-plane pmman-node pmman-migrate; do
    file="$CARGO_TARGET_DIR/$target/release/$bin"
    if readelf -lW "$file" | grep -q 'Requesting program interpreter'; then
        echo "$bin requires a dynamic loader" >&2
        exit 1
    fi
    install -m 0755 "$file" "$destination/$bin"
    cmp "$file" "$destination/$bin"
done
