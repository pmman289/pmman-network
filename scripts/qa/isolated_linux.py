#!/usr/bin/env python3
"""Real musl master, PostgreSQL and WireGuard acceptance in disposable namespaces.

Run inside local WSL as root. No host interface, default route, port, database,
credential, or service is used. Both backends are the requested release binaries.
Use --rejoin for master loss, offline disablement and node recovery. Use
--pause for same-generation recovery from a stalled master.
"""
from __future__ import annotations

import argparse
import base64
import concurrent.futures
import contextlib
import hashlib
import http.client
import ipaddress
import json
import math
import os
import re
from pathlib import Path
import queue
import secrets
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time


def check(condition, label):
    if not condition:
        raise RuntimeError(label)
    print("PASS", label, flush=True)


def run(*args, data=None, timeout=15):
    proc = subprocess.run(args, input=data, capture_output=True, timeout=timeout, check=False)
    if proc.returncode:
        # Never print command lines, stdin or service output. They can carry
        # a one-time credential or the current kernel peer identity.
        raise RuntimeError(f"{Path(args[0]).name} failed with exit code {proc.returncode}")
    return proc.stdout


def wait_for(fn, label, timeout=15):
    end = time.monotonic() + timeout
    while True:
        try:
            result = fn()
            if result:
                return result
        except (OSError, http.client.HTTPException):
            pass
        if time.monotonic() >= end:
            raise TimeoutError(label)
        time.sleep(0.1)


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=30)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise RuntimeError("shutdown exceeded 30 s")


@contextlib.contextmanager
def launch(*args, env=None, stderr=subprocess.DEVNULL):
    process = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=stderr, start_new_session=True)
    try:
        yield process
    finally:
        try:
            stop(process)
        finally:
            # Also clean up DNS children from pre-upgrade nodes.
            with contextlib.suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGKILL)


def request(path, data=None, token=None, *, expected=200, method=None, headers=None, response_headers=None):
    client = http.client.HTTPConnection("127.0.0.1", 18787, timeout=15)
    hdr = {"Content-Type": "application/json", **(headers or {})}
    if token:
        hdr["Authorization"] = "Bearer " + token
    try:
        client.request(method or ("POST" if data is not None else "GET"), path,
                       data if data is None or isinstance(data, bytes) else json.dumps(data).encode(), hdr)
        response = client.getresponse()
        body = response.read()
        if response_headers is not None:
            response_headers.update((name.lower(), value) for name, value in response.getheaders())
        if response.status not in ((expected,) if isinstance(expected, int) else expected):
            raise AssertionError(f"{path} expected HTTP {expected}, got {response.status}")
        if not body:
            return None
        if "application/json" in response.getheader("Content-Type", ""):
            return json.loads(body)
        return body
    finally:
        client.close()


def login(name, password):
    return request("/v1/auth/login", {"username": name, "password": password})["token"]


def geosite(admin):
    # Minimal, valid GeoSiteList protobuf with two root-domain entries.
    def field(tag, value):
        if len(value) >= 128:
            raise ValueError("fixture field too large")
        return bytes([tag << 3 | 2, len(value)]) + value

    def category(name, domain):
        return field(1, field(1, name) + field(2, b"\x08\x02" + field(2, domain)))

    data = category(b"CN", b"domestic.test") + category(b"FOREIGN", b"pmman.test")
    boundary = secrets.token_hex(16)
    body = bytearray()
    for name, value in [("version", b"qa-1"), ("domestic", b"cn"), ("foreign", b"foreign"), ("file", data)]:
        disposition = f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"'
        if name == "file":
            disposition += '; filename="geosite.dat"\r\nContent-Type: application/octet-stream'
        body.extend((disposition + "\r\n\r\n").encode() + value + b"\r\n")
    body.extend(f"--{boundary}--\r\n".encode())
    saved = request("/v1/admin/geosite", bytes(body), admin,
                    headers={"Content-Type": "multipart/form-data; boundary=" + boundary})
    check(set(saved["categories"]) == {"cn", "foreign"}, "uploaded and parsed a two-group GeoSite resource")
    return data


def benchmark(token, rounds, count, workers):
    """Wall-clock HTTP latency, persistent connections, fixed one-admin dataset."""
    for endpoint in ["/healthz", "/v1/admin/address-pools", "/v1/admin/users"]:
        request(endpoint, token=token)
        for iteration in range(rounds):
            # Timing starts after every worker has opened and warmed its connection.
            started = []
            barrier = threading.Barrier(workers + 1, action=lambda: started.append(time.monotonic()), timeout=15)

            def batch():
                durations = []
                client = http.client.HTTPConnection("127.0.0.1", 18787, timeout=10)
                try:
                    headers = {"Authorization": "Bearer " + token}
                    client.request("GET", endpoint, headers=headers)
                    first = client.getresponse()
                    first.read()
                    if first.status != 200:
                        raise AssertionError("benchmark warmup failed")
                    barrier.wait()
                    for _ in range(count):
                        t0 = time.monotonic_ns()
                        client.request("GET", endpoint, headers=headers)
                        response = client.getresponse()
                        response.read()
                        if response.status != 200:
                            raise AssertionError(f"{endpoint} HTTP {response.status}")
                        durations.append((time.monotonic_ns() - t0) / 1e6)
                    return durations
                finally:
                    client.close()

            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                tasks = [pool.submit(batch) for _ in range(workers)]
                barrier.wait()
                durations = [task.result() for task in tasks]
                seconds = time.monotonic() - started[0]
                elapsed = sorted(x for batch_result in durations for x in batch_result)
            pct = lambda p: round(elapsed[math.ceil(p * len(elapsed)) - 1], 3)
            print(json.dumps({"path": endpoint, "run": iteration + 1, "requests": len(elapsed),
                              "concurrency": workers, "p50_ms": pct(.5), "p95_ms": pct(.95),
                              "p99_ms": pct(.99), "rps": round(len(elapsed) / seconds, 1)}), flush=True)


