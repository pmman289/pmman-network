"""Initialize fresh Linux projects, with optional real local Compose acceptance."""

from contextlib import closing
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

OPS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(OPS))
import init_local as init


def cli(root, release, *args):
    return subprocess.run([sys.executable, "-B", str(OPS / "init_local.py"),
                           "--root", str(root), "--release", str(release), *args],
                          capture_output=True, timeout=240)


def entry(path):
    return {"fileName": path.name, "size": path.stat().st_size,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def image_fixture(path, version, *, alternate_tag=False, alternate_config=False):
    # Tiny metadata-only test archive. Never load this into Docker.
    tag = "pmman-network/master:" + version
    with tarfile.open(path, "w") as archive:
        def include(name, obj):
            data = json.dumps(obj).encode()
            digest = hashlib.sha256(data).hexdigest()
            info = tarfile.TarInfo(name or ("blobs/sha256/" + digest))
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
            return "sha256:" + digest

        config = include(None, {"architecture": "amd64", "os": "linux",
                               "config": {"User": "1000:1000", "Entrypoint": ["/usr/local/bin/pmman-control-plane"]}})
        layer = include(None, {"object": "fixture"})
        descriptor = include(None, {"schemaVersion": 2, "config": {"digest": layer if alternate_config else config},
                                    "layers": [{"digest": layer}]})
        include("index.json", {"schemaVersion": 2, "manifests": [{"digest": descriptor, "annotations": {
            "io.containerd.image.name": "docker.io/" + ("foreign:latest" if alternate_tag else tag),
            "org.opencontainers.image.ref.name": version,
        }}]})
        include("manifest.json", [{"Config": "blobs/sha256/" + config[7:], "RepoTags": [tag],
                                  "Layers": ["blobs/sha256/" + layer[7:]]}])
    return config, descriptor


@unittest.skipUnless(sys.platform == "linux" and os.uname().machine == "x86_64", "Linux only")
class LocalSetup(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="pmman-test-config-")
        self.addCleanup(temporary.cleanup)
        self.home = Path(temporary.name)
        self.root = self.home / "fresh"
        self.release = self.home / "release"
        self.release.mkdir()
        self.version = "1.2.3-rc.4"
        self.image = self.release / f"pmman-master-{self.version}.tar"
        self.ids = image_fixture(self.image, self.version)
        self.manifest = {
            "schemaVersion": 1, "product": "pmman-network-server", "releaseVersion": self.version,
            "builtAt": "2026-12-26T10:12:13.1234567+00:00", "target": "x86_64-unknown-linux-musl",
            "masterImage": entry(self.image), "helpers": [],
        }
        for key, name in (("master", "pmman-control-plane"), ("node", "pmman-node"),
                          ("nodeResource", "pmman-node-" + self.version), ("migrator", "pmman-migrate")):
            path = self.release / name
            path.write_bytes(b"synthetic payload")
            self.manifest[key] = entry(path)
        for name in ("activate-server-release.py", "probe.py", "provision.py", "docker-compose.yml"):
            source = init.REPO if name.endswith(".yml") else init.HELPERS
            path = self.release / name
            path.write_bytes((source / name).read_bytes())
            self.manifest["helpers"].append(entry(path))
        self.manifest_path = self.release / "release.json"
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.project = "pmman-network-local-" + hashlib.sha256(os.fsencode(self.root)).hexdigest()[:12]
        self.docker = init.Docker(self.home, self.root, self.project)

    def rejected(self, *args):
        result = cli(self.root, self.release, "--configure-only", *args)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn(b"UID/GID 1000", result.stderr, "unexpectedly passed input validation")
        self.assertFalse(result.stdout)
        self.assertFalse(self.root.exists())
        self.assertFalse(list(self.home.glob(".pmman-init-*")))

    def test_private_configuration_requires_mount_ownership_and_ignores_ambient_secrets(self):
        foreign = secrets.token_hex(32)
        ambient = {"DOCKER_CONTEXT": "foreign", "COMPOSE_PROJECT_NAME": "foreign",
                   "PMMAN_ADMIN_PASSWORD": foreign, "PMMAN_POSTGRES_PASSWORD": foreign,
                   "PMMAN_CLIENT_RELEASE_KEY_FILE": str(self.home / "unavailable"),
                   "PMMAN_DATA_ROOT": str(self.home / "foreign"), "PATH": str(self.home)}
        with mock.patch.dict(os.environ, ambient):
            result = cli(self.root, self.release, "--configure-only")
        if os.geteuid() != 0 and (os.geteuid(), os.getegid()) != (1000, 1000):
            # Unprivileged CI accounts cannot chown files. A silent fallback
            # would leave the real master unable to write the service mounts.
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"UID/GID 1000", result.stderr)
            self.assertFalse(result.stdout)
            self.assertFalse(self.root.exists())
            return
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        summary = json.loads(result.stdout)
        self.assertFalse(summary["started"])
        self.assertEqual(summary["project"], self.project)
        self.assertEqual(summary["master"], "http://127.0.0.1:18787")
        paths = [self.root / ".env", self.root / "credentials.json"]
        private = [p.read_bytes() for p in paths]
        self.assertTrue(all(stat.S_IMODE(p.stat().st_mode) == 0o600 for p in paths))
        self.assertFalse(any(foreign.encode() in content for content in private))
        settings = init.checkout_module("provision").parse_env(paths[0])
        self.assertEqual(settings["COMPOSE_PROJECT_NAME"], self.project)
        self.assertEqual(settings["PMMAN_POSTGRES_VOLUME_NAME"], self.project + "-postgres-data")
        self.assertEqual(settings["PMMAN_COMPOSE_NETWORK_NAME"], self.project + "-control")
        self.assertEqual(settings["PMMAN_POSTGRES_PORT"], "55444")
        self.assertEqual(settings["PMMAN_CLIENT_RELEASE_KEY_FILE"], "/dev/null")
        self.assertFalse((self.root / "client-release.key").exists())
        self.assertFalse((self.home / "foreign").exists())
        credentials = json.loads(private[1])
        self.assertEqual(credentials["admin_user"], "admin")
        admin, postgres = settings["PMMAN_ADMIN_PASSWORD"], settings["PMMAN_POSTGRES_PASSWORD"]
        self.assertTrue(admin == credentials["admin_password"] and len(admin) >= 32 and admin != postgres)
        self.assertFalse(any(s.encode() in result.stdout + result.stderr for s in (admin, postgres, foreign)))
        data = self.root / "data"
        for tree in init.TREES:
            info = (data / tree).stat()
            self.assertEqual((info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)), (1000, 1000, 0o700))
        resources = data / "node-resources"
        index = json.loads((resources / "manifest.json").read_bytes())
        self.assertEqual(index, {**self.manifest["nodeResource"], "version": self.version,
                                 "publishedAt": self.manifest["builtAt"]})
        self.assertEqual(entry(resources / index["fileName"]), self.manifest["nodeResource"])
        self.assertNotEqual(cli(self.root, self.release, "--configure-only").returncode, 0)
        self.assertTrue([p.read_bytes() for p in paths] == private)

    def test_bad_paths_ports_and_links(self):
        for port in ("0", "65536", "001", "-1", "1e2", "55444"):
            with self.subTest(port=port):
                self.rejected("--master-port", port)
        link = self.home / "alias"
        link.symlink_to(self.home)
        for root in (Path("relative"), link / "test", self.home / ".." / "test", self.home / "bad:mount"):
            with self.subTest(root=root), self.assertRaises(init.InitError):
                init.check_root(root)
        self.root.symlink_to(self.home / "absent")
        self.rejected()
        self.assertTrue(self.root.is_symlink())

    def test_malformed_manifest_and_payload(self):
        original = self.manifest_path.read_text()
        for key, value in (("schemaVersion", True), ("product", "foreign"), ("target", "other"),
                           ("releaseVersion", "../invalid"), ("builtAt", "2026-02-31T00:00:00Z")):
            with self.subTest(key=key):
                self.manifest_path.write_text(json.dumps({**self.manifest, key: value}))
                self.rejected()
        self.manifest_path.write_text('{"schemaVersion":1,' + original[1:])
        self.rejected()
        self.manifest_path.write_text(original)
        node = self.release / "pmman-node"
        node.write_bytes(b"changed")
        self.rejected()
        node.unlink()
        node.symlink_to(self.release / self.manifest["nodeResource"]["fileName"])
        self.rejected()

    def test_invalid_versions_rejected_before_using_payload_paths(self):
        activation = init.checkout_module("activate-server-release")
        for version in ("01.2.3", "1.2.3-rc.01", "1.2.3+local", "1.2.3-" + "9" * 95,
                        "1.2.18446744073709551616", "1.2.3-rc..4", "a" * 64, None):
            with self.subTest(version=version), tempfile.TemporaryDirectory(dir=self.home) as scratch:
                self.manifest_path.write_text(json.dumps({**self.manifest, "releaseVersion": version}))
                with self.assertRaisesRegex(init.InitError, "schema or version"):
                    init.staged_release(self.release, Path(scratch), activation)
                self.assertEqual([p.name for p in Path(scratch).iterdir()], ["release.json"])

    def test_self_consistent_foreign_helper_is_never_executed(self):
        marker = self.home / "executed"
        path = self.release / "provision.py"
        path.write_text(f"open({str(marker)!r},'w').close()\n")
        self.manifest["helpers"][2] = entry(path)
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.rejected()
        self.assertFalse(marker.exists())

    def test_oci_cannot_override_native_tag_or_config(self):
        self.assertEqual(init.image_ids(self.image, self.version), set(self.ids))
        for change in ("alternate_tag", "alternate_config"):
            with self.subTest(change=change):
                image_fixture(self.image, self.version, **{change: True})
                self.manifest["masterImage"] = entry(self.image)
                self.manifest_path.write_text(json.dumps(self.manifest))
                self.rejected()

    def test_docker_environment_isolated_and_output_redacted(self):
        secret = secrets.token_hex(32)
        with mock.patch.dict(os.environ, {"DOCKER_CONTEXT": secret, "COMPOSE_FILE": secret, "HOME": secret}), \
                mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 1, secret, secret)) as run:
            with self.assertRaises(init.InitError) as failure:
                self.docker.compose("config", "--quiet")
        self.assertFalse(secret in str(failure.exception))
        self.assertEqual(run.call_args.args[0][:3], ["docker", "--host", "unix:///var/run/docker.sock"])
        self.assertEqual(set(run.call_args.kwargs["env"]), {"PATH", "HOME", "DOCKER_CONFIG"})
        self.assertFalse(secret in repr(run.call_args))

    def test_image_reuse_load_and_tag_conflict(self):
        for ident in self.ids:
            with mock.patch.object(self.docker, "run", side_effect=[ident, ident]) as run:
                self.docker.ensure_images(self.version, self.image, self.ids)
                self.assertEqual(run.call_count, 2)
        other = "sha256:" + "f" * 64
        with mock.patch.object(self.docker, "run", side_effect=[other, other]) as run:
            with self.assertRaisesRegex(init.InitError, "conflict"):
                self.docker.ensure_images(self.version, self.image, self.ids)
            self.assertEqual(run.call_count, 2)
        with mock.patch.object(self.docker, "run", side_effect=[other, "", "", self.ids[1]]) as run:
            self.docker.ensure_images(self.version, self.image, self.ids)
            self.assertEqual(run.call_args_list[2].args[:2], ("image", "load"))

    def test_busy_ports_and_existing_resources_refused(self):
        with socket.socket() as busy, self.assertRaisesRegex(init.InitError, "port"):
            busy.bind(("127.0.0.1", 0))
            self.docker.check_free(str(busy.getsockname()[1]), "55444")
        for pos in range(6):
            with mock.patch("socket.socket"), mock.patch.object(self.docker, "run", side_effect=[""] * pos + ["id"]):
                with self.assertRaisesRegex(init.InitError, "conflict"):
                    self.docker.check_free("18787", "55444")


