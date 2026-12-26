"""Offline policy tests. The opt-in WSL integration uses a private netns."""

import io
import os
import subprocess
import sys
from pathlib import Path
import socket
import unittest
from contextlib import redirect_stderr
from types import SimpleNamespace

import rate_probe

CHALLENGE = b"13579bdf" * 4
SIZE = 65539  # exercise both a full block and the short final write


class MemoryRequest:
    def __init__(self, request: bytes):
        self.request = io.BytesIO(request)
        self.reply = io.BytesIO()

    def settimeout(self, seconds):
        self.timeout = seconds

    def makefile(self, mode, _buffering):
        assert mode == "rb"
        return self.request

    def sendall(self, data):
        self.reply.write(data)


def exchange(upload=False, *, path=None, body=None, extra=b"", challenge=CHALLENGE, family=None):
    method = "POST" if upload else "GET"
    path = path or ("/upload" if upload else "/download")
    headers = f"{method} {path} HTTP/1.1\r\nHost: fixture\r\n".encode()
    headers += b"X-Pmman-Request: " + challenge + b"\r\n" + extra
    if upload:
        headers += f"Content-Length: {SIZE}\r\n".encode()
    request = MemoryRequest(headers + b"\r\n" + (bytes(SIZE * upload) if body is None else body))
    server = SimpleNamespace(payload_size=SIZE, address_family=family or (socket.AF_INET6 if upload else socket.AF_INET))
    rate_probe.Handler(request, None, server)
    return request.reply.getvalue().split(b"\r\n\r\n", 1)


class TestProbe(unittest.TestCase):
    def test_addresses_and_bounds(self):
        base = ["--ipv4", "10.77.0.4", "--ipv6", "fd77::4"]
        args = rate_probe.arguments(base)
        self.assertEqual((args.port, args.size, args.duration), (18081, 8388608, 900))
        for invalid in [
            ["--ipv4", "0.0.0.0"], ["--ipv4", "127.0.0.1"], ["--ipv4", "172.32.1.1"],
            ["--ipv6", "::1"], ["--ipv6", "fd88::1%lo"], ["--ipv6", "2001:db8::1"],
            ["--port", "80"], ["--port", "65536"], ["--size", "0"], ["--size", "16777217"],
            ["--duration", "-1"], ["--duration", "3601"], ["--pid-file", "/tmp/not-used"],
        ]:
            with self.subTest(invalid=invalid), self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                rate_probe.arguments(base + invalid)

    def test_ipv4_download_and_ipv6_drain(self):
        for upload in [False, True]:
            headers, payload = exchange(upload)
            self.assertTrue(headers.startswith(b"HTTP/1.0 200 "))
            self.assertIn(b"X-Pmman-Request: " + CHALLENGE, headers)
            self.assertIn(b"X-Pmman-Bytes: 65539", headers)
            self.assertIn(b"Content-Length: " + (b"0" if upload else b"65539"), headers)
            self.assertEqual(payload, b"" if upload else bytes(SIZE))

    def test_incomplete_ambiguous_or_unexpected_request_is_never_acknowledged(self):
        for kwargs in [
            {"upload": True, "body": bytes(SIZE - 1)}, {"upload": True, "extra": b"Content-Length: 65539\r\n"},
            {"path": "/other"}, {"family": socket.AF_INET6}, {"upload": True, "family": socket.AF_INET},
            {"extra": b"Transfer-Encoding: chunked\r\n"}, {"extra": b"Authorization: test\r\n"},
            {"extra": b"X-Pmman-Request: " + CHALLENGE + b"\r\n"}, {"challenge": b""},
        ]:
            with self.subTest(fields=list(kwargs)):
                headers, _ = exchange(**kwargs)
                self.assertTrue(headers.startswith(b"HTTP/1.0 400 "))
                self.assertNotIn(b"X-Pmman-Bytes", headers)


@unittest.skipUnless(os.environ.get("PMMAN_RUN_RATE_NETNS") == "1", "requires a private WSL network namespace")
class IsolatedProbeTests(unittest.TestCase):
    def test_live_ipv4_download_ipv6_upload_and_wrong_family(self):
        if sys.platform != "linux" or "microsoft" not in os.uname().release.lower() or os.geteuid() != 0:
            self.fail("Use only local WSL with network namespace support")
        env = {"PATH": "/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "LANG": "C.UTF-8"}
        args = ["unshare", "--net", "--pid", "--fork", "--kill-child=SIGKILL", "--mount-proc", "--",
                sys.executable, "-B", "-c", LIVE, str(os.stat("/proc/self/ns/net").st_ino),
                str(Path(rate_probe.__file__).resolve())]
        subprocess.run(args, env=env, check=True, timeout=30)


LIVE = r"""
import http.client
import os
import secrets
import socket
import subprocess
import sys

if (os.getpid() != 1 or os.stat("/proc/self/ns/net").st_ino == int(sys.argv[1])
        or [name for _, name in socket.if_nameindex()] != ["lo"]):
    raise RuntimeError("refusing the host network")
ipv4, ipv6, size = "10.203.47.1", "fdab:3400::1", 1048576
subprocess.run(["ip","link","set","lo","up"],check=True)
subprocess.run(["ip","addr","add",ipv4+"/32","dev","lo"],check=True)
subprocess.run(["ip","-6","addr","add",ipv6+"/128","dev","lo","nodad"],check=True)
command = [sys.executable,"-B",sys.argv[2],"--ipv4",ipv4,"--ipv6",ipv6,"--duration","20","--size",str(size)]
with subprocess.Popen(command, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL) as process:
    try:
        if process.stdout.readline().strip() != b"rate_probe=ready":
            raise RuntimeError("probe did not bind both addresses")
        for address, upload, expected in [(ipv4,False,200), (ipv6,True,200), (ipv6,False,400)]:
            conn = http.client.HTTPConnection(address,18081,timeout=4)
            try:
                request_id = secrets.token_hex(16)
                conn.request("POST" if upload else "GET","/upload" if upload else "/download",
                             bytes(size) if upload else None,headers={"X-Pmman-Request":request_id})
                reply = conn.getresponse()
                data = reply.read(size+1)
                if reply.status != expected:
                    raise RuntimeError("unexpected response status")
                if expected == 200 and (reply.getheader("X-Pmman-Request") != request_id
                                        or reply.getheader("X-Pmman-Bytes") != str(size)
                                        or data != (b"" if upload else bytes(size))):
                    raise RuntimeError("incorrect payload or acknowledgement")
            finally:
                conn.close()
    finally:
        process.terminate()
        process.wait(timeout=3)
    if process.returncode:
        raise RuntimeError("probe failed to shut down")
"""


if __name__ == "__main__":
    unittest.main()