def benchmark_policies(token, rounds, members):
    """Measure the admin collectPolicies path against either API generation.

    Only the users list and the necessary per-user reads are counted. The
    three independent entry, allocation and device calls are identical for
    both implementations and are intentionally excluded. Use four keep-alive
    connections, including on the original server.
    """
    path = "/v1/admin/users"
    for index in range(members):
        request(path, {"username": f"bench-{index:04d}", "password": secrets.token_hex(24)}, token)
    with contextlib.ExitStack() as stack, concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        clients = [stack.enter_context(contextlib.closing(http.client.HTTPConnection("127.0.0.1", 18787,
                                                                                     timeout=10)))
                   for _ in range(4)]

        def read(client, route):
            client.request("GET", route, headers={"Authorization": "Bearer " + token})
            response = client.getresponse()
            data = response.read()
            if response.status != 200:
                raise AssertionError(f"policy benchmark: HTTP {response.status}")
            return json.loads(data)

        def batch(client, users):
            return {u["user_id"]: read(client, path + "/" + u["username"] + "/port-forward-policy")
                    for u in users}

        for iteration in range(rounds + 1):
            start = time.monotonic()
            users = [u for u in read(clients[0], path) if u["role"] == "user"]
            policies = {u["user_id"]: u["port_forward_policy"] for u in users if u.get("port_forward_policy")}
            missing = [u for u in users if u["user_id"] not in policies]
            futures = [pool.submit(batch, client, missing[i::4]) for i, client in enumerate(clients)
                       if i < len(missing)]
            for future in futures:
                policies.update(future.result())
            elapsed = (time.monotonic() - start) * 1000
            if len(policies) != members or any(item.get("enabled") is not False for item in policies.values()):
                raise AssertionError("policy response incomplete or grants changed")
            if iteration:
                print(json.dumps({"path": "collectPolicies", "run": iteration, "members": members,
                                  "requests": len(missing) + 1, "elapsed_ms": round(elapsed, 3)}), flush=True)


def benchmark_directory(admin, rounds, routes):
    """Exercise negotiated directory size with one real master and two entries.

    A synthetic node speaks the actual registration and heartbeat protocol.
    This measures list retrieval and decoding, not WireGuard transport.
    """
    node_id = "bench-gateway"
    details = {"node_id": node_id, "name": "QA", "route_table": "58380", "wireguard_interface": "pmman-qa"}
    node = request("/v1/admin/nodes", details, admin)
    auth = {"x-pmman-node-token": node["node_token"]}
    config = {
        "dns_servers": ["192.0.2.53"],
        "ipv4_split_routes": [str(ipaddress.IPv4Address(0x08000000 + i)) + "/32" for i in range(routes)],
        "ipv6_split_routes": [f"2001:0db8:1111:2222:3333:4444:{i >> 16:04x}:{i & 65535:04x}/128"
                              for i in range(routes)],
    }
    request("/v1/nodes/register",
            {**details, "server_public_key": base64.b64encode(secrets.token_bytes(32)).decode(),
             "wireguard_endpoint": "192.0.2.10:51910", "probe_endpoint": "192.0.2.10:51911", "network": config},
            headers=auth)
    request(f"/v1/admin/nodes/{node_id}/entries", {
        "name": "other", "wireguard_endpoint": "192.0.2.11:51920", "probe_endpoint": "192.0.2.11:51921",
        "probe_mode": "icmp", "enabled": True, "sort_order": 10,
    }, admin)
    request(f"/v1/nodes/{node_id}/heartbeat", {"route_table": "58380", "cleanup_ok": True}, headers=auth)
    with contextlib.closing(http.client.HTTPConnection("127.0.0.1", 18787, timeout=15)) as client:
        for iteration in range(rounds + 1):
            started = time.monotonic()
            client.request("GET", "/v1/client/nodes", headers={
                "Authorization": "Bearer " + admin, "x-pmman-network-view": "compact-v1",
            })
            response = client.getresponse()
            payload = response.read()
            entries = json.loads(payload)
            elapsed = (time.monotonic() - started) * 1000
            if response.status != 200 or len(entries) != 2 or len({e["entryId"] for e in entries}) != 2:
                raise AssertionError("directory did not return both test entries")
            if any(e["physicalNodeId"] != node_id or not e["healthy"] for e in entries):
                raise AssertionError("directory entry identity or health changed")
            if iteration:
                print(json.dumps({"path": "accessDirectory", "run": iteration, "routes_per_family": routes,
                                  "entries": len(entries), "response_bytes": len(payload),
                                  "elapsed_ms": round(elapsed, 3)}), flush=True)
            del entries, payload


def dns_backend(sock, address="192.0.2.123"):
    """Answer a reserved test name as the only upstream in this network."""
    while True:
        try:
            request_bytes, addr = sock.recvfrom(1024)
            query = request_bytes[12:]
            if not query.startswith(b"\x05pmman\x04test\x00"):
                continue
            typ = struct.unpack("!H", query[-4:-2])[0]
            answer = b""
            if typ == 1:
                answer = struct.pack("!HHHIH4s", 0xc00c, 1, 1, 20, 4, socket.inet_aton(address))
            header = request_bytes[:2] + struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
            sock.sendto(header + query + answer, addr)
        except OSError:
            return


QUERY = r"""
import socket,struct,sys
q=b'\x01\x02\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x05pmman\x04test\x00\x00\x01\x00\x01'
with socket.socket(socket.AF_INET6 if ':' in sys.argv[1] else socket.AF_INET,socket.SOCK_DGRAM) as s:
    s.settimeout(2)
    s.connect((sys.argv[1],53))
    s.send(q)
    res=s.recv(1024)
    expected=sys.argv[2] if len(sys.argv)>2 else '192.0.2.123'
    if res[:2]!=q[:2] or res[3]&15 or res[-4:]!=socket.inet_aton(expected):
        raise RuntimeError('no expected DNS answer')
"""


