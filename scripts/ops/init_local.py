#!/usr/bin/env python3
"""Create a fresh, loopback-only PMMan Compose project on local Linux.

Use an independently authenticated server release and the matching checkout.
The release manifest detects corruption but does not authenticate its author.
No upgrade, restart, automatic rollback or removal of existing resources.
"""

import argparse
import hashlib
import http.client
import importlib.util
import json
import os
from contextlib import closing
from datetime import datetime
from pathlib import Path
import re
import shutil
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile

sys.dont_write_bytecode = True
REPO = Path(__file__).resolve().parents[2]
HELPERS = REPO / "scripts/txgz"
SOCKET = "unix:///var/run/docker.sock"
POSTGRES = "postgres:16-alpine"
TREES = ("node-resources", "client-releases", "geosite", "diagnostics")
SHA256 = re.compile(r"sha256:[0-9a-f]{64}")
MIB = 1024 * 1024


class InitError(RuntimeError):
    """Only fixed messages are safe to print. Never echo a subprocess stream."""


def require(condition, message):
    if not condition:
        raise InitError(message)


def checkout_module(name):
    # The input release is data only. Never put its directory on sys.path.
    location = HELPERS / (name + ".py")
    require(location.resolve(strict=True) == location, "unsafe checkout helper path")
    spec = importlib.util.spec_from_file_location(name, location)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_root(root):
    require(root.is_absolute() and ".." not in root.parts and root.parent != root
            and not re.search(r"[:$\\\x00-\x1f]", str(root)), "expected a safe absolute project path")
    require(not os.path.lexists(root), "project root already exists, refusing to overwrite")
    require(root.parent.is_dir() and root.parent.resolve(strict=True) == root.parent,
            "project parent must exist and contain no symlinks")
    for parent in root.parents:
        info = parent.stat()
        require(info.st_uid in (0, os.geteuid()) and
                (not info.st_mode & 0o022 or info.st_mode & stat.S_ISVTX),
                "use a trusted project parent directory")
    require(REPO not in root.parents or REPO / "artifacts" in root.parents,
            "keep deployment credentials outside the checkout or under artifacts/")
    require(Path("/opt/pmman-network-dev") not in (root, *root.parents),
            "refusing the production deployment tree")


def check_ports(master, postgres):
    require(master != postgres, "master and PostgreSQL ports must differ")
    for port in (master, postgres):
        require(re.fullmatch("[1-9][0-9]{0,4}", port) and int(port) <= 65535,
                "expected a TCP port from 1 to 65535")


def unique_keys(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate key in release metadata")
    return obj


def stage_file(source, destination, limit):
    # Snapshot only the known filenames. Later validation and Docker use the
    # same private bytes even if the original package is modified concurrently.
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and 0 < info.st_size <= limit,
                "expected a regular release file without links and within size limits")
        with destination.open("xb") as output:
            remaining = info.st_size
            while remaining:
                chunk = stream.read(min(remaining, MIB))
                require(chunk, "release file changed while copying")
                output.write(chunk)
                remaining -= len(chunk)
            require(not stream.read(1), "release file changed while copying")


