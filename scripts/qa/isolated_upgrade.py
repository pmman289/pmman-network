#!/usr/bin/env python3
"""Rehearse schema 6 -> 7, a second start, and rollback to a fresh database.

Run as local WSL root with --old-master and --new-master pointing to two
static Linux releases. Requires a cached postgres:16-alpine and wireguard-tools.
Node ACKs are HTTP test inputs. Packet flow needs separate end-to-end testing.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import contextlib
import hashlib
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
import time

sys.dont_write_bytecode = True
from isolated_linux import check, geosite, launch, login, request, run, wait_for


DOCKER = ["docker", "--host", "unix:///var/run/docker.sock"]
SOURCE = "pmman_upgrade"
RESTORED = "pmman_restore"
TABLES = (
    "schema_migrations", "pmman_documents", "pmman_audit_events", "node_access_entries",
    "address_pools", "address_pool_segments", "address_pool_exclusions", "address_pool_defaults",
    "user_address_policies", "address_leases", "address_forward_cleanup",
    "invitation_policies", "invitations", "invitation_registrations",
    "forward_entries", "forward_entry_ranges", "forward_entry_reserved_ports",
    "user_forward_policies", "port_forward_allocations", "port_forward_events",
)
USERS = "/v1/admin/users"
NODES = "/v1/admin/nodes"
POOLS = "/v1/admin/address-pools"
ENTRIES = "/v1/admin/port-forward/entries"
ALLOCATIONS = "/v1/admin/port-forward/allocations"
CLIENT_NODES = "/v1/client/nodes"
FORWARDS = "/v1/client/port-forwards"


def without(record, *keys):
    return {k: v for k, v in record.items() if k not in keys}


def public_key():
    return run("wg", "pubkey", data=run("wg", "genkey")).decode().strip()


def tables(pg, database, version):
    # Compare every row (including UUIDs, foreign keys, grants and timestamps)
    # in a single SQL snapshot. Never log the rows, query output or archive.
    fields = ", ".join(
        f"'{table}', (SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)), '[]') FROM {table} t)"
        for table in TABLES
    )
    raw = run(*pg, "psql", "-XAt", "-v", "ON_ERROR_STOP=1", "-d", database, "-c",
              f"SELECT jsonb_build_object({fields})")
    rows = json.loads(raw)
    versions = sorted(row["version"] for row in rows["schema_migrations"])
    check(versions == list(range(1, version + 1)), f"{database} has exactly migrations 1..{version}")
    if version == 7:
        constraints = run(*pg, "psql", "-XAt", "-d", database, "-c", """
            SELECT conname FROM pg_constraint
            WHERE connamespace = 'public'::regnamespace AND contype = 'c' AND convalidated
        """).decode().splitlines()
        check({"document_revision", "supported_probe_mode", "forward_family", "forward_range_bounds",
               "reserved_port_bounds", "forward_quota", "allocation_ports", "allocation_version",
               "allocation_state", "defaults_revision", "policy_v4", "policy_v6"}.issubset(constraints),
              "all twelve v7 integrity checks are validated")
    return rows


def documents(snapshot):
    return {r["document_key"]: json.loads(r["payload"]) for r in snapshot["pmman_documents"]}


def verify_migration(old, new, scenario):
    for name in TABLES:
        if name in ("schema_migrations", "pmman_audit_events"):
            valid = all(row in new[name] for row in old[name])
        elif name == "pmman_documents":
            expected = documents(old)
            node = expected["nodes"][scenario.node]
            check(node["node_token"] == scenario.node_token, "v6 persisted the enrolled credential")
            node["node_token"] = "sha256:" + hashlib.sha256(scenario.node_token.encode()).hexdigest()
            device = expected["devices"][scenario.device["device_id"]]
            device["status"] = "revoked"
            actual = documents(new)
            # Older nodes have not advertised the gateway retirement
            # protocol. An explicit default is acceptable, a grant is not.
            migrated_node = actual["nodes"][scenario.node]
            if "gateway_protocol" in migrated_node:
                check(type(migrated_node["gateway_protocol"]) is int and migrated_node["gateway_protocol"] == 0,
                      "old nodes do not gain the ability to confirm gateway migrations")
                node["gateway_protocol"] = 0
            current = actual["devices"][scenario.device["device_id"]]
            # v6 did not store the remote client's split route source.
            if current.get("split_route_source") is None:
                current.pop("split_route_source", None)
            check(scenario.node_token not in json.dumps(new), "v7 contains no plaintext node credential")
            valid = expected == actual
        elif name == "forward_entries":
            valid = [dict(row, archived_at=None) for row in old[name]] == new[name]
        elif name == "port_forward_allocations":
            previous, = old[name]
            current, = new[name]
            changes = ("state", "updated_at", "expires_at", "error_message")
            valid = (previous["state"] == "active" and current["state"] == "error"
                     and current["expires_at"] and without(previous, *changes) == without(current, *changes))
        else:
            valid = old[name] == new[name]
        if not valid:
            raise AssertionError(f"unexpected migration difference in {name}")
    check(True, f"v6 -> v7 preserves all {len(TABLES)} tables with expected authorization changes")


def verify_restart(first, second):
    # Snapshot writes advance the document revision and append audit events.
    # No business record or grace deadline may change during a repeat boot.
    for name in TABLES:
        if name == "pmman_documents":
            valid = documents(first) == documents(second)
        elif name == "pmman_audit_events":
            valid = all(row in second[name] for row in first[name])
        else:
            valid = first[name] == second[name]
        if not valid:
            raise AssertionError(f"unexpected second-start difference in {name}")
    check(True, "repeat boot preserves migration timestamps, business data and reconnect deadline")


@contextlib.contextmanager
def service(binary, files, database, password, bootstrap):
    env = {
        "PATH": "/usr/bin:/bin", "HOME": str(files), "PMMAN_MASTER_LISTEN": "127.0.0.1:18787",
        "PMMAN_DATABASE_URL": f"postgres://postgres:{password}@127.0.0.1:5432/{database}",
        "PMMAN_ADMIN_PASSWORD": bootstrap,
    }
    for key in ("CLIENT_RELEASE", "NODE_RESOURCE", "GEOSITE", "DIAGNOSTIC"):
        directory = files / key
        directory.mkdir(parents=True, exist_ok=True)
        env[f"PMMAN_{key}_DIR"] = str(directory)
    with launch(binary, env=env) as process:
        def ready():
            if process.poll() is not None:
                raise RuntimeError(f"master failed at startup with exit code {process.returncode}")
            return request("/healthz") == b"ok"

        wait_for(ready, "master startup", 40)
        version = request("/v1/version")["version"]
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+[-+.a-zA-Z0-9]*", version):
            raise RuntimeError("invalid master version")
        print("Master", version, database, flush=True)
        yield version
        if process.poll() is not None:
            raise RuntimeError("master stopped unexpectedly")


class Scenario:
    def __init__(self):
        suffix = secrets.token_hex(5)
        self.username = "user-" + suffix
        self.guest = "guest-" + suffix
        self.node = "node-" + suffix
        self.entry = "inbound-" + suffix
        self.user_path = USERS + "/" + self.username
        self.node_path = NODES + "/" + self.node
        self.bootstrap = secrets.token_hex(24)
        self.passwords = {u: secrets.token_hex(24) for u in ("admin", self.username, self.guest)}
        self.capabilities = {"allow_ipv4_global": True, "allow_ipv6_global": False,
                             "allow_ipv4_split": False, "allow_ipv6_split": True}
        self.policy = {"enabled": True, "max_active_forwards": 3, "allowed_entry_ids": [self.entry],
                       "allowed_protocols": ["tcp", "udp"], "allowed_target_ports": [443, 8443],
                       "allowed_families": ["ipv4"]}

    def heartbeat(self, **payload):
        return request(f"/v1/nodes/{self.node}/heartbeat",
                       {"route_table": "58380", "cleanup_ok": True, **payload},
                       headers={"x-pmman-node-token": self.node_token})

    def with_ack(self, path, data, user):
        # A real client request waits for an independent node HTTP report.
        # Acknowledge only the device / forwarding generations actually issued.
        desired = self.heartbeat()
        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(request, path, data, user)
            while not pending.done():
                time.sleep(0.08)
                desired = self.heartbeat(applied=desired["active"],
                                         applied_port_forwards=desired["port_forwards"])
            return pending.result()

    def seed(self):
        admin = login("admin", self.bootstrap)
        request(USERS, token=admin, expected=403)
        request("/v1/auth/password", {"current_password": self.bootstrap,
                                      "new_password": self.passwords["admin"]}, admin, expected=204)
        initial = secrets.token_hex(24)
        request(USERS, {"username": self.username, "password": initial}, admin)
        request(self.user_path + "/capabilities", self.capabilities, admin, expected=204)
        user = login(self.username, initial)
        request("/v1/auth/password", {"current_password": initial, "new_password": self.passwords[self.username]},
                user, expected=204)
        check(len(request(USERS, token=admin)) == 2, "v6 administrator and user created, both passwords changed")

        pools = request(POOLS, token=admin)
        created = request(POOLS, {"revision": pools["revision"], "name": self.node,
                                  "segments": ["10.207.3.0/24", "fdac:207:3::/64"],
                                  "exclusions": ["10.207.3.9/32", "fdac:207:3::9/128"]}, admin)
        pool_id, = [p["pool_id"] for p in created["pools"] if p["name"] == self.node]
        defaults = request("/v1/admin/address-pool-defaults", {"revision": created["revision"],
                           "ipv4_pool_id": pool_id, "ipv6_pool_id": pool_id}, admin)
        request(self.user_path + "/address-policy", {
            "revision": defaults["revision"], "ipv4": {"mode": "pool_fixed", "pool_id": pool_id,
                                                     "address": "10.207.3.21"},
            "ipv6": {"mode": "manual", "address": "fdac:207:4::21"},
        }, admin)
        node = {"node_id": self.node, "name": self.node, "region": "升级验证", "route_table": "58380",
                "wireguard_interface": "pmman-qa"}
        self.node_token = request(NODES, node, admin)["node_token"]
        request("/v1/nodes/register", {**node, "server_public_key": public_key(),
                "wireguard_endpoint": "192.0.2.10:51910", "probe_endpoint": "192.0.2.10:51911"},
                headers={"x-pmman-node-token": self.node_token})
        other = request(self.node_path + "/entries", {
            "name": self.entry, "wireguard_endpoint": "192.0.2.11:51920",
            "probe_endpoint": "192.0.2.11:51921", "probe_mode": "icmp", "enabled": True, "sort_order": 10,
        }, admin)
        self.connect = {"node_id": self.node, "entry_id": other["entryId"], "public_key": public_key(),
                        "ipv4_mode": "internal", "ipv6_mode": "internal", "split_route_source": "client_builtin_v1"}
        self.rules = geosite(admin)
        request(ENTRIES, {"entry_id": self.entry, "node_id": self.node, "name": self.entry,
                          "public_address": "198.51.100.42", "hostname": self.node + ".test",
                          "family": "ipv4", "protocols": ["tcp", "udp"], "enabled": True,
                          "port_ranges": [{"start": 42100, "end": 42110}], "reserved_ports": [42103]}, admin)
        request(self.user_path + "/port-forward-policy", self.policy, admin)
        grant = {**self.capabilities, "allow_ipv4_global": False,
                 "port_forward": {**self.policy, "max_active_forwards": 1, "allowed_protocols": ["tcp"]}}
        request(self.user_path + "/invitation-policy", {"enabled": True, "max_unused": 3,
                "daily_limit": 6, "valid_days": 3, "grant": grant}, admin)
        invite = request("/v1/client/invitations", {}, user)
        self.used_code = invite["code"]
        request("/v1/auth/register", {"code": self.used_code, "username": self.guest,
                                      "password": self.passwords[self.guest]}, expected=201)
        request("/v1/admin/invitations", {"kind": "unlimited", "note": self.node, "grant": grant}, admin)
        check(request(USERS + "/" + self.guest + "/port-forward-policy", token=admin) == grant["port_forward"],
              "v6 invitation registration granted a narrower policy")
        self.device = self.with_ack("/v1/client/connections", self.connect, user)
        check(self.device["ipv4"].split("/")[0] == "10.207.3.21"
              and self.device["ipv6"].split("/")[0] == "fdac:207:4::21"
              and self.device["entry_id"] == other["entryId"], "v6 device bound to selected entry and dual-stack lease")
        self.allocation = self.with_ack(FORWARDS, {"device_id": self.device["device_id"],
                                        "entry_id": self.entry, "protocols": ["tcp", "udp"], "target_port": 8443}, user)
        check(self.allocation["state"] == "active" and self.allocation["target_address"] == "10.207.3.21"
              and self.allocation["public_port"] != 42103, "v6 active TCP/UDP mapping with reserved port excluded")
        self.original = self.read(admin, user)
        check(self.original["invitations"]["total"] == 2
              and self.original["history"]["items"][0]["invitation_id"] == invite["invitation"]["id"]
              and self.original["history"]["items"][0]["grant"] == grant, "v6 invite use and grant history")
        return admin, user

    def read(self, admin, user, *, upgraded=False):
        accounts = request(USERS, token=admin)
        if upgraded:
            grants = {a["username"]: a["port_forward_policy"] for a in accounts}
            check(grants[self.username] == self.policy and grants[self.guest] == self.original["grant"]
                  and not grants["admin"]["enabled"], "v7 account list attaches both grants to the correct users")
        node, = request(NODES, token=admin)
        inbound, = request(ENTRIES, token=admin)
        policy = request("/v1/client/invitations/policy", token=user)
        return {
            "accounts": {a["username"]: without(a, "port_forward_policy") for a in accounts},
            "pools": request(POOLS, token=admin),
            "address_policy": request(self.user_path + "/address-policy", token=admin),
            "node": without(node, "healthy", "lastSeenAt"),
            "access": request(self.node_path + "/entries", token=admin),
            "inbound": without(inbound, "node_healthy"),
            "policy": request(self.user_path + "/port-forward-policy", token=admin),
            "grant": request(USERS + "/" + self.guest + "/port-forward-policy", token=admin),
            "invitations": request("/v1/admin/invitations", token=admin),
            "invite_policy": without(policy, "generated_today", "remaining_today", "resets_at"),
            "history": request("/v1/admin/invitation-registrations", token=admin),
            "user_history": request("/v1/client/invitation-registrations", token=user),
        }

    def verify(self, previous, *, upgraded):
        request(USERS, token=previous[0], expected=401)
        request(CLIENT_NODES, token=previous[1], expected=401)
        admin = login("admin", self.passwords["admin"])
        user = login(self.username, self.passwords[self.username])
        guest = login(self.guest, self.passwords[self.guest])
        request(USERS, token=user, expected=403)
        request(USERS, token=guest, expected=403)
        request("/v1/auth/register", {"code": self.used_code, "username": "reuse-" + secrets.token_hex(5),
                                      "password": secrets.token_hex(24)}, expected=400)
        for section, value in self.read(admin, user, upgraded=upgraded).items():
            if value != self.original[section]:
                raise AssertionError(f"HTTP readback mismatch in {section}")
        check(request("/v1/client/geosite?version=qa-1", token=user) == self.rules,
              "old sessions denied, three fresh logins, grants, invite replay, history and GeoSite verified")
        device, = request("/v1/admin/devices", token=admin)
        check(device["status"] == "revoked" and device["device_id"] == self.device["device_id"]
              and device["public_key"] == self.connect["public_key"], "device history retained without authorization")
        current, = request(ALLOCATIONS, token=admin)
        check(current["forward_id"] == self.allocation["forward_id"]
              and current["state"] == ("error" if upgraded else "active")
              and request(FORWARDS, token=user) == [current] and request(FORWARDS, token=guest) == [],
              "forwarding history remains owner-scoped")
        request(f"/v1/nodes/{self.node}/heartbeat", {}, expected=401,
                headers={"x-pmman-node-token": secrets.token_hex(32)})
        desired = self.heartbeat()
        check(not desired["active"] and desired["revoked"][0]["device_id"] == device["device_id"]
              and len(request(CLIENT_NODES, token=user)) == 2,
              "original node credential accepted, wrong credential rejected, two access entries retained")
        if upgraded:
            check(not desired["port_forwards"] and current["expires_at"],
                  "v7 withholds the disconnected mapping during grace")
        elif any(f["forward_id"] == current["forward_id"] for f in desired["port_forwards"]):
            print("WARN restored v6 still advertises a mapping for a revoked device. "
                  "Keep old nodes isolated until active mappings have been reviewed.", flush=True)
        return admin, user

    def reconnect(self, user):
        again = self.with_ack("/v1/client/connections", self.connect, user)
        check(all(self.device[key] == again[key] for key in ("device_id", "entry_id", "ipv4", "ipv6"))
              and again["config_version"] > self.device["config_version"],
              "v7 reconnect reuses device, entry and both leases with a new generation")
        mapping, = request(FORWARDS, token=user)
        check(mapping["state"] == "active" and mapping["config_version"] > self.allocation["config_version"]
              and all(mapping[key] == self.allocation[key] for key in ("forward_id", "public_port", "target_port")),
              "original TCP/UDP mapping restored after a fresh node ACK")

    def release_after_rollback(self, admin):
        # Demonstrate the v6 mitigation after verifying the untouched restore.
        # A 204 alone only requests release. A node must report the cleanup.
        forward = self.allocation["forward_id"]
        request(f"{ALLOCATIONS}/{forward}/revoke", {}, admin, expected=204)
        pending = self.heartbeat()
        check(not pending["port_forwards"] and pending["revoked_forward_ids"] == [forward],
              "v6 administrator revoke removes the mapping from the desired rules")
        confirmed = self.heartbeat(released_forward_ids=[forward])
        row, = request(ALLOCATIONS, token=admin)
        check(not confirmed["port_forwards"] and not confirmed["revoked_forward_ids"]
              and row["forward_id"] == forward and row["state"] == "released",
              "v6 node cleanup ACK marks the restored mapping released")


def rehearse(args):
    namespace = os.stat("/proc/self/ns/net").st_ino
    if (os.getpid() != 1 or args.host_net is None or args.host_net == namespace or args.isolated_net != namespace
            or [name for _, name in socket.if_nameindex()] != ["lo"]
            or not re.fullmatch(r"[0-9a-f]{64}", args.container)
            or not re.fullmatch(r"/root/pmman-upgrade-[\w-]+", str(Path.cwd()))
            or Path.cwd().stat().st_mode & 0o077):
        raise RuntimeError("refusing to run outside the disposable PostgreSQL network and private directory")
    password = os.environ.pop("POSTGRES_PASSWORD")
    pg = [*DOCKER, "exec", "-i", "-u", "postgres", args.container]
    files = Path.cwd() / "files"
    restored = Path.cwd() / "restored"
    test = Scenario()
    with service(args.old_master, files, SOURCE, password, test.bootstrap) as baseline:
        original_sessions = test.seed()
    old = tables(pg, SOURCE, 6)
    check(len(old["address_leases"]) == 2 and len(old["invitation_registrations"]) == 1
          and len(old["user_forward_policies"]) == 2, "SQL confirms leases, invite history and forwarding grants")
    backup = run(*pg, "pg_dump", "--format=custom", "-d", SOURCE)
    shutil.copytree(files, restored)
    check(backup.startswith(b"PGDMP"), "offline PostgreSQL custom dump and private resource copy")
    with service(args.new_master, files, SOURCE, password, test.bootstrap) as candidate:
        first_sessions = test.verify(original_sessions, upgraded=True)
    first = tables(pg, SOURCE, 7)
    verify_migration(old, first, test)
    with service(args.new_master, files, SOURCE, password, test.bootstrap) as repeat:
        check(repeat == candidate, "same release on second start")
        _, user = test.verify(first_sessions, upgraded=True)
        verify_restart(first, tables(pg, SOURCE, 7))
        test.reconnect(user)
    run(*pg, "createdb", "-T", "template0", RESTORED)
    run(*pg, "pg_restore", "--single-transaction", "--exit-on-error", "-d", RESTORED, data=backup)
    check(tables(pg, RESTORED, 6) == old, "fresh database matches all v6 rows before old master startup")
    with service(args.old_master, restored, RESTORED, password, test.bootstrap) as rollback:
        check(rollback == baseline, "rollback uses the baseline release")
        admin, _ = test.verify(original_sessions, upgraded=False)
        test.release_after_rollback(admin)
    tables(pg, RESTORED, 6)
    print("PASS upgraded, restarted, reconnected and restored the baseline", flush=True)


def isolated(args, root):
    env = {"HOME": str(root), "TMPDIR": str(root), "LANG": "C.UTF-8",
           "PATH": "/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"}
    os.environ.clear()
    os.environ.update(env)
    env["POSTGRES_PASSWORD"] = secrets.token_hex(32)
    container = subprocess.check_output(
        [*DOCKER, "create", "--pull=never", "--name", root.name, "--network", "none",
         "--tmpfs", "/var/lib/postgresql/data:size=256m", "-e", "POSTGRES_PASSWORD",
         "-e", f"POSTGRES_DB={SOURCE}", "postgres:16-alpine", "-c", "shared_buffers=24MB"],
        env=env, text=True, timeout=30,
    ).strip()
    if not re.fullmatch("[0-9a-f]{64}", container):
        raise RuntimeError("invalid disposable PostgreSQL container ID")
    try:
        run(*DOCKER, "start", container, timeout=30)
        wait_for(lambda: subprocess.run(
            [*DOCKER, "exec", container, "pg_isready", "-U", "postgres", "-h", "127.0.0.1", "-d", SOURCE],
            capture_output=True, timeout=5,
        ).returncode == 0, "temporary PostgreSQL startup", 45)
        pid = int(run(*DOCKER, "inspect", "-f", "{{.State.Pid}}", container))
        host = os.stat("/proc/self/ns/net").st_ino
        namespace = os.stat(f"/proc/{pid}/ns/net").st_ino
        if host == namespace:
            raise RuntimeError("PostgreSQL shares the host network")
        subprocess.run(
            ["nsenter", "-t", str(pid), "-n", "--", "unshare", "--pid", "--fork", "--kill-child=SIGKILL",
             "--mount-proc", "--", sys.executable, "-B", Path(__file__).resolve(), "--old-master", args.old_master,
             "--new-master", args.new_master, "--host-net", str(host), "--isolated-net", str(namespace),
             "--container", container],
            env=env, cwd=root, timeout=240, check=True,
        )
    finally:
        run(*DOCKER, "rm", "-f", "-v", container, timeout=30)
        print("PASS removed private PostgreSQL container and volumes", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--old-master", required=True, type=Path)
    parser.add_argument("--new-master", required=True, type=Path)
    parser.add_argument("--host-net", type=int, help=argparse.SUPPRESS)
    parser.add_argument("--isolated-net", type=int, help=argparse.SUPPRESS)
    parser.add_argument("--container", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if sys.platform != "linux" or "microsoft" not in os.uname().release.lower() or os.geteuid():
        parser.error("requires local WSL root")
    os.umask(0o077)

    def interrupted(_signum, _frame):
        raise InterruptedError("upgrade rehearsal interrupted")

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGHUP, interrupted)
    if args.container:
        rehearse(args)
        return
    args.old_master = args.old_master.resolve(strict=True)
    args.new_master = args.new_master.resolve(strict=True)
    if args.old_master.samefile(args.new_master):
        parser.error("supply two distinct master binaries")
    for binary in [args.old_master, args.new_master]:
        if (not binary.is_file() or not os.access(binary, os.X_OK)
                or b"INTERP" in run("readelf", "-lW", binary) or b"NEEDED" in run("readelf", "-dW", binary)):
            parser.error("supply executable static Linux masters")
    with tempfile.TemporaryDirectory(prefix="pmman-upgrade-", dir="/root") as scratch:
        isolated(args, Path(scratch))


if __name__ == "__main__":
    main()