def links(pid):
    def guest(*command, data=None):
        return run("nsenter", "-t", str(pid), "-n", "--", *command, data=data)

    run("ip", "link", "add", "pmman-qa", "type", "veth", "peer", "name", "pmman-peer")
    run("ip", "link", "set", "pmman-peer", "netns", str(pid))
    run("ip", "addr", "add", "192.0.2.1/30", "dev", "pmman-qa")
    run("ip", "link", "set", "pmman-qa", "up")
    guest("ip", "link", "set", "lo", "up")
    guest("ip", "addr", "add", "192.0.2.2/30", "dev", "pmman-peer")
    guest("ip", "link", "set", "pmman-peer", "up")
    return guest


@contextlib.contextmanager
def restarted_master(binary, restart):
    """Observe actual registrations without intercepting or logging HTTP payloads."""
    env, password = restart
    registrations = queue.Queue()

    def observe(stream):
        for line in stream:
            try:
                event = json.loads(line)
            except ValueError:
                # Startup diagnostics can include plain text.
                continue
            if (isinstance(event, dict) and event.get("event") == "http_request"
                    and event.get("route") == "/v1/nodes/register" and event.get("method") == "POST"):
                registrations.put(event.get("status"))

    def registration(expected):
        try:
            actual = registrations.get(timeout=15)
        except queue.Empty:
            raise TimeoutError("missing node registration after restart or settings change") from None
        check(actual == expected, f"real node registration returned HTTP {expected}")

    # Stop the producer first, then drain and close the pipe on every exit.
    with contextlib.ExitStack() as cleanup, launch(binary, env=env, stderr=subprocess.PIPE) as process:
        cleanup.callback(process.stderr.close)
        reader = threading.Thread(target=observe, args=(process.stderr,), daemon=True)
        reader.start()
        cleanup.callback(reader.join, timeout=2)
        wait_for(lambda: request("/healthz") == b"ok", "restarted master startup")
        yield login("admin", password), registration


def peer_state(auth, config, *, installed, up):
    if ("UP" in json.loads(run("ip", "-j", "link", "show", "pmman-wg"))[0]["flags"]) != up:
        return False
    if run("wg", "show", "pmman-wg", "peers").decode().split() != ([auth["public_key"]] if installed else []):
        return False
    for family, key in (("-4", "ipv4"), ("-6", "ipv6")):
        # Dump all tables in the private namespace. IPv6 may drop an empty
        # table entirely when a link goes down.
        routes = [r for r in json.loads(run("ip", "-j", family, "route", "show", "table", "all"))
                  if str(r.get("table")) == "58380"]
        rules = json.loads(run("ip", "-j", family, "rule", "show", "pref", "10000"))
        if installed:
            host = str(ipaddress.ip_interface(config[key]).ip)
            if (len(routes) != 1 or routes[0]["dst"] != host or routes[0].get("dev") != "pmman-wg"
                    or len(rules) != 1 or rules[0].get("dst", "").split("/")[0] != host
                    or str(rules[0].get("table")) != "58380"):
                return False
        elif routes or rules:
            return False
    return True


def verify_tunnel(guest, config, network, answer, *, reconfigure=True):
    gateway4, gateway6 = network["dns_servers"]
    if reconfigure:
        key = config["server_public_key"]
        guest("wg", "set", "pmman-client", "peer", key, "remove")
        guest("wg", "set", "pmman-client", "peer", key, "endpoint", config["endpoint"],
              "allowed-ips", f"{gateway4}/32,{gateway6}/128")
    for family, gateway in (("-4", gateway4), ("-6", gateway6)):
        if reconfigure:
            guest("ip", family, "route", "replace", gateway, "dev", "pmman-client")

        def resolved():
            try:
                guest(sys.executable, "-c", QUERY, gateway, answer)
                return True
            except RuntimeError:
                return False

        # An untouched WireGuard client may wait for its handshake retry
        # timer before it notices the node has forgotten the old session.
        wait_for(resolved, f"{family} DNS did not return the expected answer", 25)
        guest("ping", family, "-c", "1", "-W", "2", gateway)
    check(True, "both WireGuard gateways respond to ping and return the expected DNS answer")


def assert_exclusive_lease(admin, generation, config):
    active = [row for row in request("/v1/admin/devices", token=admin) if row["status"] == "active"]
    if (len(active) != 1 or active[0]["device_id"] != config["device_id"]
            or active[0]["public_key"] != generation["public_key"]
            or active[0]["config_version"] != generation["config_version"]):
        raise RuntimeError("another lease or generation is active")


def verify_pause(master, node, admin, user, guest, generation, config):
    """Pause just this PID-namespace child, keeping both original sessions alive."""
    if os.getpid() != 1 or master.pid <= 1 or node.pid <= 1 or master.pid == node.pid:
        raise RuntimeError("a private PID namespace with distinct test children is required")
    assert_exclusive_lease(admin, generation, config)
    device = "/v1/devices/" + config["device_id"]
    check(master.poll() is None and node.poll() is None and peer_state(generation, config, installed=True, up=True),
          "only the authorized peer and both exact return paths are installed before pause")
    fd = os.pidfd_open(master.pid)
    try:
        renewed = time.monotonic()
        request(device + "/heartbeat", generation, user, expected=204)
        assert_exclusive_lease(admin, generation, config)
        started = time.monotonic()
        try:
            signal.pidfd_send_signal(fd, signal.SIGSTOP)
            time.sleep(25)
            check(peer_state(generation, config, installed=True, up=True), "node retains its live 30 s lease at 25 s")
            wait_for(lambda: peer_state(generation, config, installed=False, up=False),
                     "node lease did not clear the interface, peer, routes and policies", 11)
            elapsed = time.monotonic() - started
            check(elapsed <= 36, f"node quarantines the link and removes both return paths in {elapsed:.1f} s")
            time.sleep(max(0, 40 - elapsed))
            check(node.poll() is None and peer_state(generation, config, installed=False, up=False),
                  "node remains alive and quarantined throughout a 40 s master pause")
        finally:
            signal.pidfd_send_signal(fd, signal.SIGCONT)
    finally:
        os.close(fd)
    request(device + "/heartbeat", generation, user, expected=204)
    assert_exclusive_lease(admin, generation, config)
    interval = time.monotonic() - renewed
    check(interval < 60 and master.poll() is None, f"same key and generation renew after {interval:.1f} s")
    wait_for(lambda: peer_state(generation, config, installed=True, up=True), "same-generation peer recovery", 20)

    def confirmed():
        current = request(device + "/config", token=user, expected=(200, 409))
        return current if "config_version" in current else None

    restored = wait_for(confirmed, "master has not received the recovered node ACK")
    check(all(restored[k] == config[k] for k in ("device_id", "config_version", "server_public_key", "entry_id",
                                                 "ipv4", "ipv6", "endpoint", "dns_servers")),
          "master confirms the same device and generation without a new connection")
    verify_tunnel(guest, config, restored, "192.0.2.123", reconfigure=False)
    check(node.poll() is None and peer_state(generation, config, installed=True, up=True),
          "original processes and untouched client tunnel recover dual-stack traffic")