def staged_release(source, stage, activation):
    source = source.absolute()
    require(source.resolve(strict=True) == source and source.is_dir(),
            "release must be an ordinary directory without symlinks")
    stage_file(source / "release.json", stage / "release.json", MIB)
    manifest = json.loads((stage / "release.json").read_text(encoding="utf-8"), object_pairs_hook=unique_keys)
    version = manifest["releaseVersion"]
    require(type(manifest["schemaVersion"]) is int and activation.valid_release_version(version),
            "invalid release schema or version")
    built = manifest["builtAt"]
    require(re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?(?:Z|[+-]\d\d:\d\d)", built),
            "invalid release timestamp")
    # .NET emits seven fractional digits. Python 3.10 accepts three or six.
    datetime.fromisoformat(re.sub(r"\.\d+", "", built).replace("Z", "+00:00"))
    payloads = [manifest[part] for part in ("master", "node", "migrator", "masterImage", "nodeResource")]
    for entry in (*payloads, *manifest["helpers"]):
        require(type(entry["size"]) is int and re.fullmatch("[a-fA-F0-9]{64}", entry["sha256"]),
                "invalid release payload metadata")
    if "pmmandnsSha256" in manifest["node"]:
        require(re.fullmatch("[a-fA-F0-9]{64}", manifest["node"]["pmmandnsSha256"]),
                "invalid node DNS resource checksum")
    trusted = {name: HELPERS / name for name in ("activate-server-release.py", "provision.py", "probe.py")}
    trusted["docker-compose.yml"] = REPO / "docker-compose.yml"
    for name, path in trusted.items():
        stage_file(source / name, stage / name, MIB)
        require(path.resolve(strict=True) == path and path.read_bytes() == (stage / name).read_bytes(),
                "release helpers and Compose template must match the checkout")
    for name in ("pmman-control-plane", "pmman-node", "pmman-migrate", f"pmman-node-{version}"):
        stage_file(source / name, stage / name, 256 * MIB)
    image = stage / f"pmman-master-{version}.tar"
    stage_file(source / image.name, image, 1024 * MIB)
    try:
        activation.validate_release(stage, version)
    except activation.ActivationError:
        raise InitError("release manifest, payload checksum or image tag mismatch") from None
    return manifest, image, image_ids(image, version)


def image_ids(image, version):
    """Check every source of names used by Docker's native and OCI loaders."""
    tag = "pmman-network/master:" + version
    with tarfile.open(image, "r:") as archive:
        names = set()
        for item in archive:
            require(item.name not in names and (item.isfile() or item.isdir())
                    and not item.name.startswith("/") and ".." not in item.name.split("/")
                    and str(Path(item.name)) == item.name, "unsafe or duplicate image archive entry")
            names.add(item.name)

        def metadata(name):
            member = archive.getmember(name)
            require(member.isfile() and member.size <= MIB, "invalid image metadata")
            with archive.extractfile(member) as stream:
                return stream.read()

        def document(name):
            return json.loads(metadata(name), object_pairs_hook=unique_keys)

        def oci_document(digest):
            require(SHA256.fullmatch(digest), "invalid OCI digest")
            blob = metadata("blobs/sha256/" + digest[7:])
            require(hashlib.sha256(blob).hexdigest() == digest[7:], "OCI image digest mismatch")
            return json.loads(blob, object_pairs_hook=unique_keys)

        rows = document("manifest.json")
        require(len(rows) == 1 and rows[0]["RepoTags"] == [tag], "expected one master image and tag")
        layers = rows[0]["Layers"]
        require(layers and all(archive.getmember(name).isfile() for name in layers), "missing master image layer")
        config = metadata(rows[0]["Config"])
        identity = json.loads(config, object_pairs_hook=unique_keys)
        require(identity["architecture"] == "amd64" and identity["os"] == "linux"
                and identity["config"]["User"] == "1000:1000"
                and identity["config"]["Entrypoint"] == ["/usr/local/bin/pmman-control-plane"],
                "unexpected master image platform, user or entrypoint")
        config_id = "sha256:" + hashlib.sha256(config).hexdigest()
        ids = {config_id}
        if "repositories" in names:
            repositories = document("repositories")
            require(list(repositories) == ["pmman-network/master"]
                    and list(repositories["pmman-network/master"]) == [version],
                    "unexpected legacy image tag")
        if "index.json" in names:
            descriptors = document("index.json")["manifests"]
            require(len(descriptors) == 1, "expected a single OCI descriptor")
            entry = descriptors[0]
            labels = entry["annotations"]
            require(labels["io.containerd.image.name"] in (tag, "docker.io/" + tag)
                    and labels["org.opencontainers.image.ref.name"] == version,
                    "unexpected OCI image tag")
            descriptor = oci_document(entry["digest"])
            if "manifests" in descriptor:
                # BuildKit can include independent attestation manifests.
                candidates = [item for item in descriptor["manifests"]
                              if item.get("platform", {}).get("architecture") == "amd64"
                              and item["platform"].get("os") == "linux"]
                require(len(candidates) == 1, "ambiguous Linux amd64 master image")
                descriptor = oci_document(candidates[0]["digest"])
            require(descriptor["config"]["digest"] == config_id and
                    ["blobs/" + layer["digest"].replace(":", "/") for layer in descriptor["layers"]] == layers,
                    "OCI and native image metadata disagree")
            # Docker with containerd uses the descriptor ID. The classic
            # image store identifies the same image by its config hash.
            ids.add(entry["digest"])
        return ids


