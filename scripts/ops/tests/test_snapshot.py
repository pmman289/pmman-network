import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import unittest
from unittest import mock

OPS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(OPS))
import pmman_backup as cli
import pmman_postgres as pg
import pmman_snapshot as files


class FilesystemTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="pmman-rebuild-ops-files-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        (self.root / "docker-compose.yml").touch()
        self.source = self.root / "data"
        self.source.mkdir()
        for name in files.TREES:
            tree = self.source / name
            tree.mkdir()
            (tree / "empty").mkdir()
        self.payload = self.source / "node-resources" / "agent"
        self.payload.write_bytes(secrets.token_bytes(4096))
        self.payload.chmod(0o751)
        self.folder = self.root / "ops-backups" / "synthetic"
        self.folder.mkdir(parents=True, mode=0o700)
        before = files.mirror(self.source, self.folder / "data")
        with files.create_private(self.folder / "postgres.dump") as out:
            out.write(b"PGDMP" + secrets.token_bytes(512))
        manifest = {
            "format": files.MAGIC, "files": before,
            "dump": files.dump_info(self.folder / "postgres.dump"),
            "postgres": {"major": 16, "versions": [1], "rows": {"pmman_documents": 1}},
        }
        self.digest = files.save_manifest(self.folder, manifest)

    def test_full_copy_retains_permissions_names_and_empty_directories(self):
        manifest, digest = files.verify(self.folder)
        self.assertEqual(self.digest, digest)
        self.assertEqual(manifest["files"], files.mirror(self.source))
        self.assertEqual(manifest["files"]["node-resources/agent"]["mode"], 0o751)
        self.assertIn("geosite/empty", manifest["files"])
        self.assertNotIn("postgres.dump", manifest["files"])

    def test_digest_anchors_manifest(self):
        with self.assertRaisesRegex(files.BackupError, "external"):
            files.verify(self.folder, "0" * 64)
        manifest = self.folder / "manifest.json"
        manifest.write_text(json.dumps({"format": files.MAGIC}))
        with self.assertRaisesRegex(files.BackupError, "manifest checksum"):
            files.verify(self.folder)

    def test_damaged_file_blocks_restore_before_starting_postgres(self):
        agent = self.folder / "data/node-resources/agent"
        agent.write_bytes(secrets.token_bytes(4096))
        destination = self.root / "ops-recovery" / "attempt"
        with mock.patch.object(pg, "exercise") as exercise:
            with self.assertRaisesRegex(files.BackupError, "metadata mismatch"):
                cli.rehearse(self.folder, destination, "postgres:16-alpine", self.digest)
            exercise.assert_not_called()
        self.assertFalse(destination.exists())
        self.assertEqual(list(destination.parent.iterdir()), [])

    def test_permissions_and_additional_data_checked(self):
        agent = self.folder / "data/node-resources/agent"
        agent.chmod(0o740)
        with self.assertRaisesRegex(files.BackupError, "metadata mismatch"):
            files.verify(self.folder)
        agent.chmod(0o751)
        (self.folder / "data/geosite/extra").touch()
        with self.assertRaisesRegex(files.BackupError, "metadata mismatch"):
            files.verify(self.folder)

    def test_old_destination_and_external_directory_are_never_used(self):
        existing = self.root / "ops-recovery" / "existing"
        existing.mkdir(parents=True)
        for path in (existing, self.root / "elsewhere", existing / "nested", Path("relative")):
            with self.assertRaises(files.BackupError):
                cli.rehearse(self.folder, path, "postgres:16-alpine", self.digest)
        self.assertFalse(list(existing.iterdir()))

    def test_rejects_symlinks_hardlinks_and_fifos(self):
        path = self.source / "geosite" / "invalid"
        for create in (lambda: path.symlink_to(self.payload), lambda: os.link(self.payload, path),
                       lambda: os.mkfifo(path)):
            create()
            with self.assertRaisesRegex(files.BackupError, "links"):
                files.mirror(self.source)
            path.unlink()
        path.symlink_to(self.source / "diagnostics", target_is_directory=True)
        with self.assertRaisesRegex(files.BackupError, "links"):
            files.mirror(self.source)

    def test_control_files_outside_the_data_trees_never_enter_backup(self):
        (self.source / ".env").touch()
        self.assertEqual(files.mirror(self.source), files.verify(self.folder)[0]["files"])
        (self.source / "client-releases" / "client-release.key").touch()
        with self.assertRaisesRegex(files.BackupError, "credentials"):
            files.mirror(self.source)

    def test_detects_file_mutation_during_hashing(self):
        original = files.digest_stream

        def change(stream, output):
            result = original(stream, output)
            with self.payload.open("ab") as file:
                file.write(b"changed")
            return result

        with mock.patch.object(files, "digest_stream", change):
            with self.assertRaisesRegex(files.BackupError, "changed"):
                files.mirror(self.source)

    def test_public_snapshot_root_and_incomplete_backup_are_refused(self):
        self.folder.chmod(0o755)
        with self.assertRaisesRegex(files.BackupError, "private"):
            files.verify(self.folder)
        self.folder.chmod(0o700)
        (self.folder / "postgres.dump").unlink()
        with self.assertRaisesRegex(files.BackupError, "incomplete"):
            files.verify(self.folder)

    def test_nonproject_names_and_untrusted_images_are_refused_locally(self):
        with mock.patch.object(pg, "docker") as docker:
            for project in ("production", "other", "pmman-network/../other"):
                with self.assertRaises(files.BackupError):
                    cli.backup(self.root, project)
            for image in ("other/postgres:16-alpine", "postgres:latest", "--name=example"):
                with self.assertRaises(files.BackupError):
                    with pg.empty_database(image):
                        self.fail("unapproved image")
            docker.assert_not_called()
