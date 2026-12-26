"""Activate a validated release on the project master only.

The publisher stages a complete, versioned release in a private directory.
No compilation, reverse-proxy changes or node service commands occur here.
"""
import base64
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
import uuid
from typing import NamedTuple
from urllib.parse import quote


ROOT = Path('/opt/pmman-network-dev')
BIN_DIR = ROOT / 'bin'
BACKUP_ROOT = ROOT / 'release-backups'
COMPOSE_FILE = ROOT / 'docker-compose.yml'
COMPOSE_ENV = ROOT / '.env'
COMPOSE_PROJECT = 'pmman-network'
LEGACY_SERVICE = 'pmman-dev-master.service'
HELPERS = ('provision.py', 'probe.py', 'docker-compose.yml')


class ActivationError(RuntimeError):
    """Messages in this type are operator-safe and contain no process output."""


class CommandTimeout(ActivationError):
    """Process exit does not prove the requested Docker operation stopped."""


class CandidateStateUnknown(ActivationError):
    """A writer may still be live. Never run an automatic SQL restore."""


def fail(message):
    raise ActivationError(message)


def process_environment(extra=None):
    # Compose gives inherited variables precedence over --env-file. Do not
    # accidentally route this release to a CI/test database or unrelated stack.
    result = {k: v for k, v in os.environ.items()
              if not k.startswith(('PMMAN_', 'COMPOSE_', 'PGPASSWORD', 'PGSERVICE', 'PGHOST'))}
    result.update(extra or {})
    return result


def run(*args, check=True, extra_env=None, timeout=120, stdin=None, stdout=subprocess.PIPE):
    label = Path(args[0]).name
    try:
        result = subprocess.run(args, text=True, stdin=stdin, stdout=stdout, stderr=subprocess.PIPE,
                                env=process_environment(extra_env), timeout=timeout, check=False)
    except subprocess.TimeoutExpired:
        raise CommandTimeout(f'{label} exceeded the operation deadline') from None
    except OSError:
        fail(f'{label} failed to start')
    if check and result.returncode:
        # .env parsing errors, SQL error details and process arguments can
        # all contain credentials. Never forward those streams to the caller.
        fail(f'{label} failed (exit {result.returncode})')
    return result


def compose(*args, **kwargs):
    return run('docker', 'compose', '--project-name', COMPOSE_PROJECT,
               '--env-file', str(COMPOSE_ENV), '-f', str(COMPOSE_FILE), *args, **kwargs)


def postgres(program, user, database, *args, **kwargs):
    # Use the container's own password without interpolating it in host argv.
    options = ('-X', '-At', '-v', 'ON_ERROR_STOP=1') if program == 'psql' else ()
    return compose('exec', '-T', 'postgres', 'sh', '-ec',
                   'export PGPASSWORD="$POSTGRES_PASSWORD"; exec "$@"', 'pmman-pg',
                   program, *options, '-U', user, '-d', database, '-h', '127.0.0.1', '-p', '5432',
                   *args, **kwargs)


def safe_name(value):
    if not isinstance(value, str) or not re.fullmatch(r'[a-zA-Z0-9][a-zA-Z0-9_.-]{0,179}', value):
        fail('Invalid release file name')
    return value


def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def verify_payload(stage, entry, expected=None):
    name = safe_name(entry['fileName'])
    if expected is not None and name != expected:
        fail('Unexpected release payload name')
    path = stage / name
    if path.is_symlink() or not path.is_file():
        fail(f'Missing regular staged file {name}')
    if (path.stat().st_size != int(entry['size']) or int(entry['size']) <= 0
            or not secrets.compare_digest(digest(path), entry['sha256'].lower())):
        fail(f'Payload integrity mismatch for {name}')
    return path


def valid_release_version(value):
    """The master, node and Docker tag share SemVer without build metadata."""
    if not isinstance(value, str) or len(value) > 100:
        return False
    core, separator, prerelease = value.partition('-')
    numbers = core.split('.')
    if len(numbers) != 3 or any(not re.fullmatch(r'0|[1-9][0-9]*', n) or int(n) >= 2**64
                                for n in numbers):
        return False
    return not separator or all(re.fullmatch(r'[0-9A-Za-z-]+', part)
                                and not (len(part) > 1 and part[0] == '0' and part.isdigit())
                                for part in prerelease.split('.'))