def create_forward(admin, user, auth, config):
    entry = "qa-rejoin"
    request("/v1/admin/port-forward/entries", {
        "entry_id": entry, "node_id": auth["node_id"], "name": entry, "public_address": "192.0.2.1",
        "family": "ipv4", "protocols": ["tcp"], "enabled": True,
        "port_ranges": [{"start": 42100, "end": 42100}], "reserved_ports": [],
    }, admin)
    request("/v1/admin/users/qa-user/port-forward-policy", {
        "enabled": True, "max_active_forwards": 1, "allowed_entry_ids": [entry],
        "allowed_protocols": ["tcp"], "allowed_target_ports": [8443], "allowed_families": ["ipv4"],
    }, admin)
    forward = request("/v1/client/port-forwards", {
        "device_id": config["device_id"], "entry_id": entry, "protocols": ["tcp"], "target_port": 8443,
    }, user)
    check(forward["state"] == "active" and forward["target_address"] == str(ipaddress.ip_interface(config["ipv4"]).ip),
          "real node acknowledged the allocated TCP mapping")
    return forward


def gateway_inventory():
    interface, = json.loads(run("ip", "-j", "address", "show", "dev", "pmman-wg"))
    return {address["local"] for address in interface["addr_info"] if address["scope"] == "global"}


def verify_stable_session(root, admin, guest, public, gateways):
    """Span several actual polls. Re-creating the WG peer resets its counters."""
    def traffic():
        row = run("wg", "show", "pmman-wg", "transfer").decode().split()
        if len(row) != 3 or row[0] != public:
            raise AssertionError("unexpected gateway peer while checking continuity")
        return int(row[1]), int(row[2])

    def last_poll():
        summary, = request("/v1/admin/nodes", token=admin)
        return summary["lastSeenAt"]

    journal = root / "version.peer-routes.json"
    initial = journal.stat()
    previous = traffic()
    for _ in range(3):
        before = last_poll()
        wait_for(lambda: last_poll() != before, "missing node poll", 6)
        for family, gateway in zip(("-4", "-6"), gateways):
            guest("ping", family, "-c", "1", "-W", "2", gateway)
        current = traffic()
        if not all(after > prior for prior, after in zip(previous, current)):
            raise AssertionError("live WireGuard traffic was reset on an unchanged node poll")
        previous = current
    final = journal.stat()
    check(os.path.samestat(initial, final) and initial.st_mtime_ns == final.st_mtime_ns,
          "three real polls preserve the same WireGuard session, counters and route journal")


def verify_gateway_handoff(node, admin, path, original):
    """No old address is allocatable until the real gateway has removed it."""
    def status():
        summary, = request("/v1/admin/nodes", token=admin)
        return summary

    previous = set(original["dns_servers"])
    wait_for(lambda: not status().get("pendingGatewayAddresses"), "initial gateway transition ACK")
    check(gateway_inventory() == previous, "initial address change left exactly the requested pair in Linux")
    without_v4 = {**original, "gateway_ipv4": None, "dns_servers": [original["dns_servers"][1]]}
    request(path, {"enabled": True, "network": without_v4}, admin, expected=409)
    check(status()["network"]["gateway_ipv4"] == original["gateway_ipv4"] and gateway_inventory() == previous,
          "clearing a configured address family is rejected without changing the live node")
    request("/v1/admin/users", {"username": "qa-pool-owner", "password": secrets.token_hex(24)}, admin)
    policy_path = "/v1/admin/users/qa-pool-owner/address-policy"

    def assign(families, expected):
        payload = {"revision": request("/v1/admin/address-pools", token=admin)["revision"]}
        for key, gateway in zip(["ipv4", "ipv6"], original["dns_servers"]):
            payload[key] = {"mode": "manual", "address": gateway} if key in families else {"mode": "automatic"}
        request(policy_path, payload, admin, expected=expected)

    target = {**original, "gateway_ipv4": "10.90.0.1/24", "gateway_ipv6": "fd90:1000::1/64",
              "dns_servers": ["10.90.0.1", "fd90:1000::1"]}
    secondary = "10.89.0.99"
    if os.getpid() != 1 or node.pid <= 1 or node.poll() is not None:
        raise RuntimeError("expected the running child node in a private PID namespace")
    fd = os.pidfd_open(node.pid)
    try:
        signal.pidfd_send_signal(fd, signal.SIGSTOP)
        try:
            # A primary deletion can also remove an unrelated secondary on
            # Linux. The node must refuse this operation before it changes any addresses.
            run("ip", "-4", "addr", "add", secondary + "/24", "dev", "pmman-wg")
            changed = request(path, {"enabled": True, "network": target}, admin)
            check(set(changed["pendingGatewayAddresses"]) == previous and gateway_inventory() == previous | {secondary},
                  "the old pair remains reserved while the actual node has not applied the change")
            assign({"ipv4"}, 409)
            assign({"ipv6"}, 409)
            request(path, {"enabled": True, "connectable": True}, admin, expected=409)
            check(set(status()["pendingGatewayAddresses"]) == previous,
                  "neither address is available before the node acknowledges cleanup")
        finally:
            signal.pidfd_send_signal(fd, signal.SIGCONT)
    finally:
        os.close(fd)
    wait_for(lambda: "UP" not in json.loads(run("ip", "-j", "link", "show", "pmman-wg"))[0]["flags"],
             "unsafe IPv4 primary change did not quarantine the gateway")
    check({secondary, original["dns_servers"][0]} <= gateway_inventory()
          and set(status()["pendingGatewayAddresses"]) == previous,
          "gateway refuses a change that could silently remove an unrelated secondary")
    run("ip", "-4", "addr", "del", secondary + "/24", "dev", "pmman-wg")
    wait_for(lambda: not status().get("pendingGatewayAddresses"), "gateway switch ACK")
    check(gateway_inventory() == set(target["dns_servers"]), "both superseded interface addresses were removed")
    assign({"ipv4", "ipv6"}, 200)
    check(True, "both retired gateways are allocatable after the matching node ACK")
    return target, changed["network"]