def request(port, path, payload=None, token=None, status=200):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=10)) as connection:
        body = None if payload is None else json.dumps(payload)
        connection.request("GET" if body is None else "POST", path, body, headers)
        response = connection.getresponse()
        if response.status != status:
            raise AssertionError(f"unexpected HTTP status for {path}: {response.status}")
        return response.read()


@unittest.skipUnless(os.getenv("PMMAN_RUN_OPS_DOCKER") == "1" and os.getenv("PMMAN_TEST_LOCAL_RELEASE"),
                     "requires a trusted extracted PMMAN_TEST_LOCAL_RELEASE and both images preloaded")
class LiveProject(unittest.TestCase):
    def test_fresh_project_and_first_login(self):
        release = Path(os.environ["PMMAN_TEST_LOCAL_RELEASE"]).absolute()
        manifest = json.loads((release / "release.json").read_bytes())
        version = manifest["releaseVersion"]
        image = release / manifest["masterImage"]["fileName"]
        tag = "pmman-network/master:" + version
        with tempfile.TemporaryDirectory(prefix="pmman-test-init-") as temporary:
            home = Path(temporary)
            root = home / "fresh"
            project = "pmman-network-local-" + hashlib.sha256(os.fsencode(root)).hexdigest()[:12]
            docker = init.Docker(home, root, project)
            ids = docker.image_id(tag), docker.image_id(init.POSTGRES)
            self.assertIn(ids[0], init.image_ids(image, version))
            self.assertTrue(ids[1])
            with socket.socket() as app, socket.socket() as pg:
                app.bind(("127.0.0.1", 0))
                pg.bind(("127.0.0.1", 0))
                master, postgres = str(app.getsockname()[1]), str(pg.getsockname()[1])
            docker.check_free(master, postgres)
            try:
                result = cli(root, release, "--master-port", master, "--postgres-port", postgres)
                self.assertEqual(result.returncode, 0, result.stderr.decode())
                summary = json.loads(result.stdout)
                self.assertEqual((summary["project"], summary["started"]), (project, True))
                # Verify automatic name selection from .env, without a CLI override.
                services = docker.run("compose", "--env-file", str(root / ".env"),
                                      "-f", str(root / "docker-compose.yml"), "ps", "--services",
                                      "--status", "running")
                self.assertEqual(set(services.splitlines()), {"master", "postgres"})
                self.assertEqual(docker.compose("port", "master", "8787"), "127.0.0.1:" + master)
                self.assertEqual(docker.compose("port", "postgres", "5432"), "127.0.0.1:" + postgres)
                self.assertEqual(request(master, "/livez").strip(), b"ok")
                self.assertEqual(json.loads(request(master, "/v1/version"))["version"], version)
                self.assertIn(b"<html", request(master, "/admin/"))
                private = json.loads((root / "credentials.json").read_bytes())
                password = private["admin_password"]
                self.assertFalse(password.encode() in result.stdout + result.stderr)
                login = request(master, "/v1/auth/login", {"username": "admin", "password": password})
                token = json.loads(login)["token"]
                request(master, "/v1/admin/users", token=token, status=403)
                replacement = secrets.token_hex(24)
                request(master, "/v1/auth/password", {"current_password": password,
                        "new_password": replacement}, token=token, status=204)
                self.assertEqual(len(json.loads(request(master, "/v1/admin/users", token=token))), 1)
                node = json.loads(request(master, "/v1/admin/node-release", token=token))
                self.assertEqual((node["version"], node["sha256"]), (version, manifest["nodeResource"]["sha256"]))
                request(master, "/v1/auth/logout", {}, token=token, status=204)
                request(master, "/v1/admin/users", token=token, status=401)
                login = request(master, "/v1/auth/login", {"username": "admin", "password": replacement})
                request(master, "/v1/auth/logout", {}, token=json.loads(login)["token"], status=204)
                self.assertNotEqual(cli(root, release).returncode, 0)
                self.assertEqual(request(master, "/healthz").strip(), b"ok")
                self.check_backup(docker)
            finally:
                self.cleanup_project(docker)
            self.assertEqual((docker.image_id(tag), docker.image_id(init.POSTGRES)), ids)
            docker.check_free(master, postgres)

    def check_backup(self, docker):
        def backup(*args):
            result = subprocess.run([sys.executable, "-B", str(OPS / "pmman_backup.py"), *args],
                                    env={"HOME": str(docker.home), "PATH": "/usr/local/bin:/usr/bin:/bin"},
                                    cwd=docker.home, capture_output=True, timeout=120)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
            return json.loads(result.stdout)

        cid = docker.compose("ps", "--quiet", "master")
        labels = json.loads(docker.run("container", "inspect", "--format", "{{json .Config.Labels}}", cid))
        self.assertEqual(labels["com.docker.compose.project.working_dir"], str(docker.root))
        self.assertEqual(labels["com.docker.compose.service"], "master")
        docker.run("container", "stop", "--time", "15", cid)
        snapshot = backup("backup", "--root", str(docker.root), "--project", docker.project)
        self.assertEqual(snapshot["files"], 2)
        self.assertGreater(snapshot["schema_version"], 0)
        integrity = ["--backup", snapshot["backup"], "--expected-sha256", snapshot["manifest_sha256"]]
        self.assertEqual(backup("verify", *integrity), snapshot)
        destination = docker.root / "ops-recovery" / "drill"
        restored = backup("rehearse", *integrity, "--destination", str(destination))
        self.assertEqual(restored["data"], str(destination / "data"))

    def cleanup_project(self, docker):
        # Verify every object first. No use of "down" or prune against any
        # project discovered from the caller's Compose environment.
        owned = "label=com.docker.compose.project=" + docker.project
        containers = docker.run("container", "ls", "-aq", "--no-trunc", "--filter", owned).split()
        for cid in containers:
            labels = json.loads(docker.run("container", "inspect", "--format", "{{json .Config.Labels}}", cid))
            self.assertEqual(labels["com.docker.compose.project.working_dir"], str(docker.root))
            self.assertIn(labels["com.docker.compose.service"], ("master", "postgres"))
        networks = docker.run("network", "ls", "--format", "{{.Name}}", "--filter", owned).split()
        volumes = docker.run("volume", "ls", "-q", "--filter", owned).split()
        self.assertTrue(set(networks) <= {docker.project + "-control"})
        self.assertTrue(set(volumes) <= {docker.project + "-postgres-data"})
        for cid in containers:
            docker.run("container", "rm", "-f", cid)
        for name in networks:
            docker.run("network", "rm", name)
        for name in volumes:
            docker.run("volume", "rm", name)
