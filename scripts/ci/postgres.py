"""Run Rust and browser integration tests against a fresh, local PostgreSQL 16."""

from contextlib import contextmanager
from http.client import HTTPConnection
import json
import os
import re
import secrets
import subprocess
import time


# Never inherit a deployment target, Docker context or master credential.
ENV = {k: v for k, v in os.environ.items()
       if not k.startswith(("PMMAN_", "POSTGRES_", "PG", "DOCKER_", "COMPOSE_"))}
DATABASES = {
    "PMMAN_MASTER_TEST_DATABASE_URL": "pmman_master_test",
    "PMMAN_ADDRESS_POOL_TEST_DATABASE_URL": "pmman_address_pool_test",
    "PMMAN_INVITATION_TEST_DATABASE_URL": "pmman_invitation_test",
    "PMMAN_USER_DELETION_TEST_DATABASE_URL": "pmman_user_deletion_test",
}


def docker(*args, **variables):
    # Put secret values only in the child environment, never in arguments or logs.
    result = subprocess.run(
        ["docker", "--host", "unix:///var/run/docker.sock", *args],
        env={**ENV, **variables}, text=True, capture_output=True, check=True, timeout=60,
    )
    return result.stdout.strip()


@contextmanager
def container(image, options, **variables):
    env_args = [arg for name in variables for arg in ("--env", name)]
    cid = docker("create", "--pull=never", "--health-interval=1s", "--health-retries=30",
                 *options, *env_args, image, **variables)
    if not re.fullmatch("[0-9a-f]{64}", cid):
        raise RuntimeError("Docker did not return a container ID")
    try:
        docker("start", cid)
        deadline = time.monotonic() + 60
        while docker("inspect", "--format", "{{.State.Health.Status}}", cid) != "healthy":
            if time.monotonic() > deadline:
                raise RuntimeError(f"{image} failed its health check")
            time.sleep(1)
        yield cid
    finally:
        docker("rm", "--force", "--volumes", cid)


def loopback_port(cid, port):
    address = docker("port", cid, str(port))
    if not re.fullmatch(r"127\.0\.0\.1:[0-9]+", address):
        raise RuntimeError("Expected one loopback-only port")
    return int(address.split(":")[1])


def auth(port, action, data, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    # No proxies or redirects. The browser and this client use the same origin.
    client = HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        client.request("POST", "/v1/auth/" + action, json.dumps(data), headers)
        response = client.getresponse()
        if response.status != (200 if action == "login" else 204):
            raise RuntimeError(f"Unexpected HTTP {response.status} for {action}")
        if action == "login":
            return json.load(response)["token"]
    finally:
        client.close()


def test_admin(pg, password):
    # Share only this disposable database's network namespace. The host ports
    # are assigned by Docker and published exclusively on IPv4 loopback.
    options = ["--network", "container:" + pg, "--read-only", "--cap-drop=ALL",
               "--security-opt=no-new-privileges"]
    initial = secrets.token_hex(24)
    changed = secrets.token_hex(24)
    variables = {
        "PMMAN_ADMIN_PASSWORD": initial,
        "PMMAN_DATABASE_URL": f"postgres://postgres:{password}@127.0.0.1:5432/pmman_browser_test",
        "PMMAN_MASTER_LISTEN": "0.0.0.0:8787",
    }
    for name in ("CLIENT_RELEASE", "NODE_RESOURCE", "GEOSITE", "DIAGNOSTIC"):
        path = "/var/lib/pmman/" + name.lower()
        variables[f"PMMAN_{name}_DIR"] = path
        options.extend(["--tmpfs", path + ":rw,noexec,nosuid,nodev,uid=1000,gid=1000,mode=0700"])
    with container("pmman-network/master:compose-test", options, **variables):
        port = loopback_port(pg, 8787)
        token = auth(port, "login", {"username": "admin", "password": initial})
        auth(port, "password", {"current_password": initial, "new_password": changed}, token)
        auth(port, "logout", {}, token)
        browser_env = {
            **ENV, "PMMAN_ADMIN_TEST_ISOLATED": "1", "PMMAN_ADMIN_TEST_PASSWORD": changed,
            "PMMAN_ADMIN_TEST_URL": f"http://127.0.0.1:{port}",
            "PMMAN_BROWSER_CHANNEL": "chromium",
        }
        subprocess.run(["pnpm", "--dir", "admin", "test:browser"], check=True,
                       timeout=420, env=browser_env)
        subprocess.run(["node", "scripts/qa/admin-accessibility.mjs"], check=True,
                       timeout=240, env=browser_env)


def main():
    password = secrets.token_hex(24)
    options = [
        "--publish", "127.0.0.1::5432", "--publish", "127.0.0.1::8787",
        "--tmpfs", "/var/lib/postgresql/data", "--health-cmd", "pg_isready -h 127.0.0.1 -U postgres",
    ]
    with container("postgres:16-alpine", options, POSTGRES_PASSWORD=password) as pg:
        port = loopback_port(pg, 5432)
        for name in [*DATABASES.values(), "pmman_browser_test"]:
            docker("exec", pg, "createdb", "-U", "postgres", name)
        urls = {k: f"postgres://postgres:{password}@127.0.0.1:{port}/{db}"
                for k, db in DATABASES.items()}
        # Only these two binaries have database tests. Node kernel tests and
        # authenticating an actual NSIS package require separate test labs.
        subprocess.run([
            "cargo", "test", "--locked", "--release", "--manifest-path", "server/Cargo.toml",
            "--target", "x86_64-unknown-linux-musl", "--features", "legacy-migration",
            "--bin", "pmman-control-plane", "--bin", "pmman-migrate", "--",
            "--include-ignored", "--skip",
            "installer::tests::real_nsis_metadata_matches_the_release_and_detects_corruption",
            "--test-threads=2",
        ], env={**ENV, **urls}, check=True, timeout=1800)
        test_admin(pg, password)


if __name__ == "__main__":
    main()