def configure(root, project, stage, manifest, master, postgres):
    provision = checkout_module("provision")
    version = manifest["releaseVersion"]
    data = root / "data"
    root.mkdir(mode=0o700)  # Atomic refusal, including a concurrent initializer.
    require(stat.S_IMODE(root.stat().st_mode) == 0o700, "filesystem must support private Linux permissions")
    data.mkdir(mode=0o700)
    _, env = provision.configure(root, REPO, {
        "PMMAN_MASTER_IMAGE": "pmman-network/master:" + version,
        "PMMAN_MASTER_PORT": master,
        "PMMAN_POSTGRES_PORT": postgres,
        "PMMAN_POSTGRES_VOLUME_NAME": project + "-postgres-data",
        "PMMAN_COMPOSE_NETWORK_NAME": project + "-control",
        "PMMAN_DATA_ROOT": str(data),
        "PMMAN_PUBLIC_DOMAIN": "127.0.0.1:" + master,
    })
    require((root / "docker-compose.yml").read_text(encoding="utf-8") ==
            (stage / "docker-compose.yml").read_text(encoding="utf-8"), "Compose template changed during setup")
    provision.atomic_write(env, f"COMPOSE_PROJECT_NAME={project}\n" + env.read_text(encoding="utf-8"))
    address = "http://127.0.0.1:" + master
    local = {"profile": "local", "master": address, "backend": address, "nodes": []}
    provision.atomic_write(root / "deployment.json", json.dumps(local, indent=2) + "\n")
    provision.atomic_write(root / "server-release.json", json.dumps(manifest, indent=2) + "\n")
    for path in (env, root / "credentials.json"):
        require(stat.S_IMODE(path.stat().st_mode) == 0o600, "private credential permissions are required")
    for name in TREES:
        info = (data / name).stat()
        require((info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)) == (1000, 1000, 0o700),
                "service directories must be private and owned by UID/GID 1000")
    resource = manifest["nodeResource"]
    folder = data / "node-resources"
    binary = folder / resource["fileName"]
    index = folder / "manifest.json"
    shutil.copyfile(stage / binary.name, binary)
    binary.chmod(0o700)
    metadata = {"version": version, "fileName": binary.name, "sha256": resource["sha256"].lower(),
                "size": resource["size"], "publishedAt": manifest["builtAt"]}
    provision.atomic_write(index, json.dumps(metadata, indent=2) + "\n")
    if os.geteuid() == 0:
        for path in (binary, index):
            os.chown(path, 1000, 1000)
    return {"root": str(root), "project": project, "version": version, "master": address,
            "credentials": str(root / "credentials.json"), "started": False}