def validate_release(stage, version):
    if not valid_release_version(version):
        fail('Invalid release version')
    manifest_path = stage / 'release.json'
    if manifest_path.is_symlink() or not manifest_path.is_file():
        fail('Missing staged release manifest')
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    if (manifest.get('product') != 'pmman-network-server' or manifest.get('schemaVersion') != 1
            or manifest.get('target') != 'x86_64-unknown-linux-musl'
            or manifest.get('releaseVersion') != version):
        fail('Release product, version, schema or platform mismatch')
    expected = {
        'master': 'pmman-control-plane', 'masterImage': f'pmman-master-{version}.tar',
        'migrator': 'pmman-migrate', 'node': 'pmman-node', 'nodeResource': f'pmman-node-{version}',
    }
    for key, filename in expected.items():
        verify_payload(stage, manifest[key], filename)
    if manifest['node']['sha256'].lower() != manifest['nodeResource']['sha256'].lower():
        fail('Node resource differs from the server release')
    names = [safe_name(item['fileName']) for item in manifest['helpers']]
    if sorted(names) != sorted((*HELPERS, 'activate-server-release.py')):
        fail('Release does not contain the exact deployment helper set')
    for item in manifest['helpers']:
        verify_payload(stage, item)
    # Do not let docker load replace another service's tag.
    with tarfile.open(stage / expected['masterImage'], 'r:*') as archive:
        entry = archive.getmember('manifest.json')
        if not entry.isfile() or entry.size > 1024 * 1024:
            fail('Invalid master image metadata')
        tags = {tag for row in json.load(archive.extractfile(entry)) for tag in row.get('RepoTags') or []}
        if tags != {f'pmman-network/master:{version}'}:
            fail('Master image tag differs from the requested release')
    return manifest


def write_atomic(path, content, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(prefix=f'.{path.name}.', dir=path.parent)
    try:
        with os.fdopen(descriptor, 'w', encoding='utf-8') as stream:
            os.fchmod(stream.fileno(), mode)
            stream.write(content)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
    finally:
        Path(temporary).unlink(missing_ok=True)


def copy_atomic(source, target, mode, owner=None):
    if source.is_symlink() or not source.is_file() or target.is_symlink():
        fail('Expected regular project file')
    target.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(prefix=f'.{target.name}.', dir=target.parent)
    try:
        with os.fdopen(descriptor, 'wb') as output, source.open('rb') as stream:
            shutil.copyfileobj(stream, output, 1024 * 1024)
            if owner is not None and os.geteuid() == 0:
                os.fchown(output.fileno(), *owner)
            os.fchmod(output.fileno(), mode)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, target)
    finally:
        Path(temporary).unlink(missing_ok=True)


def resource_root(settings):
    root = Path(settings.get('PMMAN_DATA_ROOT', str(ROOT)))
    if not root.is_absolute():
        root = ROOT / root
    if root.is_symlink() or root.resolve() == Path('/') or (root / 'node-resources').is_symlink():
        fail('Invalid data mount')
    return root.resolve() / 'node-resources'


def managed_files(resources, candidate):
    # Restore exactly the previously present files, including helper scripts.
    files = {
        'pmman-control-plane': BIN_DIR / 'pmman-control-plane',
        'pmman-migrate': BIN_DIR / 'pmman-migrate',
        'pmman-node': BIN_DIR / 'pmman-node',
        'node-manifest.json': resources / 'manifest.json',
        'candidate-resource': resources / safe_name(candidate),
        'server-release.json': ROOT / 'server-release.json',
        'deployment.json': ROOT / 'deployment.json',
        'credentials.json': ROOT / 'credentials.json',
        'client-release.key': ROOT / 'client-release.key',
        'docker-compose.yml': COMPOSE_FILE,
        '.env': COMPOSE_ENV,
    }
    for name in HELPERS:
        files['helper-' + name] = ROOT / 'scripts' / 'txgz' / name
    return files


