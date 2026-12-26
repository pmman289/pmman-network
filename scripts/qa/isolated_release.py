#!/usr/bin/env python3
"""Verify two Windows updates through a disposable, locally built WSL master.

Run as root via ssh wsl from the repository after pnpm --dir admin build.
Supply --baseline and --candidate paths to actual Pmman-Network-<version>-
x64-update.exe files, optionally --initial-installer for a same-version
SystemWebView package. Use --node /path/to/node if needed (Node >= 22.13).
Requires the cached musl toolchain, Cargo dependencies and postgres:16-alpine.
Neither Windows package is executed. All test data is disposable.
"""
from __future__ import annotations

import argparse
import base64
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from isolated_linux import check, launch, login, request, run, wait_for


TARGET = "x86_64-unknown-linux-musl"
DOCKER = ["docker", "--host", "unix:///var/run/docker.sock"]
PACKAGE = re.compile(r"Pmman-Network-(\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?)-x64-update\.exe")
ADMIN = "/v1/admin/client-releases/beta"
REPO = Path(__file__).resolve().parents[2]


def copy_package(path, dest):
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 64 << 20:
        raise ValueError("expected a regular Windows package up to 64 MiB")
    with path.open("rb") as source, dest.open("xb") as output:
        before = os.fstat(source.fileno())
        shutil.copyfileobj(source, output)
        after = path.stat()
        if (not os.path.samestat(before, after) or before.st_mtime_ns != after.st_mtime_ns
                or before.st_size != output.tell() or not 0 < output.tell() <= 64 << 20):
            raise ValueError("package changed while staging")


def stage(root, inputs, initial=None):
    # Explicit allowlist. In particular, do not copy config/, artifacts/, an
    # existing server binary, cached target files or checkout credentials.
    for relative in ("server/src", "protocol/src", "server/admin-dist"):
        source = REPO / relative
        if source.resolve() != source or any(p.is_symlink() for p in source.rglob("*")):
            raise RuntimeError(f"unexpected symlink in {relative}")
        shutil.copytree(source, root / relative)
    for relative in (
        "server/Cargo.toml", "server/Cargo.lock", "server/build.rs",
        "protocol/Cargo.toml", "protocol/Cargo.lock", "config/bird/pmman_network.conf",
        "scripts/client-release.mjs", "admin/src/utils/releasePackage.mjs", "scripts/qa/isolated_linux.py",
        "scripts/qa/isolated_release.py", "scripts/qa/isolated_release.mjs",
    ):
        source = REPO / relative
        if source.resolve() != source:
            raise RuntimeError(f"unexpected symlink at {relative}")
        destination = root / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
    (root / "artifacts").mkdir()
    versions = []
    for path in inputs:
        match = PACKAGE.fullmatch(path.name)
        if not match:
            raise ValueError("expected a regular Pmman-Network-<version>-x64-update.exe up to 64 MiB")
        version = match[1]
        if version in versions:
            raise ValueError("expected two distinct versions, oldest first")
        versions.append(version)
        copy_package(path, root / "artifacts" / path.name)
    if initial is not None:
        if initial.name != f"Pmman Network_{versions[1]}_no-webview2_x64-setup.exe":
            raise ValueError("expected a matching system-WebView first installer")
        copy_package(initial, root / "artifacts" / "initial.exe")
    return versions


def build(node):
    version = run(node, "--version").decode().strip()
    if tuple(map(int, version.removeprefix("v").split(".")[:2])) < (22, 13):
        raise RuntimeError("supply --node /path/to/Linux/node >= 22.13")
    print("Node", version, flush=True)
    # Only the public half reaches the build workspace. The private seed is
    # returned over a pipe, never placed in a file, argv, or Cargo environment.
    pair = json.loads(run(node, "-e", """
        const { privateKey } = require('node:crypto').generateKeyPairSync('ed25519');
        const { x, d } = privateKey.export({ format: 'jwk' });
        process.stdout.write(JSON.stringify([x, d].map(v =>
            Buffer.from(v, 'base64url').toString('base64'))));
    """))
    Path("config/client-update-public-key.txt").write_text(pair[0] + "\n", encoding="ascii")
    print("Building isolated static master with a one-time public key", flush=True)
    subprocess.run(
        ["cargo", "build", "--quiet", "--release", "--frozen", "--jobs", "2", "--manifest-path",
         "server/Cargo.toml", "--target", TARGET, "--bin", "pmman-control-plane"],
        check=True, timeout=1200,
    )
    master = REPO / "server" / "target" / TARGET / "release/pmman-control-plane"
    check(b"INTERP" not in run("readelf", "-lW", master)
          and b"NEEDED" not in run("readelf", "-dW", master), "static musl master")
    return master, pair[1]