def verify_rejoin(restart, master, node, env, admin, user, user_password, guest, auth, config):
    node_path = "/v1/admin/nodes/" + auth["node_id"]
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
        dns.bind(("127.0.0.1", 0))
        answer = "192.0.2.124"
        threading.Thread(target=dns_backend, args=(dns, answer), daemon=True).start()
        policy = {
            "gateway_ipv4": "10.89.0.1/24", "gateway_ipv6": "fd89:1000::1/64",
            "dns_servers": ["10.89.0.1", "fd89:1000::1"],
            "pmmandns_upstreams": [f"127.0.0.1:{dns.getsockname()[1]}"],
        }
        # A deployed Windows client holds its gateway routes and DNS for the
        # life of a tunnel. Never repair an old session by reconfiguring it in
        # the test. Drain it and require an actual new master generation.
        original = config
        request(node_path, {"enabled": True, "network": policy}, admin, expected=409)
        check(gateway_inventory() == set(original["dns_servers"]) and
              peer_state(auth, original, installed=True, up=True), "live devices prevent a gateway address change")
        verify_tunnel(guest, original, original, "192.0.2.123", reconfigure=False)
        closed = request(node_path, {"enabled": True, "connectable": False}, admin)
        check(not closed["connectable"], "operator disabled new connections before address migration")
        generation = {"public_key": auth["public_key"], "config_version": original["config_version"]}
        old_heartbeat = "/v1/devices/" + original["device_id"] + "/heartbeat"
        request(old_heartbeat, generation, user, expected=404)
        wait_for(lambda: peer_state(auth, original, installed=False, up=True), "withdraw old network before migration")
        saved = request(node_path, {"enabled": True, "network": policy}, admin)["network"]
        check(all(saved[k] == v for k, v in policy.items()), "master accepted the new dual-stack DNS policy")
        policy, saved = verify_gateway_handoff(node, admin, node_path, policy)
        request(old_heartbeat, generation, user, expected=404)
        request(node_path, {"enabled": True, "connectable": True}, admin)
        wait_for(lambda: request("/v1/client/nodes", token=user), "available only after gateway ACK")
        config = request("/v1/client/connections", auth, user)
        check(config["device_id"] == original["device_id"] and config["config_version"] > generation["config_version"]
              and all(config[k] == policy[k] for k in ("gateway_ipv4", "gateway_ipv6", "dns_servers")),
              "only a new connection receives the new gateways and resolvers")
        request(old_heartbeat, generation, user, expected=409)
        verify_tunnel(guest, config, policy, answer)
        check(peer_state(auth, config, installed=True, up=True), "live peer and both return paths before master loss")
        stop(master)
        # Wait for the kernel fence itself. A rapid restart could reuse a
        # healthy connection and never exercise re-registration.
        wait_for(lambda: peer_state(auth, config, installed=False, up=False), "master loss quarantine", 38)
        check(node.poll() is None, "master loss removes the live peer, routes and rules without restarting the node")
        with restarted_master(master.args[0], restart) as (new_admin, registration):
            request("/v1/admin/users", token=admin, expected=401)
            user = login("qa-user", user_password)

            def reconnect(previous, process):
                registration(204)
                entries = wait_for(lambda: request("/v1/client/nodes", token=user), "node heartbeat after registration")
                check(process.poll() is None and len(entries) == 1 and entries[0]["network"] == saved
                      and entries[0]["entryId"] == auth["entry_id"], "registration preserved the operator network")
                wait_for(lambda: peer_state(auth, previous, installed=False, up=True), "empty link after rejoin")
                current = request("/v1/client/connections", auth, user)
                check(all(previous[k] == current[k] for k in ("device_id", "ipv4", "ipv6", "server_public_key"))
                      and current["config_version"] > previous["config_version"]
                      and all(current[k] == policy[k] for k in ("gateway_ipv4", "gateway_ipv6", "dns_servers"))
                      and peer_state(auth, current, installed=True, up=True),
                      "new authorization restores the exact peer and routes with updated gateways and DNS")
                verify_tunnel(guest, current, policy, answer)
                check(gateway_inventory() == set(policy["dns_servers"]),
                      "re-registration never reinstalls a retired bootstrap address")
                return current

            current = reconnect(config, node)
            forward = create_forward(new_admin, user, auth, current)
            table = "pmman_network_pf_" + hashlib.sha256(auth["node_id"].encode()).hexdigest()[:16]

            def dnat():
                return run("nft", "-n", "list", "chain", "ip", table, "prerouting").decode()

            def allocation_state():
                row, = request("/v1/admin/port-forward/allocations", token=new_admin)
                if row["forward_id"] != forward["forward_id"]:
                    raise AssertionError("unexpected allocation identity")
                return row["state"]

            # Simulate a crash, including the child resolver. SIGTERM would
            # clean up first and leave the replacement with nothing to prove.
            os.killpg(node.pid, signal.SIGKILL)
            node.wait(timeout=5)
            rules = dnat()
            check(node.returncode == -signal.SIGKILL and peer_state(auth, current, installed=True, up=True)
                  and "tcp dport 42100" in rules and f"dnat to {forward['target_address']}:8443" in rules,
                  "node crash leaves kernel peer, both return paths and DNAT installed")
            # Legacy releases installed the old bootstrap before registering.
            # Reproduce those exact residual addresses inside this namespace.
            for family, key in [("-4", "PMMAN_WG_IPV4_ADDRESS"), ("-6", "PMMAN_WG_IPV6_ADDRESS")]:
                run("ip", family, "address", "replace", env[key], "dev", "pmman-wg", "nodad")
            check(set(original["dns_servers"]).issubset(gateway_inventory()),
                  "the old bootstrap addresses are present before the compatibility restart")
            disabled = request(node_path, {"enabled": False}, new_admin)
            check(not disabled["enabled"] and not disabled["healthy"] and allocation_state() == "releasing"
                  and request("/v1/client/nodes", token=user) == [], "offline disablement awaits cleanup ACK")
            with launch(node.args[0], env=env) as replacement:
                registration(401)
                wait_for(lambda: allocation_state() == "released", "disabled node cleanup ACK")
                summary, = request("/v1/admin/nodes", token=new_admin)
                check(replacement.poll() is None and not summary["enabled"] and not summary["healthy"]
                      and summary["lastSeenAt"] != disabled["lastSeenAt"] and summary["network"] == saved
                      and request("/v1/client/nodes", token=user) == []
                      and peer_state(auth, current, installed=False, up=False) and "dnat to" not in dnat(),
                      "disabled restart acknowledges only cleanup and removes retained kernel state")
                enabled = request(node_path, {"enabled": True}, new_admin)
                check(enabled["enabled"] and not enabled["healthy"], "cleanup ACK cannot authorize a re-enabled node")
                final = reconnect(current, replacement)
                check(allocation_state() == "released" and "dnat to" not in dnat(),
                      "reconnection does not restore released forwarding")
                request("/v1/devices/" + final["device_id"] + "/revoke", {"public_key": auth["public_key"]},
                        user, expected=204)
                check(peer_state(auth, final, installed=False, up=True), "fresh revoke removes both return paths")
            check(replacement.returncode == 0 and peer_state(auth, final, installed=False, up=False),
                  "replacement shuts down cleanly with no remaining authorization")