def snapshot(previous, files):
    previous.mkdir(parents=True, mode=0o700, exist_ok=False)
    metadata = {}
    for name, source in files.items():
        if source.is_symlink():
            fail('Refusing to snapshot a deployment symlink')
        if source.exists():
            info = source.stat()
            metadata[name] = [info.st_mode & 0o777, info.st_uid, info.st_gid]
            copy_atomic(source, previous / name, 0o600)
    write_atomic(previous / 'files.json', json.dumps(metadata) + '\n', 0o600)
    # These are import-only inputs. Never restore them over a live source.
    for name in ('master.env', 'node-registry.json', 'user-registry.json',
                 'device-registry.json', 'network-settings.json'):
        source = ROOT / name
        if source.exists():
            copy_atomic(source, previous / name, 0o600)
    source = ROOT / 'port-forward.db'
    if source.exists():
        if source.is_symlink() or not source.is_file():
            fail('Legacy forwarding store must be a regular file')
        # A byte copy of the .db file can miss committed rows in the WAL.
        target = previous / 'port-forward.db'
        from contextlib import closing
        with closing(sqlite3.connect(source.as_uri() + '?mode=ro', uri=True)) as old, \
                closing(sqlite3.connect(target)) as backup:
            old.execute('PRAGMA query_only=ON')
            old.backup(backup)
            if backup.execute('PRAGMA quick_check').fetchall() != [('ok',)]:
                fail('Legacy SQLite snapshot failed validation')
        target.chmod(0o600)


def restore(previous, files):
    metadata = json.loads((previous / 'files.json').read_text(encoding='utf-8'))
    for name, destination in files.items():
        if name in metadata:
            mode, uid, gid = metadata[name]
            copy_atomic(previous / name, destination, mode, (uid, gid))
        else:
            destination.unlink(missing_ok=True)


def wait_for_postgres(user, database, timeout=45):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if postgres('pg_isready', user, database, check=False, timeout=10).returncode == 0:
            return
        time.sleep(1)
    fail('PostgreSQL did not become ready before migration')


def legacy_migration_completed(user, database):
    # A failed SQL query must never be interpreted as permission to replay an
    # old JSON/SQLite import over an existing PostgreSQL deployment.
    present = postgres('psql', user, database, '-c',
                       "SELECT to_regclass('public.pmman_audit_events') IS NOT NULL").stdout.strip()
    if present == 'f':
        return False
    if present != 't':
        fail('Unrecognized migration audit schema response')
    result = postgres('psql', user, database, '-c',
                      "SELECT EXISTS (SELECT 1 FROM public.pmman_audit_events "
                      "WHERE event_type='legacy-import.completed')").stdout.strip()
    if result not in ('t', 'f'):
        fail('Unrecognized migration audit response')
    return result == 't'


def public_tables(user, database):
    result = postgres('psql', user, database, '-c',
                      "SELECT COALESCE(json_agg(tablename ORDER BY tablename), '[]'::json) "
                      "FROM pg_tables WHERE schemaname='public'")
    tables = json.loads(result.stdout)
    if not isinstance(tables, list) or any(not isinstance(name, str) for name in tables):
        fail('Invalid PostgreSQL table inventory')
    return tables


def backup_postgres(previous, user, database):
    tables = public_tables(user, database)
    inventory = previous / 'postgres-tables.json'
    write_atomic(inventory, json.dumps(tables) + '\n', 0o600)
    dump = previous / 'postgres.sql'
    descriptor, temporary = tempfile.mkstemp(dir=previous, prefix='.postgres.sql.')
    try:
        with os.fdopen(descriptor, 'wb') as stream:
            postgres('pg_dump', user, database, '--clean', '--if-exists', '--no-owner',
                     '--no-privileges', stdout=stream, timeout=1800)
            stream.flush()
            os.fsync(stream.fileno())
        if not Path(temporary).stat().st_size:
            fail('PostgreSQL backup is empty')
        os.replace(temporary, dump)
        integrity = {path.name: digest(path) for path in (dump, inventory)}
        write_atomic(previous / 'postgres-sha256.json', json.dumps(integrity) + '\n', 0o600)
    finally:
        Path(temporary).unlink(missing_ok=True)


