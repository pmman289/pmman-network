"""Read-only public gateway evidence, executed through the txgz SSH profile."""
import ipaddress
import json
import os
import subprocess
import sys
import time


def read(*args, missing_table=False):
    result = subprocess.run(
        args, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=3,
        env={**os.environ, "LC_ALL": "C"},
    )
    if missing_table and result.returncode == 2 and "FIB table does not exist" in result.stderr:
        return "[]"
    result.check_returncode()
    return result.stdout


def routes(node, family):
    rows = json.loads(read("ip", "-j", f"-{family}", "route", "show", "table",
                           str(node["route_table"]), missing_table=True))
    if not isinstance(rows, list):
        raise ValueError("No route evidence")
    hosts = set()
    for row in rows:
        if row.get("dev") != node["interface"] or row.get("dst") == "default":
            continue
        prefix = ipaddress.ip_network(row["dst"], strict=False)
        if prefix.version == family and prefix.prefixlen == prefix.max_prefixlen:
            hosts.add(prefix.network_address)
    return hosts


def observe(node, sessions):
    interface = node["interface"]
    if read("wg", "show", interface, "public-key").strip() != node["public_key"]:
        raise ValueError("Unexpected gateway")
    peers = {}
    for line in read("wg", "show", interface, "latest-handshakes").splitlines():
        key, timestamp = line.split()
        if key in peers or int(timestamp) < 0:
            raise ValueError("Invalid peer observation")
        peers[key] = int(timestamp)
    ipv4, ipv6 = routes(node, 4), routes(node, 6)
    # Only this group's exact public keys and host route flags leave the node.
    return {
        "id": node["id"],
        "sessions": [
            {
                "key": lease["public_key"],
                "handshake": peers.get(lease["public_key"]),
                "route4": ipaddress.ip_interface(lease["ipv4"]).ip in ipv4,
                "route6": ipaddress.ip_interface(lease["ipv6"]).ip in ipv6,
            }
            for lease in sessions
        ],
    }


if __name__ == "__main__":
    request = json.load(sys.stdin)
    nodes = [observe(node, request["sessions"]) for node in request["nodes"]]
    print(json.dumps({"unix": int(time.time()), "nodes": nodes}, separators=(",", ":")))