def wireguard(root, master, args, admin, restart=None):
    prefix = "pmman-qa-node"
    login_pw = secrets.token_hex(16)
    request("/v1/admin/users", {"username": "qa-user", "password": login_pw}, admin)
    user = login("qa-user", login_pw)
    request("/v1/admin/users", token=user, expected=403)
    user_password = secrets.token_hex(16)
    request("/v1/auth/password", {"current_password": login_pw, "new_password": user_password},
            user, expected=204)
    request("/v1/client/connections", {"public_key": "invalid"}, user, expected=400)
    check(request("/v1/client/nodes", token=user) == [], "no bundled nodes, role and registration validation")
    for enabled, expected in [(True, "internal,ipv4_global,ipv6_split"), (False, "internal")]:
        request("/v1/admin/users/qa-user/capabilities",
                {"allow_ipv4_global": enabled, "allow_ipv4_split": False, "allow_ipv6_global": False,
                 "allow_ipv6_split": enabled}, admin, expected=204)
        headers = {}
        check(request("/v1/client/nodes", token=user, response_headers=headers) == []
              and headers.get("x-pmman-traffic-modes") == expected and headers.get("cache-control") == "no-store",
              ("grant" if enabled else "revoke") + " refreshes modes on the same session with legacy array body")
    enrollment = request("/v1/admin/nodes", {"node_id": prefix, "name": "QA", "route_table": "58380",
                                              "wireguard_interface": "pmman-wg"}, admin)
    check(request("/v1/client/nodes", token=user) == [], "pending node hidden")
    with launch("unshare", "--net", "--", "sleep", "infinity") as peer, \
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
        wait_for(lambda: os.stat(f"/proc/{peer.pid}/ns/net").st_ino != os.stat("/proc/self/ns/net").st_ino,
                 "separate client namespace")
        guest = links(peer.pid)
        dns.bind(("127.0.0.1", 0))
        threading.Thread(target=dns_backend, args=(dns,), daemon=True).start()
        gateway4, gateway6 = "10.88.0.1", "fd88:1000::1"
        env = dict(os.environ, PMMAN_NODE_ID=prefix, PMMAN_NODE_NAME="QA",
                   PMMAN_MASTER_URL="http://127.0.0.1:18787", PMMAN_NODE_TOKEN=enrollment["node_token"],
                   PMMAN_PROBE_ENDPOINT="192.0.2.1:51939", PMMAN_PROBE_LISTEN="192.0.2.1:51939",
                   PMMAN_WG_INTERFACE="pmman-wg", PMMAN_WG_ENDPOINT="192.0.2.1:51909",
                   PMMAN_WG_IPV4_ADDRESS=gateway4 + "/24", PMMAN_WG_IPV6_ADDRESS=gateway6 + "/64",
                   PMMAN_WG_PRIVATE_KEY_FILE=str(root / "private.key"), PMMAN_ROUTE_TABLE="58380",
                   PMMAN_NODE_VERSION_FILE=str(root / "version"), PMMAN_SERVICE_NAME=prefix,
                   PMMAN_DNS_UPSTREAMS=f"127.0.0.1:{dns.getsockname()[1]}", PMMAN_PORT_FORWARD_SCOPE="node")
        if restart:
            # Keep the original DNS addresses explicit in the bootstrap. A
            # mutated gateway mixed with these addresses is an invalid policy.
            env.update(PMMAN_DNS_IPV4=gateway4, PMMAN_DNS_IPV6=gateway6,
                       PMMAN_PORT_FORWARD_INGRESS_ROUTES=json.dumps([{
                           "listen_address": "192.0.2.1", "local_address": "192.0.2.1",
                           "interface": "pmman-qa", "gateway": None,
                       }]))
        with launch(args.node, env=env) as node:
            def available():
                if node.poll() is not None:
                    raise RuntimeError(f"node exited with {node.returncode}")
                return request("/v1/client/nodes", token=user)
            nodes = wait_for(available, "registration or node heartbeat")
            check(len(nodes) == 1, "registered one healthy access entry")
            minimal = request("/v1/client/nodes", token=user, headers={"x-pmman-network-view": "compact-v1"})
            # lastSeenAt may advance between these two independent requests.
            def stable(row):
                return {key: value for key, value in row.items() if key not in ("lastSeenAt", "network")}
            check(len(minimal) == 1 and stable(minimal[0]) == stable(nodes[0]) and "network" not in minimal[0]
                  and "network" in nodes[0], "compact and legacy node entries agree")
            check((root / "private.key").stat().st_mode & 0o777 == 0o600, "owner-only key")
            nonce = b"PMMPING1" + secrets.token_bytes(16)
            reply = guest(sys.executable, "-c", "import socket,sys; s=socket.socket(2,2); s.settimeout(2); "
                          "s.connect(('192.0.2.1',51939)); s.send(sys.stdin.buffer.read()); "
                          "sys.stdout.buffer.write(s.recv(1024))", data=nonce)
            check(reply == nonce, "UDP challenge returned over the separate underlay")
            private = guest("wg", "genkey")
            public = guest("wg", "pubkey", data=private).decode().strip()
            entry = nodes[0].get("entryId") or nodes[0].get("entry_id") or nodes[0].get("nodeId")
            check(bool(entry), "new client entry ID is present")
            auth = {"node_id": prefix, "entry_id": entry, "public_key": public, "ipv4_mode": "internal",
                    "ipv6_mode": "internal", "split_route_source": "client_builtin_v1"}
            request("/v1/client/connections", auth, user, expected=503)
            rules = geosite(admin)
            check(request("/v1/client/geosite?version=qa-1", token=user) == rules, "authenticated GeoSite readback")
            request("/v1/client/connections", {**auth, "ipv4_mode": "global"}, user, expected=403)
            config = request("/v1/client/connections", auth, user)
            check(config["server_public_key"] == run("wg", "show", "pmman-wg", "public-key").decode().strip()
                  and config["endpoint"] == "192.0.2.1:51909", "master returns exact installed node identity")
            guest("ip", "link", "add", "pmman-client", "type", "wireguard")
            guest("wg", "set", "pmman-client", "private-key", "/dev/stdin", "peer",
                  config["server_public_key"], "endpoint", config["endpoint"], "allowed-ips",
                  f"{gateway4}/32,{gateway6}/128", data=private)
            guest("ip", "link", "set", "pmman-client", "up")
            for family, key, gateway in [("-4", "ipv4", gateway4), ("-6", "ipv6", gateway6)]:
                address = str(ipaddress.ip_interface(config[key]).ip)
                guest("ip", family, "address", "add", config[key], "dev", "pmman-client", "nodad")
                guest("ip", family, "route", "replace", gateway, "dev", "pmman-client")
                table = run("ip", "-j", family, "route", "show", "table", "58380")
                check(any(r["dst"] == address and r["dev"] == "pmman-wg" for r in json.loads(table)),
                      key + " dedicated return route")
                guest("ping", family, "-c", "2", "-i", "0.2", "-W", "2", gateway)
                guest(sys.executable, "-c", QUERY, gateway)
                check(True, key + " ping and DNS over actual WireGuard")
            for line, key in [(run("wg", "show", "pmman-wg", "latest-handshakes"), public),
                              (guest("wg", "show", "pmman-client", "latest-handshakes"), config["server_public_key"])]:
                pair = line.decode().strip().split()
                check(len(pair) == 2 and pair[0] == key and 0 < int(pair[1]) <= time.time() < int(pair[1]) + 30,
                      "fresh handshake for the exact peer")
            device = "/v1/devices/" + config["device_id"]
            config_again = request(device + "/config", token=user)
            check(config_again["config_version"] == config["config_version"], "configuration readback")
            generation = {"public_key": public, "config_version": config["config_version"]}
            request(device + "/heartbeat", {**generation, "config_version": 0}, user, expected=409)
            request(device + "/heartbeat", generation, user, expected=204)
            check(True, "stale heartbeat rejected and current generation renewed")
            verify_stable_session(root, admin, guest, public, [gateway4, gateway6])
            if restart:
                verify_rejoin(restart, master, node, env, admin, user, user_password, guest, auth, config)
            elif args.expire:
                stop(master)
                t0 = time.monotonic()
                wait_for(lambda: not run("wg", "show", "pmman-wg", "peers"), "expired peer cleanup", 38)
                check(time.monotonic() - t0 <= 36, "master loss fences the authorized peer")
            else:
                if args.pause:
                    verify_pause(master, node, admin, user, guest, generation, config)
                request(device + "/revoke", {"public_key": public}, user, expected=204)
                check(not run("wg", "show", "pmman-wg", "peers"), "confirmed revoke removes installed peer")
                if args.pause:
                    check(peer_state(auth, config, installed=False, up=True), "final revoke clears both return paths")
            for family in ("-4", "-6"):
                wait_for(lambda: not run("ip", family, "rule", "show", "pref", "10000"),
                         f"{family} cleanup")
            check(True, "both return policies removed")
        check("UP" not in json.loads(run("ip", "-j", "link", "show", "pmman-wg"))[0]["flags"],
              "node shutdown leaves its link quarantined")