def restore_postgres(previous, user, database):
    dump = previous / 'postgres.sql'
    inventory = previous / 'postgres-tables.json'
    checksums = previous / 'postgres-sha256.json'
    for path in (dump, inventory, checksums):
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            fail('Required PostgreSQL backup is missing or invalid; no SQL was executed')
    integrity = json.loads(checksums.read_text(encoding='utf-8'))
    for path in (dump, inventory):
        if not secrets.compare_digest(integrity[path.name], digest(path)):
            fail('Backup integrity check failed; no SQL was executed')
    compose('stop', 'master')
    baseline = set(json.loads(inventory.read_text(encoding='utf-8')))
    added = set(public_tables(user, database)) - baseline
    args = ['--single-transaction']
    if added:
        names = ','.join('public."' + name.replace('"', '""') + '"' for name in sorted(added))
        args.extend(['-c', f'DROP TABLE {names} CASCADE'])
    # -c and -f share one transaction. If any statement in the dump fails,
    # PostgreSQL rolls back the removal of new tables as well as the restore.
    with dump.open('rb') as stream:
        postgres('psql', user, database, *args, '-f', '-', stdin=stream, timeout=1800,
                 stdout=subprocess.DEVNULL)
    if set(public_tables(user, database)) != baseline:
        fail('Database inventory differs from the pre-upgrade snapshot')


def database_identity(settings):
    user = settings.get('PMMAN_POSTGRES_USER', 'pmman')
    database = settings.get('PMMAN_POSTGRES_DB', 'pmman')
    if not all(re.fullmatch(r'[A-Za-z_][A-Za-z_0-9.-]{0,62}', v) for v in (user, database)):
        fail('Invalid PostgreSQL user or database')
    return user, database


def require_upgrade_volume(settings):
    from provision import postgres_image
    # Compose up would create a missing volume and initdb an empty one. Inspect
    # first, then read only the PG16 markers without running the entrypoint.
    volume = settings.get('PMMAN_POSTGRES_VOLUME_NAME', 'pmman-network-postgres-data')
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]*', volume):
        fail('Invalid existing PostgreSQL volume name')
    found = run('docker', 'volume', 'inspect', '--format', '{{.Name}}', volume, check=False)
    if found.returncode or found.stdout.strip() != volume:
        fail('Missing previous PostgreSQL volume; restore the deployment before upgrading')
    probe = run('docker', 'run', '--rm', '--pull', 'never', '--network', 'none', '--read-only',
                '--mount', f'type=volume,source={volume},target=/var/lib/postgresql/data,readonly,volume-nocopy',
                '--entrypoint', 'sh', postgres_image(settings, COMPOSE_FILE), '-ec',
                'cd /var/lib/postgresql/data; test "$(cat PG_VERSION)" = 16 && test -s global/pg_control',
                check=False)
    if probe.returncode:
        fail('Cannot confirm an initialized PostgreSQL 16 volume; refusing to start it')


def require_upgrade_schema(user, database):
    # All PMMan PostgreSQL releases have migration 1 and its two base tables.
    # An empty or unrelated database must never trigger automatic legacy import.
    result = postgres('psql', user, database, '-c',
                      "SELECT EXISTS (SELECT 1 FROM public.schema_migrations WHERE version=1) "
                      "AND to_regclass('public.pmman_documents') IS NOT NULL "
                      "AND to_regclass('public.pmman_audit_events') IS NOT NULL", check=False)
    if result.returncode or result.stdout.strip() != 't':
        fail('Cannot confirm the previous PMMan database schema; automatic upgrade blocked')


