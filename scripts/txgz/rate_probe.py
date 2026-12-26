"""Bounded dual-stack business fixture for an isolated rate acceptance lab.

Start on a dedicated in-tunnel host, never a node or master. The two samples
are sequential. No SSH, credentials, files or management endpoints are used.
"""

from __future__ import annotations

import argparse
import http.server
import ipaddress
import re
import selectors
import signal
import socket
import socketserver
import sys
from contextlib import ExitStack

MIB = 1 << 20
BLOCK = bytes(64 * 1024)
PRIVATE_V4 = tuple(map(ipaddress.ip_network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))
PRIVATE_V6 = ipaddress.ip_network("fc00::/7")


def arguments(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipv4", required=True, type=ipaddress.IPv4Address)
    parser.add_argument("--ipv6", required=True, type=ipaddress.IPv6Address)
    parser.add_argument("--port", type=int, default=18081)
    parser.add_argument("--size", type=int, default=8 * MIB)
    parser.add_argument("--duration", type=int, default=900, help="Lifetime in seconds")
    args = parser.parse_args(argv)
    if not any(args.ipv4 in subnet for subnet in PRIVATE_V4) or args.ipv6 not in PRIVATE_V6 or args.ipv6.scope_id:
        parser.error("use dedicated RFC 1918 and ULA addresses")
    if not 1024 <= args.port <= 65535 or not MIB <= args.size <= 16 * MIB or not 1 <= args.duration <= 3600:
        parser.error("expected port 1024..65535, size 1..16 MiB and duration 1..3600 seconds")
    return args


class Handler(http.server.BaseHTTPRequestHandler):
    server_version = "PMManRateProbe/2"
    sys_version = ""
    timeout = 30

    def _check(self, upload: bool) -> bool:
        expected_path = "/upload" if upload else "/download"
        expected_family = socket.AF_INET6 if upload else socket.AF_INET
        lengths = [str(self.server.payload_size)] if upload else []
        challenges = self.headers.get_all("X-Pmman-Request", [])
        if (
            self.path != expected_path
            or self.server.address_family != expected_family
            or self.headers.get_all("Content-Length", []) != lengths
            or any(name in self.headers for name in ("Transfer-Encoding", "Expect", "Authorization", "Cookie"))
            or len(challenges) != 1
            or not re.fullmatch("[a-f0-9]{32}", challenges[0])
        ):
            self.send_error(400)
            return False
        return True

    def _response(self, length: int) -> None:
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(length))
        self.send_header("X-Pmman-Request", self.headers["X-Pmman-Request"])
        self.send_header("X-Pmman-Bytes", str(self.server.payload_size))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802 - stdlib handler API
        if not self._check(upload=False):
            return
        remaining = self.server.payload_size
        self._response(remaining)
        while remaining:
            part = BLOCK[:remaining]
            self.wfile.write(part)
            remaining -= len(part)

    def do_POST(self) -> None:  # noqa: N802 - stdlib handler API
        if not self._check(upload=True):
            return
        remaining = self.server.payload_size
        while remaining:
            data = self.rfile.read(min(len(BLOCK), remaining))
            if not data:
                self.send_error(400)
                return
            remaining -= len(data)
        # Only the complete, exact-length upload earns an acknowledgement.
        self._response(0)

    def log_message(self, *_args: object) -> None:
        # Never log raw request lines, headers or addresses.
        return


class ProbeServer(socketserver.TCPServer):
    allow_reuse_address = True
    request_queue_size = 2

    def __init__(self, address: str, port: int, size: int):
        self.payload_size = size
        self.address_family = socket.AF_INET6 if ":" in address else socket.AF_INET
        super().__init__((address, port), Handler)

    def handle_error(self, request: socket.socket, client_address: tuple) -> None:
        print("rate_probe_request=failed", file=sys.stderr, flush=True)


def stop(_signum: int, _frame: object) -> None:
    # Interrupt even a stalled request. ExitStack closes both listeners.
    raise SystemExit(0)


def main() -> None:
    args = arguments()
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGALRM):
        signal.signal(sig, stop)
    signal.alarm(args.duration)
    with ExitStack() as stack:
        selector = stack.enter_context(selectors.DefaultSelector())
        for ip in (args.ipv4, args.ipv6):
            server = stack.enter_context(ProbeServer(str(ip), args.port, args.size))
            selector.register(server, selectors.EVENT_READ)
        print("rate_probe=ready", flush=True)
        # One request at a time bounds both memory and concurrency.
        while True:
            for key, _ in selector.select():
                key.fileobj.handle_request()


if __name__ == "__main__":
    main()
