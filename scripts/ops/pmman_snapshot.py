"""Filesystem half of a Pmman snapshot. No extraction of user-supplied paths."""

import hashlib
import json
import os
import re
import stat
from contextlib import contextmanager, nullcontext
from pathlib import Path

TREES = ("node-resources", "client-releases", "geosite", "diagnostics")
MAGIC = "pmman-network-backup/v1"
DIGEST = re.compile(r"[0-9a-f]{64}")
MAX_MANIFEST = 32 * 1024 * 1024
CHUNK = 1024 * 1024
READ = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC
FORBIDDEN = {".env", "master.env", "credentials.json", "client-release.key"}


class BackupError(RuntimeError):
    """Only operator-facing, non-sensitive messages belong in this exception."""


def require(condition, message="snapshot verification failed"):
    if not condition:
        raise BackupError(message)


def directory(path):
    path = Path(path)
    require(path.is_absolute() and path.resolve(strict=True) == path and path.is_dir(),
            "expected an absolute directory without links or traversal")
    return path


def private_directory(path, create=False):
    if create:
        path.mkdir(mode=0o700, exist_ok=True)
    path = directory(path)
    info = path.stat()
    require(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700,
            "snapshot directory must be private and owned by the operator (0700)")
    return path


def sync_dir(path):
    fd = os.open(path, READ | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


@contextmanager
def create_private(path):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as output:
        yield output
        output.flush()
        os.fsync(output.fileno())


@contextmanager
def private_file(path):
    with os.fdopen(os.open(path, READ), "rb") as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and
                info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o600,
                "invalid snapshot metadata or dump permissions")
        yield stream


def digest_stream(stream, output=None):
    h = hashlib.sha256()
    size = 0
    for block in iter(lambda: stream.read(CHUNK), b""):
        h.update(block)
        size += len(block)
        if output:
            output.write(block)
    return {"bytes": size, "sha256": h.hexdigest()}


def dump_info(path, target=None):
    with private_file(path) as src:
        require(src.read(5) == b"PGDMP", "not a PostgreSQL custom archive")
        src.seek(0)
        with create_private(target) if target else nullcontext() as dst:
            return digest_stream(src, dst)


def fingerprint(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid,
            info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_nlink)


def mirror(source, target=None, *, archive=False):
    """Walk file descriptors, never following links. Copy and hash in the same pass.

    The destination is always new. Backup metadata never controls a filename,
    uid or mode during restore. The archive tree itself is checked and copied.
    """
    records = {}
    if target:
        target.mkdir(mode=0o700)

    def visit(parent, name, relative, depth):
        require(depth <= 64, "unexpectedly deep data tree")
        require(name not in FORBIDDEN and not name.endswith((".pem", ".key")),
                "possible credentials inside data tree; move them out before backup")
        before = os.stat(name, dir_fd=parent, follow_symlinks=False)
        is_dir = stat.S_ISDIR(before.st_mode)
        require(is_dir or (stat.S_ISREG(before.st_mode) and before.st_nlink == 1),
                "links and special files are not supported")
        mode = stat.S_IMODE(before.st_mode)
        require(mode <= 0o777, "special permission bits are not supported")
        fd = os.open(name, READ | (os.O_DIRECTORY if is_dir else 0), dir_fd=parent)
        try:
            require(fingerprint(before) == fingerprint(os.fstat(fd)), "file changed on open")
            record = {
                "type": "directory" if is_dir else "file", "mode": mode,
                "uid": before.st_uid, "gid": before.st_gid, "mtime_ns": before.st_mtime_ns,
            }
            records[relative] = record
            dest = target / relative if target else None
            if is_dir:
                if dest:
                    dest.mkdir(mode=0o700)
                for child in sorted(os.listdir(fd)):
                    visit(fd, child, f"{relative}/{child}", depth + 1)
            else:
                with os.fdopen(fd, "rb", closefd=False) as stream:
                    with create_private(dest) if dest else nullcontext() as out:
                        record.update(digest_stream(stream, out))
                require(record["bytes"] == before.st_size, "file length changed during copy")
            if dest:
                # Apply directory metadata last so creating children cannot change it.
                dest_fd = os.open(dest, READ | (os.O_DIRECTORY if is_dir else 0))
                try:
                    current = os.fstat(dest_fd)
                    if (current.st_uid, current.st_gid) != (before.st_uid, before.st_gid):
                        os.fchown(dest_fd, before.st_uid, before.st_gid)
                    os.fchmod(dest_fd, mode)
                    os.utime(dest_fd, ns=(before.st_atime_ns, before.st_mtime_ns))
                    os.fsync(dest_fd)
                finally:
                    os.close(dest_fd)
            require(fingerprint(before) == fingerprint(os.fstat(fd)), "data changed during copy")
        finally:
            os.close(fd)

    parent = os.open(directory(source), READ | os.O_DIRECTORY)
    try:
        if archive:
            require(set(os.listdir(parent)) == set(TREES), "unexpected data directory")
        for tree in TREES:
            require(stat.S_ISDIR(os.stat(tree, dir_fd=parent, follow_symlinks=False).st_mode),
                    "missing project data directory or unexpected link")
            visit(parent, tree, tree, 0)
    finally:
        os.close(parent)
    if target:
        sync_dir(target)
    return records


def save_manifest(folder, manifest):
    data = (json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n").encode()
    require(len(data) <= MAX_MANIFEST, "file manifest exceeds the supported size")
    with create_private(folder / "manifest.json") as output:
        output.write(data)
    digest = hashlib.sha256(data).hexdigest()
    with create_private(folder / "manifest.sha256") as output:
        output.write((digest + "\n").encode("ascii"))
    sync_dir(folder)
    return digest


def verify(folder, expected=None, *, staging=None):
    """Verify every byte; stage only in a newly allocated private directory."""
    folder = private_directory(folder)
    require(set(os.listdir(folder)) == {"manifest.json", "manifest.sha256", "postgres.dump", "data"},
            "incomplete or unexpected snapshot contents")
    with private_file(folder / "manifest.json") as stream:
        raw = stream.read(MAX_MANIFEST + 1)
    require(len(raw) <= MAX_MANIFEST, "oversized snapshot manifest")
    digest = hashlib.sha256(raw).hexdigest()
    with private_file(folder / "manifest.sha256") as stream:
        require(stream.read(66) == (digest + "\n").encode(), "manifest checksum mismatch")
    require(expected is None or (DIGEST.fullmatch(expected) and expected == digest),
            "external manifest checksum mismatch")
    manifest = json.loads(raw)
    require(isinstance(manifest, dict) and manifest.get("format") == MAGIC, "unknown snapshot format")
    db = manifest.get("postgres")
    require(isinstance(db, dict) and db.get("major") == 16 and
            isinstance(db.get("rows"), dict) and "pmman_documents" in db["rows"] and
            all(type(count) is int and count >= 0 for count in db["rows"].values()) and
            isinstance(db.get("versions"), list) and db["versions"] and
            all(type(v) is int and v == index for index, v in enumerate(db["versions"], 1)),
            "invalid PostgreSQL inventory")
    require(dump_info(folder / "postgres.dump", staging / "postgres.dump" if staging else None)
            == manifest.get("dump"), "database dump checksum mismatch")
    private_directory(folder / "data")
    files = mirror(folder / "data", staging / "data" if staging else None, archive=True)
    require(files == manifest.get("files"), "file contents or metadata mismatch")
    return manifest, digest