def migrate_legacy(settings, previous):
    from provision import port
    user, database = database_identity(settings)
    password = settings.get('PMMAN_POSTGRES_PASSWORD')
    if not password:
        fail('Missing PostgreSQL password')
    pg_port = port(settings.get('PMMAN_POSTGRES_PORT', '55432'))
    binding = compose('port', 'postgres', '5432').stdout.strip()
    if binding != f'127.0.0.1:{pg_port}':
        fail('PostgreSQL binding does not match the configured project loopback port')
    url = f'postgres://{quote(user, safe="")}:{quote(password, safe="")}@{binding}/{quote(database, safe="")}'
    run(str(BIN_DIR / 'pmman-migrate'), str(previous), extra_env={'PMMAN_DATABASE_URL': url}, timeout=1800)



def healthy(version=None, port=8787):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    base = f'http://127.0.0.1:{port}'
    try:
        with opener.open(base + '/healthz', timeout=3) as response:
            if response.read(32).strip() != b'ok':
                return False
        if version is not None:
            with opener.open(base + '/v1/version', timeout=3) as response:
                identity = json.load(response)
            if identity.get('product') != 'pmman-network-server' or identity.get('version') != version:
                return False
        return True
    except (OSError, ValueError):
        return False


def wait_healthy(version, port):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        if healthy(version, port):
            return
        time.sleep(1)
    fail('Master did not reach the expected ready version')


def preflight(version):
    """Start the candidate privately while the old writer remains paused."""
    name = f'pmman-network-preflight-{uuid.uuid4().hex[:12]}'
    owner = 'tech.pmman.preflight=' + uuid.uuid4().hex
    uncertain = False
    try:
        try:
            compose('run', '--no-deps', '--detach', '--name', name, '--label', owner,
                    'master', timeout=180)
        except CommandTimeout:
            uncertain = True
            raise
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            result = run('docker', 'exec', name, 'wget', '-qO-', 'http://127.0.0.1:8787/healthz',
                         check=False, timeout=8)
            if result.returncode == 0 and result.stdout.strip() == 'ok':
                identity = run('docker', 'exec', name, 'wget', '-qO-', 'http://127.0.0.1:8787/v1/version',
                               timeout=8)
                payload = json.loads(identity.stdout)
                if payload.get('product') != 'pmman-network-server' or payload.get('version') != version:
                    fail('Staged master version mismatch')
                return
            time.sleep(1)
        fail('Private startup validation failed')
    finally:
        try:
            # Address only the container bearing this invocation's random label.
            # Even if Compose timed out before returning the ID, find and stop
            # it before a database rollback can begin.
            inspect = ('docker', 'ps', '--all', '--quiet', '--no-trunc', '--filter', f'label={owner}')
            ids = run(*inspect).stdout.split()
            if any(not re.fullmatch('[a-f0-9]{64}', ident) for ident in ids):
                fail('Invalid preflight container identity')
            for ident in ids:
                try:
                    run('docker', 'stop', '--time', '30', ident, check=False, timeout=45)
                except CommandTimeout:
                    pass  # Force removal below, then confirm it disappeared.
                run('docker', 'rm', '-f', ident, check=False)
            if run(*inspect).stdout.strip() or (uncertain and not ids):
                fail('Cannot confirm the private master has stopped')
        except ActivationError as error:
            raise CandidateStateUnknown('Private writer status is uncertain; automatic restore blocked') from error


def restart_units():
    compose('up', '-d', 'postgres', 'master', timeout=300)


class MasterState(NamedTuple):
    image_id: str
    running: bool


def master_state():
    """Capture stopped containers too. The mutable image tag is insufficient."""
    ident = compose('ps', '--all', '--quiet', '--no-trunc', 'master').stdout.strip()
    if not ident:
        return None
    if not re.fullmatch('[a-f0-9]{64}', ident):
        fail('Cannot identify a single Compose master')
    status = run('docker', 'container', 'inspect', '--format',
                 '{{.State.Status}} {{.Image}} {{index .Config.Labels "com.docker.compose.oneoff"}}',
                 ident).stdout.strip()
    match = re.fullmatch(r'(created|exited|running) (sha256:[a-f0-9]{64}) [Ff]alse', status)
    if not match:
        fail('Cannot safely determine the previous Compose master state')
    return MasterState(match[2], match[1] == 'running')


