#!/usr/bin/env python3
"""Read-only NSIS payload check for ssh wsl. No installer is launched.

Use a local 7-Zip installation with NSIS support and a checkout containing
the original Windows build record, dist, sidecar, runtimes and three packages.
Each member is decompressed to stdout, never installed or written to its name.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
ARTIFACTS = ROOT / "artifacts"
PRODUCT = "pmman-client.exe"
SERVICE = "pmman-network-service.exe"
CONFIG = "pmman-client.json"
MSI = "runtime/wireguard-amd64-0.5.3.msi"
WEB = "runtime/MicrosoftEdgeWebView2RuntimeInstallerX64.exe"
LEGACY = "$PLUGINSDIR/legacy-parent.ps1"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fingerprint(file):
    digest = hashlib.sha256()
    total = 0
    while block := file.read(1024 * 1024):
        digest.update(block)
        total += len(block)
    return total, digest.hexdigest()


def identity(path):
    require(path.is_file() and not path.is_symlink(), "expected a regular build input")
    with path.open("rb") as source:
        return fingerprint(source)


def members(seven, archive):
    listing = subprocess.check_output([seven, "l", "-ba", "-slt", str(archive)], timeout=60)
    paths = [item.decode("utf-8").replace("\\", "/") for item in re.findall(rb"(?m)^Path = (.+)$", listing)]
    require(len(paths) == len(set(paths)), "duplicate archive members")
    return {path for path in paths if not path.startswith("$PLUGINSDIR/") or path == LEGACY}


def member(seven, archive, name):
    # NSIS solid streams may omit the last file's size in '7z l'. Verify the
    # actual bytes, including the sidecar at the end of each installer.
    with tempfile.TemporaryFile() as data:
        subprocess.run([seven, "x", "-so", "-spd", str(archive), name], timeout=120,
                       stdin=subprocess.DEVNULL, stdout=data, check=True)
        data.seek(0)
        return fingerprint(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seven-zip", default="7z")
    args = parser.parse_args()
    record = json.loads((ARTIFACTS / "build/windows.json").read_text(encoding="utf-8"))
    version = record["version"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", version),
            "invalid Windows product version")
    require(record["target"] == "x86_64-pc-windows-msvc", "expected the Windows MSVC x64 target")
    client, sidecar, service = record["binaries"]
    exe = ROOT / "src-tauri/target/release" / PRODUCT
    binaries = {PRODUCT: identity(exe),
                SERVICE: identity(ROOT / "service/target" / record["target"] / "release" / SERVICE)}
    require(binaries[PRODUCT] == (client["bytes"], client["sha256"]), "stale UI")
    for value in (service, sidecar):
        require(binaries[SERVICE] == (value["bytes"], value["sha256"]), "stale service or sidecar")
    require(binaries[SERVICE] == identity(ROOT / "src-tauri/binaries" / sidecar["name"]), "sidecar changed")
    image = exe.read_bytes()
    index = (ROOT / "dist/index.html").read_bytes()
    refs = re.findall(rb'"(/assets/[\w.-]+)"', index)
    require([key.decode() for key in refs] == record["frontend"] and len(refs) >= 2
            and all(key in image for key in refs), "missing embedded production UI")
    require(b"127.0.0.1:1420" not in image and b"__PMMAN_UI_FIXTURE__" not in image,
            "unexpected developer URL or test bridge")
    vendor = ROOT / "vendor/windows"
    bundled = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["bundle"]["resources"]
    inputs = {target: ROOT / "src-tauri" / source for source, target in bundled.items()}
    require(set(inputs) == {CONFIG, WEB, MSI}, "full runtime configuration changed")
    require(inputs[MSI].resolve().parent == vendor and inputs[WEB].resolve().parent == vendor,
            "runtimes must come from the checked vendor directory")
    common = {**binaries, CONFIG: identity(inputs[CONFIG]), MSI: identity(inputs[MSI])}
    full = {**common, WEB: identity(inputs[WEB])}
    update = {**binaries, LEGACY: identity(ROOT / "scripts/updates/legacy-parent.ps1")}
    packages = {
        f"client-updates/Pmman-Network-{version}-x64-update.exe": update,
        f"windows-installer/Pmman Network_{version}_no-webview2_x64-setup.exe": common,
        f"windows-installer/Pmman Network_{version}_x64-setup.exe": full,
    }
    for name, expected in packages.items():
        archive = ARTIFACTS / name
        size, sha = identity(archive)
        require(members(args.seven_zip, archive) == set(expected), "incorrect NSIS payload for " + name)
        for key, original in expected.items():
            require(member(args.seven_zip, archive, key) == original, "different packaged bytes for " + key)
        print(json.dumps({"package": name, "size": size, "sha256": sha, "verifiedMembers": sorted(expected)}),
              flush=True)


if __name__ == "__main__":
    main()
