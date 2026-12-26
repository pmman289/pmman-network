"""Opt-in integration tests. Every container is local, synthetic and disconnected."""

import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

OPS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(OPS))
import pmman_backup as cli
import pmman_postgres as pg
import pmman_snapshot as files


@unittest.skipUnless(os.getenv("PMMAN_RUN_OPS_DOCKER") == "1", "requires a local Docker daemon")
class Rehearsal(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.project = "pmman-rebuild-ops-" + secrets.token_hex(7)
        temporary = tempfile.TemporaryDirectory(prefix=cls.project + "-")
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name).resolve()
        cls.data = cls.root / "data"
        cls.data.mkdir()
        for tree in files.TREES:
            folder = cls.data / tree
            folder.mkdir(mode=0o700)
            (folder / "nested").mkdir(mode=0o750)
            payload = folder / "nested" / "sample.bin"
            payload.write_bytes(secrets.token_bytes(4097))
            payload.chmod(0o750 if tree == "node-resources" else 0o600)
            if os.geteuid() == 0:
                os.chown(payload, 1000, 1000)
        cls.secret = secrets.token_urlsafe(32)
        compose = cls.root / "docker-compose.yml"
        mounts = "".join(f"      - ./data/{name}:/var/lib/pmman/{name}\n" for name in files.TREES)
        compose.write_text("""services:
  postgres:
    image: postgres:16-alpine
    network_mode: none
    environment:
      POSTGRES_USER: pmman_test_user
      POSTGRES_DB: pmman_backup_test
      POSTGRES_PASSWORD: ${OPS_TEST_SECRET:?}
  master:
    image: postgres:16-alpine
    entrypoint: ["sleep"]
    command: ["120"]
    network_mode: none
    volumes:
""" + mounts)
        cls.compose_cmd = ["compose", "--project-name", cls.project, "--file", str(compose)]
        if pg.docker("ps", "-aq", "--filter", f"label=com.docker.compose.project={cls.project}"):
            raise RuntimeError("unexpected test project collision")
        cls.addClassCleanup(cls.remove_project)
        cls.compose("up", "-d", "--pull", "never", "postgres")
        cls.compose("create", "--pull", "never", "master")
        deployment = pg.discover(cls.root, cls.project)
        cls.master, cls.pg_id = deployment.master, deployment.postgres
        if deployment.data_root != cls.data:
            raise RuntimeError("container mounts differ from synthetic data root")
        deadline = time.monotonic() + 60
        while True:
            try:
                if pg.sql(cls.pg_id, "SELECT 1;") == ["1"]:
                    break
            except files.BackupError:
                if time.monotonic() > deadline:
                    raise
            time.sleep(0.25)
        schema = ["CREATE TABLE schema_migrations(version BIGINT PRIMARY KEY, applied_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP);"]
        for migration in sorted((OPS.parents[1] / "server/src/migrations").glob("*.sql")):
            schema.append(migration.read_text())
            version = int(migration.name.split("_", 1)[0])
            schema.append(f"INSERT INTO schema_migrations(version) VALUES ({version});")
        schema.extend([
            "INSERT INTO pmman_documents(document_key, payload) VALUES ('sample', '{}');",
            "INSERT INTO pmman_audit_events(event_type) VALUES ('test.loaded');",
            "INSERT INTO address_pools VALUES ('pool', 'test', 'synthetic');",
            "INSERT INTO address_pool_segments VALUES ('pool', '192.0.2.0/24');",
        ])
        pg.sql(cls.pg_id, "\n".join(schema))
        cls.initial = pg.inventory(cls.pg_id)

    @classmethod
    def compose(cls, *args):
        return pg.docker(*cls.compose_cmd, *args, env={**os.environ, "OPS_TEST_SECRET": cls.secret},
                         message="isolated Compose fixture failed")

    @classmethod
    def remove_project(cls):
        cls.compose("down", "--volumes", "--timeout", "2")
        if pg.docker("ps", "-aq", "--filter", f"label=com.docker.compose.project={cls.project}"):
            raise RuntimeError("fixture containers remained after cleanup")

    def run_cli(self, *args, succeeds=True):
        result = subprocess.run([sys.executable, "-B", str(OPS / "pmman_backup.py"), *map(str, args)],
                                capture_output=True, timeout=120)
        self.assertNotIn(self.secret.encode(), result.stdout + result.stderr)
        if succeeds:
            self.assertEqual(result.returncode, 0, result.stderr.decode())
            return json.loads(result.stdout)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(result.stdout)
        return result.stderr.decode()

    def test_backup_verify_and_restore_real_schema(self):
        result = self.run_cli("backup", "--root", self.root, "--project", self.project)
        folder = Path(result["backup"])
        self.assertEqual(result["tables"], len(self.initial["rows"]))
        self.assertEqual(result["files"], 4)
        self.assertGreaterEqual(result["schema_version"], 6)
        self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
        self.assertEqual((folder / "postgres.dump").stat().st_mode & 0o777, 0o600)
        options = ["--backup", folder, "--expected-sha256", result["manifest_sha256"]]
        self.assertEqual(self.run_cli("verify", *options), result)
        dest = self.root / "ops-recovery" / "practice"
        restored = self.run_cli("rehearse", *options, "--destination", dest)
        self.assertEqual(files.mirror(self.data), files.mirror(Path(restored["data"]), archive=True))
        self.assertEqual(pg.inventory(self.pg_id), self.initial)
        self.assertEqual(set(p.name for p in dest.iterdir()), {"data"})
        self.assertIn("already exists", self.run_cli("rehearse", *options, "--destination", dest, succeeds=False))
        self.assertNotIn(self.secret.encode(), (folder / "manifest.json").read_bytes())
        with (folder / "postgres.dump").open("ab") as stream:
            stream.write(b"broken")
        bad = dest.parent / "broken"
        self.assertIn("checksum", self.run_cli("rehearse", *options, "--destination", bad, succeeds=False))
        self.assertFalse(bad.exists())

    def test_active_and_foreign_master_refused(self):
        self.compose("start", "master")
        try:
            msg = self.run_cli("backup", "--root", self.root, "--project", self.project, succeeds=False)
            self.assertIn("master must be", msg)
            self.assertEqual(pg.docker("inspect", "--format", "{{.State.Status}}", self.master).strip(), b"running")
        finally:
            self.compose("stop", "--timeout", "1", "master")
        other = self.root / "foreign"
        other.mkdir()
        (other / "docker-compose.yml").touch()
        msg = self.run_cli("backup", "--root", other, "--project", self.project, succeeds=False)
        self.assertIn("does not belong", msg)
        self.assertFalse((other / "release.lock").exists())

    def test_export_guard_blocks_writes_and_competing_sessions(self):
        with pg.guarded_snapshot(self.pg_id):
            with self.assertRaises(files.BackupError):
                pg.sql(self.pg_id, "SET lock_timeout='200ms'; UPDATE pmman_documents SET revision=revision+1;")
            with self.assertRaises(files.BackupError):
                with pg.guarded_snapshot(self.pg_id):
                    self.fail("concurrent backup acquired lock")
        self.assertEqual(pg.sql(self.pg_id, "SELECT revision FROM pmman_documents;"), ["1"])
        with cli.release_lock(self.root):
            with self.assertRaisesRegex(files.BackupError, "another backup"):
                cli.backup(self.root, self.project)

    def test_interrupted_copy_is_never_published(self):
        area = self.root / "ops-backups"
        earlier = set(area.iterdir()) if area.exists() else set()
        original = pg.dump

        def simulate_concurrent_write(*args):
            original(*args)
            (self.data / "diagnostics" / "changed").write_bytes(b"not stable")

        with mock.patch.object(pg, "dump", simulate_concurrent_write):
            with self.assertRaisesRegex(files.BackupError, "data tree changed"):
                cli.backup(self.root, self.project)
        self.assertEqual(set(area.iterdir()), earlier)
        (self.data / "diagnostics" / "changed").unlink()

    def test_restart_between_checks_invalidates_capture(self):
        original = pg.dump

        def simulate_restart(*args):
            original(*args)
            self.compose("start", "master")
            self.compose("stop", "--timeout", "1", "master")

        with mock.patch.object(pg, "dump", simulate_restart):
            with self.assertRaisesRegex(files.BackupError, "Compose state changed"):
                cli.backup(self.root, self.project)

    def test_restore_checks_rows_and_constraints_then_removes_storage(self):
        snapshot = cli.backup(self.root, self.project)
        folder = Path(snapshot["backup"])
        inventory = pg.inventory
        owned = []
        volumes = []

        def inspect_restore(cid):
            self.assertNotEqual(cid, self.pg_id)
            owned.append(cid)
            mounts = json.loads(pg.docker("inspect", "--format", "{{json .Mounts}}", cid))
            volumes.extend(m["Name"] for m in mounts if m["Type"] == "volume")
            self.assertEqual(pg.sql(cid, "SELECT payload FROM pmman_documents WHERE document_key='sample';"), ["{}"])
            self.assertEqual(pg.sql(cid, "SELECT segment FROM address_pool_segments;"), ["192.0.2.0/24"])
            with self.assertRaises(files.BackupError):
                pg.sql(cid, "INSERT INTO address_pool_segments VALUES ('missing','192.0.2.0/25');")
            return inventory(cid)

        with mock.patch.object(pg, "inventory", inspect_restore):
            pg.exercise("postgres:16-alpine", folder / "postgres.dump", self.initial)
        self.assertEqual(len(owned), 1)
        self.assertGreaterEqual(len(volumes), 1)
        self.assertFalse(pg.docker("ps", "-aq", "--filter", "id=" + owned[0]))
        for volume in volumes:
            self.assertFalse(pg.docker("volume", "ls", "-q", "--filter", "name=^" + volume + "$"))

    def test_failed_restore_removes_its_container_and_anonymous_volume(self):
        owned = []
        volumes = []
        docker = pg.docker

        def record(*args, **kwargs):
            result = docker(*args, **kwargs)
            if args[0] == "create":
                cid = result.decode().strip()
                owned.append(cid)
                mounts = json.loads(docker("inspect", "--format", "{{json .Mounts}}", cid))
                volumes.extend(m["Name"] for m in mounts if m["Type"] == "volume")
            return result

        path = self.root / "truncated.dump"
        with files.create_private(path) as stream:
            stream.write(b"PGDMP")
        with mock.patch.object(pg, "docker", record):
            with self.assertRaisesRegex(files.BackupError, "restore failed"):
                pg.exercise("postgres:16-alpine", path, self.initial)
        self.assertEqual(len(owned), 1)
        self.assertGreaterEqual(len(volumes), 1)
        self.assertFalse(pg.docker("ps", "-aq", "--filter", "id=" + owned[0]))
        for volume in volumes:
            self.assertFalse(pg.docker("volume", "ls", "-q", "--filter", "name=^" + volume + "$"))
        self.assertEqual(pg.inventory(self.pg_id), self.initial)