def restore_stopped_master(before):
    # The public Compose up may have replaced even a stopped master. Recreate
    # it from the restored template without ever starting a writer, then check
    # the immutable image ID before allowing a subsequent start.
    if before is None:
        compose('rm', '-f', 'master')
        expected = None
    else:
        compose('up', '--no-start', '--no-deps', '--force-recreate', '--no-build',
                '--pull', 'never', 'master', timeout=300)
        expected = MasterState(before.image_id, False)
    if master_state() != expected:
        fail('Restored master image or stopped state does not match the previous deployment')


def deployment_settings(bootstrap):
    from provision import parse_env, port

    for path in (COMPOSE_FILE, COMPOSE_ENV):
        if path.is_symlink() or (path.exists() and (not path.is_file() or not path.stat().st_size)):
            fail('Invalid previous Compose configuration')
    if COMPOSE_FILE.is_file() != COMPOSE_ENV.is_file():
        fail('Incomplete previous Compose configuration; restore it before publishing')
    if COMPOSE_FILE.is_file():
        settings = parse_env(COMPOSE_ENV)
        if not settings.get('PMMAN_POSTGRES_PASSWORD'):
            fail('Existing PostgreSQL password is missing')
        return True, settings
    if not bootstrap:
        fail('No previous Compose deployment; use --bootstrap only for initial installation')
    retry = ROOT / '.bootstrap-retry.env'
    if retry.is_symlink() or (retry.exists() and not retry.is_file()):
        fail('Invalid bootstrap retry settings')
    if not retry.is_file():
        return False, {}
    settings = parse_env(retry)
    # A real retry file is an exact private copy of the generated .env. Do
    # not generate new credentials or silently switch to a different volume.
    required = ('PMMAN_POSTGRES_USER', 'PMMAN_POSTGRES_DB', 'PMMAN_POSTGRES_PASSWORD',
                'PMMAN_POSTGRES_VOLUME_NAME', 'PMMAN_POSTGRES_PORT', 'PMMAN_MASTER_PORT',
                'PMMAN_ADMIN_PASSWORD', 'PMMAN_DATA_ROOT', 'PMMAN_COMPOSE_NETWORK_NAME')
    if retry.stat().st_mode & 0o077 or not all(settings.get(key) for key in required):
        fail('Incomplete or non-private bootstrap retry settings')
    database_identity(settings)
    if port(settings['PMMAN_POSTGRES_PORT']) == port(settings['PMMAN_MASTER_PORT']):
        fail('Invalid bootstrap retry ports')
    return False, settings


def install_payload(stage, manifest, resources, bootstrap):
    for name in ('pmman-control-plane', 'pmman-migrate', 'pmman-node'):
        copy_atomic(stage / name, BIN_DIR / name, 0o755)
    for name in HELPERS:
        copy_atomic(stage / name, ROOT / 'scripts' / 'txgz' / name, 0o600)
    key = stage / 'bootstrap-client.key'
    if bootstrap and key.is_file():
        destination = ROOT / 'client-release.key'
        if key.is_symlink() or len(base64.b64decode(key.read_bytes().strip(), validate=True)) != 32:
            fail('Invalid staged client signing key')
        if destination.exists():
            if not secrets.compare_digest(destination.read_bytes().strip(), key.read_bytes().strip()):
                fail('Bootstrap cannot rotate an existing signing key')
        else:
            copy_atomic(key, destination, 0o600)
        key.unlink()
    resource = manifest['nodeResource']
    name = safe_name(resource['fileName'])
    copy_atomic(stage / name, resources / name, 0o755)
    metadata = {
        'version': manifest['releaseVersion'], 'fileName': name,
        'sha256': resource['sha256'].lower(), 'size': int(resource['size']),
        'publishedAt': manifest['builtAt'],
    }
    write_atomic(resources / 'manifest.json', json.dumps(metadata, indent=2) + '\n')