class Docker:
    def __init__(self, home, root, project):
        self.home = home
        self.root = root
        self.project = project

    def run(self, *args, timeout=30):
        # A fresh HOME also isolates CLI plugins, contexts and registry auth.
        env = {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": str(self.home),
               "DOCKER_CONFIG": str(self.home / ".docker")}
        result = subprocess.run(["docker", "--host", SOCKET, *args], cwd=self.home, env=env,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                text=True, timeout=timeout, check=False)
        require(result.returncode == 0, "local Docker operation failed: " + " ".join(args[:2]))
        return result.stdout.strip()

    def compose(self, *args, timeout=30):
        return self.run("compose", "--project-name", self.project,
                        "--env-file", str(self.root / ".env"), "-f", str(self.root / "docker-compose.yml"),
                        *args, timeout=timeout)

    def check_free(self, master, postgres):
        for port in (master, postgres):
            try:
                with socket.socket() as listener:
                    listener.bind(("127.0.0.1", int(port)))
            except OSError:
                raise InitError(f"loopback port {port} is unavailable") from None
        names = {
            "container": f"^/{self.project}[-_](master|postgres)[-_]1$",
            "volume": f"^{self.project}-postgres-data$",
            "network": f"^{self.project}-control$",
        }
        for kind, name in names.items():
            flags = ["--all"] if kind == "container" else []
            for match in ("name=" + name, "label=com.docker.compose.project=" + self.project):
                require(not self.run(kind, "ls", "--quiet", *flags, "--filter", match),
                        f"existing Docker {kind} conflicts with this project")

    def image_id(self, tag):
        # A failed inspect must never be mistaken for an absent image.
        ident = self.run("image", "ls", "--no-trunc", "--quiet", tag)
        require(not ident or SHA256.fullmatch(ident), "ambiguous Docker image identity")
        return ident

    def ensure_images(self, version, image, ids):
        import fcntl

        require(self.image_id(POSTGRES), "preload the official postgres:16-alpine image locally")
        tag = "pmman-network/master:" + version
        # Serialize check/load with other invocations from this checkout.
        with Path(__file__).open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            ident = self.image_id(tag)
            if not ident:
                self.run("image", "load", "--input", str(image), timeout=900)
                ident = self.image_id(tag)
            require(ident in ids, "master image tag conflicts with the verified release")

    def start(self, version, ids, master, postgres):
        self.compose("config", "--quiet")
        self.check_free(master, postgres)
        require(self.image_id("pmman-network/master:" + version) in ids, "master image changed before startup")
        self.compose("up", "-d", "--pull", "never", "--no-build", "--no-recreate",
                     "--wait", "--wait-timeout", "120", "postgres", "master", timeout=180)
        for service, internal, external in (("postgres", "5432", postgres), ("master", "8787", master)):
            require(self.compose("port", service, internal) == "127.0.0.1:" + external,
                    "unexpected Compose loopback binding")
        require(fetch(master, "/healthz").strip() == b"ok", "master health check failed")
        identity = json.loads(fetch(master, "/v1/version"))
        require(identity.get("product") == "pmman-network-server" and identity.get("version") == version,
                "running master differs from release")


def fetch(port, path):
    # No proxy discovery, automatic redirects or credentials.
    with closing(http.client.HTTPConnection("127.0.0.1", int(port), timeout=5)) as conn:
        conn.request("GET", path)
        response = conn.getresponse()
        require(response.status == 200, "master readiness endpoint failed")
        return response.read(4096)


def initialize(args):
    require(sys.platform == "linux" and os.uname().machine == "x86_64", "requires Linux x86_64")
    root = args.root
    master, postgres = args.master_port, args.postgres_port
    check_root(root)
    require(args.release.absolute() not in root.parents, "keep the project outside the release directory")
    check_ports(master, postgres)
    project = "pmman-network-local-" + hashlib.sha256(os.fsencode(root)).hexdigest()[:12]
    activation = checkout_module("activate-server-release")
    with tempfile.TemporaryDirectory(prefix=".pmman-init-", dir=root.parent) as scratch:
        home = Path(scratch)
        require(stat.S_IMODE(home.stat().st_mode) == 0o700, "use a private Linux filesystem")
        stage = home / "release"
        stage.mkdir(mode=0o700)
        manifest, image, ids = staged_release(args.release, stage, activation)
        require(os.geteuid() == 0 or (os.geteuid(), os.getegid()) == (1000, 1000),
                "run as root or UID/GID 1000 to prepare the service mounts")
        if not args.configure_only:
            docker = Docker(home, root, project)
            docker.run("compose", "version")
            docker.check_free(master, postgres)
            docker.ensure_images(manifest["releaseVersion"], image, ids)
        result = configure(root, project, stage, manifest, master, postgres)
        if not args.configure_only:
            docker.start(result["version"], ids, master, postgres)
            result["started"] = True
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--root", required=True, type=Path, help="new absolute project path")
    parser.add_argument("--release", required=True, type=Path, help="extracted, trusted release directory")
    parser.add_argument("--master-port", default="18787")
    parser.add_argument("--postgres-port", default="55444")
    parser.add_argument("--configure-only", action="store_true", help="prepare files without invoking Docker")
    args = parser.parse_args()
    os.umask(0o077)
    try:
        print(json.dumps(initialize(args)))
        return 0
    except InitError as error:
        print(f"Local initialization failed: {error}", file=sys.stderr)
    except Exception:
        # Even Python parser errors can contain secrets from the input.
        print("Local initialization failed. Check the release, permissions and local Docker status.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
