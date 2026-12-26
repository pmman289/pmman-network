"""Render the PMMan master stack using only the versioned Compose template.

The activating publisher owns service transitions. This module never configures
a node, the reverse proxy, a host gateway, routing, or a system DNS service.
"""
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
from urllib.parse import quote, urlsplit


DEFAULT_ROOT = Path('/opt/pmman-network-dev')
COMPOSE_PROJECT = 'pmman-network'


def atomic_write(path, text, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, name = tempfile.mkstemp(dir=path.parent, prefix=f'.{path.name}.')
    try:
        with os.fdopen(descriptor, 'w', encoding='utf-8') as stream:
            os.fchmod(stream.fileno(), mode)
            stream.write(text)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(name, path)
    finally:
        Path(name).unlink(missing_ok=True)


def parse_env(path):
    """Read literal project settings, without evaluating shell statements."""
    if not path.is_file():
        return {}
    result = {}
    for line in path.read_text(encoding='utf-8').splitlines():
        line = line.strip()
        if not line or line.startswith('#'):
            continue
        key, sep, value = line.partition('=')
        key, value = key.strip(), value.strip()
        if not sep or not re.fullmatch(r'[A-Za-z_][A-Za-z_0-9]*', key) or key in result:
            raise ValueError('Invalid or duplicate deployment setting')
        if value.startswith("'"):
            if not value.endswith("'") or len(value) < 2:
                raise ValueError('Invalid quoted deployment setting')
            value = value[1:-1].replace("\\'", "'")
        elif value.startswith('"'):
            value = json.loads(value)
        if '\n' in value or '\r' in value or '\x00' in value:
            raise ValueError('Invalid deployment setting')
        result[key] = value
    return result


def literal(value):
    if any(character in value for character in '\r\n\x00'):
        raise ValueError('Invalid deployment setting')
    if re.fullmatch(r'[A-Za-z0-9_.,:/!%@+-]*', value):
        return value
    return "'" + value.replace("'", "\\'") + "'"


def port(value):
    if not re.fullmatch(r'[1-9][0-9]{0,4}', value) or int(value) > 65535:
        raise ValueError('Invalid project loopback port')
    return int(value)


def service_directory(directory):
    if directory.is_symlink():
        raise ValueError('Service mount must not be a symlink')
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    if os.geteuid() == 0:
        # Do not recursively change ownership of administrator data or follow
        # links into host directories. The master image runs as uid/gid 1000.
        os.chown(directory, 1000, 1000)
    directory.chmod(0o700)


def template_for(root, helper):
    # Published helpers live together. Running directly in the source checkout
    # uses the very same root template. No second Compose definition is embedded.
    for path in (helper / 'docker-compose.yml', helper.parent.parent / 'docker-compose.yml'):
        if path != root / 'docker-compose.yml' and path.is_file() and not path.is_symlink():
            return path.read_text(encoding='utf-8')
    raise ValueError('Versioned docker-compose.yml is required')


def postgres_image(settings, compose):
    """Keep the exact PG16 Alpine image used by older versioned templates."""
    image = settings.get('PMMAN_POSTGRES_IMAGE')
    if image is None and compose.is_file():
        match = re.search(r'(?m)^  postgres:\s*\n    image: ([^\s]+)\s*$',
                          compose.read_text(encoding='utf-8'))
        if match and not match[1].startswith('${PMMAN_POSTGRES_IMAGE:-'):
            image = match[1].strip("'\"")
    if image is None:
        return 'postgres:16-alpine'
    if not re.fullmatch(r'postgres:16(?:\.[0-9]+)?-alpine(?:[0-9]+\.[0-9]+)?', image):
        raise ValueError('Expected an official PostgreSQL 16 Alpine image')
    return image


def configure(root, helper, environment):
    root = root.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    env_path = root / '.env'
    compose = root / 'docker-compose.yml'
    credentials_path = root / 'credentials.json'
    deployment_path = root / 'deployment.json'
    for path in (env_path, compose, credentials_path, deployment_path):
        if path.is_symlink():
            raise ValueError('Deployment metadata must not be a symlink')
    template = template_for(root, helper)
    values = parse_env(env_path)
    retry = root / '.bootstrap-retry.env'
    if not env_path.exists() and retry.is_file() and not retry.is_symlink():
        # A failed first deployment may already have initialized the private
        # PostgreSQL volume. Keep the same credentials for the next attempt.
        values = parse_env(retry)

    def setting(key, default):
        return values.get(key, environment.get(key, default))

    user = setting('PMMAN_POSTGRES_USER', 'pmman')
    database = setting('PMMAN_POSTGRES_DB', 'pmman')
    if not all(re.fullmatch(r'[A-Za-z_][A-Za-z_0-9.-]{0,62}', v) for v in (user, database)):
        raise ValueError('Invalid PostgreSQL identity')
    if env_path.exists() and not values.get('PMMAN_POSTGRES_PASSWORD'):
        raise ValueError('Existing PostgreSQL password is missing')
    password = setting('PMMAN_POSTGRES_PASSWORD', secrets.token_urlsafe(32))
    if not password:
        raise ValueError('Empty PostgreSQL password')
    pg_port = port(setting('PMMAN_POSTGRES_PORT', '55432'))
    listen = environment.get('PMMAN_MASTER_LISTEN', '127.0.0.1:8787')
    master_port = port(setting('PMMAN_MASTER_PORT', listen.rsplit(':', 1)[-1]))
    if pg_port == master_port:
        raise ValueError('Master and PostgreSQL ports must differ')

    credentials = None
    if credentials_path.is_file():
        credentials = json.loads(credentials_path.read_text(encoding='utf-8'))
        if not isinstance(credentials, dict) or not credentials.get('admin_password'):
            raise ValueError('Existing deployment credentials are invalid')
    admin = setting('PMMAN_ADMIN_PASSWORD', credentials['admin_password'] if credentials else secrets.token_urlsafe(32))
    if not admin:
        raise ValueError('Empty administrator password')
    if credentials is None:
        credentials = {'admin_password': admin, 'admin_user': 'admin'}

    resources = Path(setting('PMMAN_DATA_ROOT', str(root)))
    if not resources.is_absolute():
        resources = root / resources
    if resources.is_symlink():
        raise ValueError('Invalid project data root')
    resources = resources.resolve()
    if resources == Path('/'):
        raise ValueError('Invalid project data root')
    image = environment.get('PMMAN_MASTER_IMAGE') or values.get('PMMAN_MASTER_IMAGE', 'pmman-network/master:local')
    if not re.fullmatch(r'pmman-network/master:[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}', image):
        raise ValueError('Invalid project master image')
    trusted = environment.get('PMMAN_TRUSTED_PROXY_IPS', values.get('PMMAN_TRUSTED_PROXY_IPS', ''))
    trusted = ','.join(str(ipaddress.ip_address(v.strip())) for v in trusted.split(',') if v.strip())
    volume = setting('PMMAN_POSTGRES_VOLUME_NAME', 'pmman-network-postgres-data')
    # Legacy installations use Compose's implicit default network. Its
    # gateway can be a trusted reverse proxy address. Retain that network,
    # including its original Compose labels, across the template upgrade.
    legacy_network = (compose.is_file() and env_path.is_file()
                      and 'PMMAN_COMPOSE_NETWORK_NAME' not in values
                      and not re.search(r'(?m)^networks:', compose.read_text(encoding='utf-8')))
    network = setting('PMMAN_COMPOSE_NETWORK_NAME',
                      COMPOSE_PROJECT + '_default' if legacy_network else 'pmman-network-control')
    external = setting('PMMAN_COMPOSE_NETWORK_EXTERNAL', 'true' if legacy_network else 'false')
    if external not in ('true', 'false'):
        raise ValueError('Invalid project network ownership flag')
    if not all(re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]*', v) for v in (volume, network)):
        raise ValueError('Invalid project volume or network name')
    workers = setting('PMMAN_DATABASE_WORKERS', '4')
    if not workers.isascii() or not workers.isdecimal() or not 1 <= int(workers) <= 32:
        raise ValueError('Invalid database worker count')

    key = Path(setting('PMMAN_CLIENT_RELEASE_KEY_FILE', str(root / 'client-release.key')))
    if not key.is_absolute():
        key = root / key
    if key == Path('/dev/null') and (root / 'client-release.key').is_file():
        key = root / 'client-release.key'
    if key.is_symlink():
        raise ValueError('Invalid signing key mount')
    if key == root / 'client-release.key' and not key.exists():
        key = Path('/dev/null')
    if key != Path('/dev/null') and not key.is_file():
        raise ValueError('Configured signing key file is missing')

    previous = json.loads(deployment_path.read_text(encoding='utf-8')) if deployment_path.exists() else {}
    default_domain = urlsplit(previous.get('master', '')).netloc or 'network.pmman.tech'
    domain = environment.get('PMMAN_PUBLIC_DOMAIN', default_domain)
    if not re.fullmatch(r'[a-zA-Z0-9.-]+(?::[0-9]+)?', domain):
        raise ValueError('Invalid master domain')
    values.update({
        'PMMAN_POSTGRES_IMAGE': postgres_image(values, compose),
        'PMMAN_POSTGRES_DB': database,
        'PMMAN_POSTGRES_USER': user,
        'PMMAN_POSTGRES_PASSWORD': password,
        'PMMAN_POSTGRES_PASSWORD_URL': quote(password, safe=''),
        'PMMAN_POSTGRES_PORT': str(pg_port),
        'PMMAN_MASTER_PORT': str(master_port),
        'PMMAN_ADMIN_PASSWORD': admin,
        'PMMAN_MASTER_IMAGE': image,
        'PMMAN_DATA_ROOT': str(resources),
        'PMMAN_CLIENT_RELEASE_KEY_FILE': str(key),
        'PMMAN_TRUSTED_PROXY_IPS': trusted,
        'PMMAN_POSTGRES_VOLUME_NAME': volume,
        'PMMAN_COMPOSE_NETWORK_NAME': network,
        'PMMAN_COMPOSE_NETWORK_EXTERNAL': external,
        'PMMAN_DATABASE_WORKERS': workers,
    })
    for name in ('node-resources', 'client-releases', 'geosite', 'diagnostics'):
        service_directory(resources / name)
    if key == root / 'client-release.key':
        key.chmod(0o600)
        if os.geteuid() == 0:
            os.chown(key, 1000, 1000)
    if not credentials_path.exists():
        atomic_write(credentials_path, json.dumps(credentials, indent=2) + '\n')
    atomic_write(env_path, ''.join(f'{k}={literal(v)}\n' for k, v in values.items()))
    atomic_write(compose, template)
    deployment = {
        'master': f'https://{domain}',
        'backend': f'http://127.0.0.1:{master_port}',
        'nodes': [],
        'profile': 'production',
    }
    atomic_write(deployment_path, json.dumps(deployment, indent=2) + '\n')
    return compose, env_path


def main():
    os.umask(0o077)
    root = Path(os.environ.get('PMMAN_DEPLOY_ROOT', DEFAULT_ROOT))
    compose, env_path = configure(root, Path(__file__).resolve().parent, os.environ)
    if os.environ.get('PMMAN_SKIP_MASTER') != '1':
        command = ['docker', 'compose', '--project-name', COMPOSE_PROJECT, '--env-file', str(env_path),
                   '-f', str(compose), 'up', '-d', 'postgres', 'master']
        result = subprocess.run(command, env={k: v for k, v in os.environ.items() if not k.startswith(('PMMAN_', 'COMPOSE_'))},
                                capture_output=True, timeout=300, check=False)
        if result.returncode:
            raise RuntimeError('Compose startup failed')
    print('deployment_ready=true')


if __name__ == '__main__':
    try:
        main()
    except Exception:
        # Parser and Compose errors can include .env file contents.
        print('Project provisioning failed; verify private deployment settings and mounts.', file=sys.stderr)
        raise SystemExit(1)