def publish(stage, manifest, bootstrap):
    from provision import parse_env, port

    version = manifest['releaseVersion']
    image = f'pmman-network/master:{version}'
    existing, old_settings = deployment_settings(bootstrap)
    old_port = port(old_settings.get('PMMAN_MASTER_PORT', '8787'))
    resources = resource_root(old_settings)
    files = managed_files(resources, manifest['nodeResource']['fileName'])
    if existing and old_settings.get('PMMAN_MASTER_IMAGE') == image:
        previous_release = ROOT / 'server-release.json'
        if (previous_release.is_file() and json.loads(previous_release.read_text(encoding='utf-8')) == manifest
                and healthy(version, old_port)):
            print(json.dumps({'activated': True, 'version': version, 'unchanged': True}))
            return
        fail('Use a new immutable version instead of replacing the running image tag')
    legacy_active = run('systemctl', 'is-active', '--quiet', LEGACY_SERVICE, check=False).returncode == 0
    legacy_enabled = run('systemctl', 'is-enabled', '--quiet', LEGACY_SERVICE, check=False).returncode == 0
    running = set(compose('ps', '--services', '--status', 'running').stdout.split()) if existing else set()
    before = master_state() if existing else None
    if ('master' in running) != bool(before and before.running):
        fail('Compose master state changed during release preparation')
    if 'master' in running and legacy_active:
        fail('Both the legacy and Compose masters are active')
    if existing and not bootstrap:
        if 'postgres' in running:
            require_upgrade_schema(*database_identity(old_settings))
        else:
            if 'master' in running:
                fail('Cannot safely upgrade a running master with PostgreSQL stopped')
            require_upgrade_volume(old_settings)
    now = time.strftime('%Y%m%d-%H%M%S', time.gmtime())
    previous = BACKUP_ROOT / f'{now}-{version}-{uuid.uuid4().hex[:8]}'
    run('docker', 'load', '--input', str(stage / manifest['masterImage']['fileName']), timeout=900)
    run('docker', 'image', 'inspect', '--format', '{{.Id}}', image)
    paused = False
    legacy_paused = False
    captured = False
    new_stack = False
    database_changed = False
    serving = False
    user = database = None
    try:
        if 'master' in running:
            compose('stop', 'master')
            paused = True
        if legacy_active:
            run('systemctl', 'stop', LEGACY_SERVICE)
            legacy_paused = True
        # Both PostgreSQL and legacy snapshots are taken AFTER quiescence
        # and BEFORE replacing any old release files, settings or images in use.
        snapshot(previous, files)
        captured = True
        if existing:
            user, database = database_identity(old_settings)
            if 'postgres' not in running:
                compose('up', '-d', 'postgres')
            wait_for_postgres(user, database)
            if not bootstrap and 'postgres' not in running:
                require_upgrade_schema(user, database)
            backup_postgres(previous, user, database)
        install_payload(stage, manifest, resources, bootstrap)
        helper = ROOT / 'scripts' / 'txgz' / 'provision.py'
        run('python3', str(helper), extra_env={
            'PMMAN_MASTER_IMAGE': image, 'PMMAN_SKIP_MASTER': '1', 'PMMAN_DEPLOY_ROOT': str(ROOT),
        })
        settings = parse_env(COMPOSE_ENV)
        for name in ('PMMAN_POSTGRES_DB', 'PMMAN_POSTGRES_USER', 'PMMAN_POSTGRES_PASSWORD',
                     'PMMAN_POSTGRES_VOLUME_NAME', 'PMMAN_POSTGRES_PORT', 'PMMAN_MASTER_PORT'):
            if name in old_settings and old_settings[name] != settings.get(name):
                fail('Provisioning changed an existing PostgreSQL setting or loopback port')
        if resource_root(settings) != resources:
            fail('Provisioning changed the resource mount')
        user, database = database_identity(settings)
        master_port = port(settings['PMMAN_MASTER_PORT'])
        compose('config', '--quiet')
        new_stack = True
        compose('up', '-d', 'postgres', timeout=300)
        wait_for_postgres(user, database)
        if not existing:
            backup_postgres(previous, user, database)
        elif not bootstrap:
            # Recheck after Compose has applied the candidate template.
            require_upgrade_schema(user, database)
        completed = legacy_migration_completed(user, database)
        database_changed = True
        if not completed:
            migrate_legacy(settings, previous)
        preflight(version)
        serving = True
        restart_units()
        wait_healthy(version, master_port)
        write_atomic(ROOT / 'server-release.json', json.dumps(manifest, indent=2) + '\n')
        if legacy_enabled:
            run('systemctl', 'disable', LEGACY_SERVICE)
        (ROOT / '.bootstrap-retry.env').unlink(missing_ok=True)
        print(json.dumps({'activated': True, 'version': version, 'backup': str(previous)}))
    except CandidateStateUnknown:
        print(json.dumps({'rolledBack': False, 'backup': str(previous), 'writerState': 'unknown'}), file=sys.stderr)
        raise
    except Exception:
        try:
            if database_changed:
                if serving:
                    # Preserve any requests accepted in the brief public
                    # readiness window before rolling the schema back.
                    compose('stop', 'master')
                    failed = previous / 'failed-candidate'
                    failed.mkdir(mode=0o700)
                    backup_postgres(failed, user, database)
                restore_postgres(previous, user, database)
            if new_stack and not existing:
                compose('stop', 'master', 'postgres')
                compose('rm', '-f', 'master', 'postgres')
                if master_state() is not None:
                    fail('Bootstrap candidate master still exists')
                # Retain credentials privately if initdb created a new volume.
                # The volume is never deleted during automatic rollback.
                copy_atomic(COMPOSE_ENV, ROOT / '.bootstrap-retry.env', 0o600)
            if captured:
                restore(previous, files)
            if existing and serving:
                restore_stopped_master(before)
            if paused:
                restart_units()
                wait_healthy(None, old_port)
            elif existing and captured:
                if 'postgres' in running:
                    compose('up', '-d', 'postgres')
                else:
                    compose('stop', 'postgres')
            if existing and (captured or paused) and master_state() != before:
                fail('Rollback did not restore the original master image and state')
            if legacy_paused:
                run('systemctl', 'start', LEGACY_SERVICE)
                run('systemctl', 'is-active', '--quiet', LEGACY_SERVICE)
            if legacy_enabled:
                run('systemctl', 'enable', LEGACY_SERVICE)
            print(json.dumps({'rolledBack': True, 'backup': str(previous)}), file=sys.stderr)
        except Exception:
            # Never start an old master on a partially restored database.
            print(json.dumps({'rolledBack': False, 'backup': str(previous)}), file=sys.stderr)
        raise