def inside(args):
    namespace = os.stat("/proc/self/ns/net").st_ino
    if (os.getpid() != 1 or args.host_net is None or namespace == args.host_net
            or namespace != args.isolated_net or [n for _, n in socket.if_nameindex()] != ["lo"]
            or not re.fullmatch(r"/root/pmman-release-qa-[\w-]+", str(REPO))
            or Path.cwd() != REPO or REPO.stat().st_mode & 0o077):
        raise RuntimeError("refusing to run outside the isolated PostgreSQL namespace and private tree")
    database_password = os.environ.pop("POSTGRES_PASSWORD")
    master, seed = build(args.node)
    password = secrets.token_hex(24)
    env = {
        "PATH": "/usr/bin:/bin", "HOME": str(REPO),
        "PMMAN_DATABASE_URL": f"postgres://postgres:{database_password}@127.0.0.1:5432/pmman_release_qa",
        "PMMAN_ADMIN_PASSWORD": password, "PMMAN_MASTER_LISTEN": "127.0.0.1:18787",
        "PMMAN_CLIENT_RELEASE_PRIVATE_KEY": seed,
    }
    for kind in ("CLIENT_RELEASE", "NODE_RESOURCE", "GEOSITE", "DIAGNOSTIC"):
        directory = REPO / "artifacts" / kind
        directory.mkdir()
        env[f"PMMAN_{kind}_DIR"] = str(directory)
    # A bad key must be rejected before a fresh master mutates the database.
    bad = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
    probe = subprocess.run([master], env={**env, "PMMAN_CLIENT_RELEASE_PRIVATE_KEY": bad},
                           stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    check(probe.returncode != 0 and b"does not match the embedded" in probe.stderr
          and all(v.encode() not in probe.stderr + probe.stdout for v in (seed, bad, password, database_password)),
          "unmatched signer refused at startup without logging credentials")
    with launch(master, env=env):
        wait_for(lambda: request("/healthz") == b"ok", "master startup", 45)
        request(ADMIN, expected=401)
        token = login("admin", password)
        request(ADMIN, token=token, expected=403)
        request("/v1/auth/password", {"current_password": password, "new_password": secrets.token_hex(24)},
                token, expected=204)
        check(request(ADMIN, token=token) == [], "anonymous and first-login gates, empty beta channel")
        user_password = secrets.token_hex(24)
        request("/v1/admin/users", {"username": "qa-reader", "password": user_password}, token)
        reader = login("qa-reader", user_password)
        request("/v1/auth/password", {"current_password": user_password, "new_password": secrets.token_hex(24)},
                reader, expected=204)
        request(ADMIN, token=reader, expected=403)
        request(ADMIN, token=reader, method="POST", expected=403)
        request(ADMIN + "/" + args.baseline, token=reader, method="DELETE", expected=403)
        request("/v1/auth/logout", token=reader, method="POST", expected=204)
        check(True, "ordinary account cannot list, publish or delete releases")
        subprocess.run(
            [args.node, "scripts/qa/isolated_release.mjs", str(namespace), args.baseline, args.candidate],
            env={"HOME": str(REPO), "PATH": "/usr/bin:/bin"},
            input=token.encode(), check=True, timeout=150,
        )
        request("/v1/auth/logout", token=token, method="POST", expected=204)
        request(ADMIN, token=token, expected=401)
        check(True, "logged-out test session rejected")


def isolated(root, node, versions):
    # Drop ambient Docker contexts, proxy settings, credentials and deployment
    # configuration before creating the disposable, disconnected database.
    env = {"HOME": "/root", "LANG": "C.UTF-8", "TMPDIR": str(root),
           "PATH": "/root/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"}
    os.environ.clear()
    os.environ.update(env)
    env["POSTGRES_PASSWORD"] = secrets.token_hex(32)
    name = "pmman-release-qa-" + secrets.token_hex(10)
    container = subprocess.check_output(
        [*DOCKER, "create", "--pull=never", "--name", name, "--network", "none",
         "--tmpfs", "/var/lib/postgresql/data:size=256m", "-e", "POSTGRES_PASSWORD",
         "-e", "POSTGRES_DB=pmman_release_qa", "postgres:16-alpine", "-c", "shared_buffers=24MB"],
        env=env, text=True, timeout=30,
    ).strip()
    if not re.fullmatch(r"[0-9a-f]{64}", container):
        raise RuntimeError("invalid temporary PostgreSQL container ID")
    try:
        run(*DOCKER, "start", container, timeout=30)
        wait_for(lambda: subprocess.run(
            [*DOCKER, "exec", container, "pg_isready", "-h", "127.0.0.1", "-U", "postgres", "-d",
             "pmman_release_qa"], capture_output=True, timeout=5,
        ).returncode == 0, "temporary PostgreSQL startup", 45)
        pid = int(run(*DOCKER, "inspect", "-f", "{{.State.Pid}}", container))
        host = os.stat("/proc/self/ns/net").st_ino
        namespace = os.stat(f"/proc/{pid}/ns/net").st_ino
        if namespace == host:
            raise RuntimeError("PostgreSQL shares the host network")
        subprocess.run(
            ["nsenter", "-t", str(pid), "-n", "--", "unshare", "--pid", "--fork",
             "--kill-child=SIGKILL", "--mount-proc", "--", sys.executable, "-B",
             "scripts/qa/isolated_release.py", "--host-net", str(host), "--isolated-net", str(namespace),
             "--node", node, "--baseline", versions[0], "--candidate", versions[1]],
            env=env, cwd=root, check=True, timeout=1500,
        )
        # The public endpoints read the filesystem. Check PostgreSQL separately
        # after the master exits, so an orphaned or absent document cannot hide.
        pointer = root / "artifacts/CLIENT_RELEASE/beta/manifest.json"
        records = run(*DOCKER, "exec", container, "psql", "-XAt", "-U", "postgres",
                      "-d", "pmman_release_qa", "-c",
                      "SELECT json_object_agg(document_key,payload::json) FROM pmman_documents "
                      "WHERE document_key LIKE 'client_release:%'")
        check(json.loads(records) == {"client_release:beta:" + versions[0]: json.loads(pointer.read_bytes())},
              "PostgreSQL contains just the restored signed baseline")
    finally:
        run(*DOCKER, "rm", "-f", "-v", container, timeout=30)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--initial-installer", type=Path)
    parser.add_argument("--node", default="node")
    parser.add_argument("--host-net", type=int, help=argparse.SUPPRESS)
    parser.add_argument("--isolated-net", type=int, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if sys.platform != "linux" or "microsoft" not in os.uname().release.lower() or os.geteuid():
        parser.error("requires local WSL root")
    os.umask(0o077)
    if args.isolated_net is not None:
        inside(args)
        return
    node = shutil.which(args.node)
    if not node:
        parser.error("supply --node /path/to/Linux/node (22.13 or newer)")
    node = Path(node).resolve()
    with node.open("rb") as executable:
        if executable.read(4) != b"\x7fELF":
            parser.error("requires a Linux Node binary")

    def interrupted(_signum, _frame):
        raise InterruptedError("release test interrupted")

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGHUP, interrupted)
    with tempfile.TemporaryDirectory(prefix="pmman-release-qa-", dir="/root") as scratch:
        root = Path(scratch)
        versions = stage(root, [Path(args.baseline), Path(args.candidate)], args.initial_installer)
        isolated(root, node, versions)


if __name__ == "__main__":
    main()
