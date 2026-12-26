#!/usr/bin/env python3
"""Project-scoped, offline PostgreSQL + filesystem snapshots and restore drills."""

import argparse
import fcntl
import json
import os
import secrets
import stat
import sys
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory

import pmman_postgres as pg
from pmman_snapshot import (
    MAGIC, BackupError, directory, dump_info, mirror, private_directory,
    require, save_manifest, sync_dir, verify,
)


@contextmanager
def release_lock(root):
    # Use exactly the same advisory lock as activate-server-release.py.
    flags = os.O_CREAT | os.O_RDWR | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC
    lock = os.open(root / "release.lock", flags, 0o600)
    try:
        info = os.fstat(lock)
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "invalid project release lock")
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise BackupError("another backup or release is running") from None
        yield
    finally:
        os.close(lock)


def backup(root, project):
    root = directory(root)
    require(pg.PROJECT.fullmatch(project), "invalid project")
    # Verify the service labels before writing anything into a caller-supplied directory.
    services = pg.discover(root, project)
    with release_lock(root):
        require(pg.discover(root, project) == services, "project changed before backup")
        postgres, data_root = services.postgres, services.data_root
        area = private_directory(root / "ops-backups", create=True)
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        final = area / (stamp + "-" + secrets.token_hex(8))
        with TemporaryDirectory(prefix=".partial-", dir=area) as tmp:
            stage = Path(tmp)
            dump = stage / "postgres.dump"
            with pg.guarded_snapshot(postgres) as exported:
                inventory = pg.inventory(postgres)
                records = mirror(data_root, stage / "data")
                pg.dump(postgres, exported, dump)
                require(mirror(data_root) == records, "data tree changed during backup")
                require(pg.inventory(postgres) == inventory, "database changed during backup")
                require(pg.discover(root, project) == services, "Compose state changed during backup")
            manifest = {
                "format": MAGIC, "created_utc": stamp, "postgres": inventory,
                "dump": dump_info(dump), "files": records,
            }
            digest = save_manifest(stage, manifest)
            verify(stage, digest)
            require(not final.exists(), "snapshot name collision")
            stage.rename(final)
            sync_dir(area)
    return summary(final, manifest, digest)


def summary(folder, manifest, digest):
    return {
        "backup": str(folder), "manifest_sha256": digest,
        "files": sum(item["type"] == "file" for item in manifest["files"].values()),
        "tables": len(manifest["postgres"]["rows"]),
        "schema_version": manifest["postgres"]["versions"][-1],
    }


def rehearse(folder, destination, image, expected):
    folder = private_directory(folder)
    require(folder.parent.name == "ops-backups", "restore from a project ops-backups directory")
    root = pg.project_directory(folder.parent.parent)
    area = root / "ops-recovery"
    require(destination.parent == area and not destination.name.startswith("."),
            "destination must be a new direct child of this project's ops-recovery")
    require(not os.path.lexists(destination), "destination already exists")
    private_directory(area, create=True)
    with TemporaryDirectory(prefix=".partial-", dir=area) as tmp:
        stage = Path(tmp)
        manifest, digest = verify(folder, expected, staging=stage)
        copied = stage / "postgres.dump"
        require(dump_info(copied) == manifest["dump"], "staged PostgreSQL dump differs")
        require(mirror(stage / "data", archive=True) == manifest["files"], "staged files differ")
        pg.exercise(image, copied, manifest["postgres"])
        # Never overwrite even an empty directory created by another process.
        destination.mkdir(mode=0o700)
        try:
            (stage / "data").rename(destination / "data")
        except OSError:
            destination.rmdir()
            raise
        sync_dir(destination)
        sync_dir(area)
    return {**summary(folder, manifest, digest), "data": str(destination / "data"),
            "postgres_drill": "restored, verified and removed"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    capture = commands.add_parser("backup", help="capture a stopped Compose master and local PostgreSQL")
    capture.add_argument("--root", required=True, type=Path, help="absolute directory of docker-compose.yml")
    capture.add_argument("--project", default="pmman-network")
    for command in ("verify", "rehearse"):
        check = commands.add_parser(command)
        check.add_argument("--backup", required=True, type=Path, help="absolute snapshot directory")
        check.add_argument("--expected-sha256", help="externally recorded manifest digest")
        if command == "rehearse":
            check.add_argument("--destination", required=True, type=Path,
                               help="absolute path under PROJECT/ops-recovery, must not exist")
            check.add_argument("--image", default="postgres:16-alpine")
    args = parser.parse_args()
    os.umask(0o077)
    if args.action == "backup":
        result = backup(args.root, args.project)
    elif args.action == "verify":
        result = summary(args.backup, *verify(args.backup, args.expected_sha256))
    else:
        result = rehearse(args.backup, args.destination, args.image, args.expected_sha256)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except BackupError as error:
        print(f"Pmman backup refused: {error}", file=sys.stderr)
        sys.exit(1)
    except (OSError, ValueError, KeyError, TypeError, IndexError, RecursionError) as error:
        # Never print external command arguments, server errors, data or untrusted filenames.
        print(f"Pmman backup failed ({type(error).__name__}); check paths, permissions and archive integrity.",
              file=sys.stderr)
        sys.exit(1)