def main():
    if len(sys.argv) == 3 and sys.argv[1] == '--check-version':
        if not valid_release_version(sys.argv[2]):
            fail('Invalid release version')
        return 0
    os.umask(0o077)
    if len(sys.argv) not in (3, 4) or (len(sys.argv) == 4 and sys.argv[3] != '--bootstrap'):
        fail('Usage: activate-server-release.py STAGING_DIR RELEASE_VERSION [--bootstrap]')
    stage = Path(sys.argv[1])
    if stage.is_symlink() or (ROOT / '.staging').is_symlink():
        fail('Staging must be an ordinary project directory')
    stage = stage.resolve()
    if stage.parent != (ROOT / '.staging').resolve() or not stage.name.startswith('server-'):
        fail('Invalid project staging directory')
    for directory in (BACKUP_ROOT, BIN_DIR, ROOT / 'scripts', ROOT / 'scripts' / 'txgz'):
        if directory.is_symlink():
            fail('Project release directories must not be symlinks')
    with (ROOT / 'release.lock').open('a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            fail('Another project publication is running')
        try:
            manifest = validate_release(stage, sys.argv[2])
            publish(stage, manifest, len(sys.argv) == 4)
        finally:
            (stage / 'bootstrap-client.key').unlink(missing_ok=True)
        try:
            shutil.rmtree(stage)
        except OSError:
            print('Activation succeeded; private staging cleanup is pending.', file=sys.stderr)
    return 0


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except ActivationError as error:
        print(f'Activation failed: {error}', file=sys.stderr)
        raise SystemExit(1)
    except Exception:
        print('Activation failed. Inspect the private release snapshot and project service status.', file=sys.stderr)
        raise SystemExit(1)