def execute(args):
    network = os.stat("/proc/self/ns/net").st_ino
    if os.getpid() != 1 or args.host_net is None or network == args.host_net or network != args.isolated_net:
        raise RuntimeError("refusing the host network")
    if [name for _, name in socket.if_nameindex()] != ["lo"]:
        raise RuntimeError("expected an empty PostgreSQL network namespace")
    with tempfile.TemporaryDirectory(prefix="pmman-accept-") as tmp:
        root = Path(tmp)
        password = secrets.token_hex(24)
        env = dict(os.environ, PMMAN_DATABASE_URL="postgres://postgres:" + os.environ["POSTGRES_PASSWORD"]
                   + "@127.0.0.1:5432/pmman_qa", PMMAN_MASTER_LISTEN="127.0.0.1:18787", PMMAN_ADMIN_PASSWORD=password)
        for key in ["CLIENT_RELEASE", "NODE_RESOURCE", "GEOSITE", "DIAGNOSTIC"]:
            (root / key).mkdir()
            env[f"PMMAN_{key}_DIR"] = str(root / key)
        del env["POSTGRES_PASSWORD"]
        del os.environ["POSTGRES_PASSWORD"]
        with launch(args.master, env=env) as master:
            wait_for(lambda: request("/healthz") == b"ok", "master startup")
            print("version", request("/v1/version")["version"], flush=True)
            admin = login("admin", password)
            request("/v1/admin/users", token=admin, expected=403)
            admin_password = secrets.token_hex(24)
            request("/v1/auth/password", {"current_password": password, "new_password": admin_password},
                    admin, expected=204)
            check(len(request("/v1/admin/users", token=admin)) == 1, "first-login gate and isolated PostgreSQL")
            if args.bench:
                benchmark(admin, args.rounds, args.count, args.workers)
                if args.policy_users:
                    benchmark_policies(admin, args.rounds, args.policy_users)
                if args.directory_routes:
                    benchmark_directory(admin, args.rounds, args.directory_routes)
            else:
                restart = (env, admin_password) if args.rejoin else None
                wireguard(root, master, args, admin, restart)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--master", type=Path, required=True)
    parser.add_argument("--node", type=Path)
    parser.add_argument("--image", default="postgres:16-alpine")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--bench", action="store_true")
    mode.add_argument("--expire", action="store_true")
    mode.add_argument("--pause", action="store_true", help="pause the isolated master for 40 s and recover in place")
    mode.add_argument("--rejoin", action="store_true", help="restart master and disabled node with live kernel state")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--count", type=int, default=24)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--policy-users", type=int, default=0, help="also time policy collection for N new members")
    parser.add_argument("--directory-routes", type=int, default=0,
                        help="also time two access entries with N legacy routes per family")
    parser.add_argument("--isolated-net", type=int, help=argparse.SUPPRESS)
    parser.add_argument("--host-net", type=int, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not args.master.is_file() or not args.bench and not (args.node and args.node.is_file()):
        parser.error("supply release binaries, or --bench with --master")
    if not 0 <= args.policy_users <= 128 or (args.policy_users and not args.bench):
        parser.error("--policy-users requires --bench and a value from 0 to 128")
    if not 0 <= args.directory_routes <= 100_000 or (args.directory_routes and not args.bench):
        parser.error("--directory-routes requires --bench and a value from 0 to 100000")
    if args.isolated_net:
        def interrupted(_signum, _frame):
            raise RuntimeError("isolated test interrupted or timed out")

        signal.signal(signal.SIGALRM, interrupted)
        signal.signal(signal.SIGTERM, interrupted)
        signal.alarm(235)
        try:
            execute(args)
        finally:
            signal.alarm(0)
        return
    if os.geteuid() or not (1 <= args.workers <= 32 and 1 <= args.rounds <= 20 and 1 <= args.count <= 1000):
        parser.error("requires local Linux root and bounded benchmark inputs")
    image = args.image
    if not re.fullmatch(r"postgres:16(?:\.\d+)?-alpine(?:\d+\.\d+)?(?:@sha256:[0-9a-f]{64})?", image):
        parser.error("expected a PostgreSQL 16 image")
    name = "pmman-qa-" + secrets.token_hex(8)
    env = {key: os.environ[key] for key in ("PATH", "HOME", "LC_ALL", "LANG") if key in os.environ}
    env["POSTGRES_PASSWORD"] = secrets.token_hex(32)
    # Force the local daemon even if the caller uses a remote Docker context.
    docker = ["docker", "--host", "unix:///var/run/docker.sock"]
    container = subprocess.check_output(
        [*docker, "create", "--pull=never", "--name", name, "--network", "none",
         "--tmpfs", "/var/lib/postgresql/data:size=256m", "-e", "POSTGRES_PASSWORD", "-e", "POSTGRES_DB=pmman_qa",
         image, "-c", "shared_buffers=24MB"], env=env, text=True, timeout=30).strip()
    if not re.fullmatch("[0-9a-f]{64}", container):
        raise RuntimeError("missing temporary PostgreSQL container ID")
    try:
        run(*docker, "start", container, timeout=30)
        wait_for(lambda: subprocess.run([*docker, "exec", container, "pg_isready", "-U", "postgres",
                                         "-h", "127.0.0.1", "-d", "pmman_qa"], capture_output=True,
                                         timeout=5).returncode == 0, "temporary PostgreSQL startup", 45)
        pid = int(run(*docker, "inspect", "-f", "{{.State.Pid}}", container))
        namespace = os.stat(f"/proc/{pid}/ns/net").st_ino
        host = os.stat("/proc/self/ns/net").st_ino
        if namespace == host:
            raise RuntimeError("PostgreSQL shares the host network")
        # The private PID namespace catches descendants even if the inner test
        # exits abruptly. The outside owner also removes any abandoned material.
        with tempfile.TemporaryDirectory(prefix="pmman-qa-owner-") as owner:
            env["TMPDIR"] = owner
            subprocess.run(["nsenter", "-t", str(pid), "-n", "--", "unshare", "--pid", "--fork",
                            "--kill-child=SIGKILL", "--mount-proc", "--", sys.executable, *sys.argv,
                            "--host-net", str(host), "--isolated-net", str(namespace)],
                           env=env, check=True, timeout=310)
    finally:
        run(*docker, "rm", "-f", "-v", container, timeout=30)



if __name__ == "__main__":
    main()
