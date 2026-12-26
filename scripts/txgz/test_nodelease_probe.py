"""Safety checks for the production-free replacement of the old remote pause.

Every signal, network observation, clock and process is a test double. The same
implementation runs with real child processes inside isolated_linux.py --pause.
"""
from contextlib import ExitStack
import json
from pathlib import Path
import signal
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "qa"))
import isolated_linux as probe

GENERATION = {"public_key": "fixture-key", "config_version": 8}
CONFIG = {
    "device_id": "fixture-device", "config_version": 8, "server_public_key": "fixture-gateway",
    "entry_id": "fixture-entry", "ipv4": "10.88.0.10/32", "ipv6": "fd88:1000::a/128",
    "dns_servers": ["10.88.0.1", "fd88:1000::1"], "endpoint": "192.0.2.1:51820",
}
ACTIVE = [{**GENERATION, "device_id": CONFIG["device_id"], "status": "active"}]


class LeaseProbeTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.now = 100.0
        self.master = Mock(pid=8)
        self.node = Mock(pid=9)
        self.master.poll.return_value = self.node.poll.return_value = None
        self.getpid = stack.enter_context(patch.object(probe.os, "getpid", return_value=1))
        self.open = stack.enter_context(patch.object(probe.os, "pidfd_open", return_value=11))
        self.send = stack.enter_context(patch.object(probe.signal, "pidfd_send_signal"))
        self.close = stack.enter_context(patch.object(probe.os, "close"))
        stack.enter_context(patch.object(probe.time, "monotonic", side_effect=lambda: self.now))
        stack.enter_context(patch.object(probe.time, "sleep", side_effect=self.sleep))
        self.request = stack.enter_context(patch.object(probe, "request", side_effect=self.respond))
        self.traffic = stack.enter_context(patch.object(probe, "verify_tunnel"))
        self.observe = stack.enter_context(patch.object(probe, "peer_state", return_value=True))

    def sleep(self, seconds):
        self.now += seconds

    def respond(self, path, *args, **kwargs):
        if path == "/v1/admin/devices":
            return ACTIVE
        if path == "/v1/devices/fixture-device/config":
            return CONFIG
        self.assertEqual(path, "/v1/devices/fixture-device/heartbeat")
        self.assertEqual(args[0], GENERATION)
        self.assertEqual(kwargs["expected"], 204)

    def pause(self):
        probe.verify_pause(self.master, self.node, object(), object(), object(), GENERATION, CONFIG)

    def resumed(self):
        self.open.assert_called_once_with(self.master.pid)
        self.assertEqual([entry.args for entry in self.send.call_args_list],
                         [(11, signal.SIGSTOP), (11, signal.SIGCONT)])
        self.close.assert_called_once_with(11)

    def test_bounded_pause_resumes_exact_process_after_real_assertions(self):
        self.pause()
        self.resumed()
        self.assertEqual(self.now, 140)
        self.assertEqual([c.kwargs["installed"] for c in self.observe.call_args_list],
                         [True, True, False, False, True, True])
        self.traffic.assert_called_once()
        self.assertFalse(self.traffic.call_args.kwargs["reconfigure"])

    def test_command_timeout_or_assertion_interrupt_always_resumes_master(self):
        for error in (TimeoutError("observation"), RuntimeError("termination")):
            with self.subTest(error=type(error)):
                self.observe.side_effect = [True, error]
                self.send.reset_mock()
                self.open.reset_mock()
                self.close.reset_mock()
                with self.assertRaises(type(error)):
                    self.pause()
                self.resumed()

    def test_other_active_lease_prevents_any_pause(self):
        for active in ([], ACTIVE + ACTIVE, [{**ACTIVE[0], "public_key": "other"}],
                       [{**ACTIVE[0], "config_version": 9}]):
            self.request.side_effect = [active]
            with self.assertRaisesRegex(RuntimeError, "another lease"):
                self.pause()
        self.open.assert_not_called()
        self.send.assert_not_called()

    def test_changed_generation_during_preflight_is_not_paused(self):
        self.request.side_effect = [ACTIVE, None, [{**ACTIVE[0], "config_version": 9}]]
        with self.assertRaisesRegex(RuntimeError, "another lease"):
            self.pause()
        self.send.assert_not_called()
        self.close.assert_called_once_with(11)

    def test_other_kernel_peer_prevents_any_pause(self):
        self.observe.return_value = False
        with self.assertRaises(RuntimeError):
            self.pause()
        self.open.assert_not_called()
        self.send.assert_not_called()

    def test_unrelated_process_is_rejected_before_api_or_signals(self):
        self.getpid.return_value = 25
        with self.assertRaisesRegex(RuntimeError, "private PID"):
            self.pause()
        self.getpid.return_value = 1
        self.node.pid = self.master.pid
        with self.assertRaisesRegex(RuntimeError, "distinct"):
            self.pause()
        self.request.assert_not_called()
        self.open.assert_not_called()

    def test_client_lease_renews_before_and_after_pause_without_re_registration(self):
        self.pause()
        self.resumed()
        paths = [call.args[0] for call in self.request.call_args_list]
        self.assertEqual(paths.count("/v1/devices/fixture-device/heartbeat"), 2)
        self.assertNotIn("/v1/client/connections", paths)

    def test_unchanged_live_peer_after_expiry_fails_and_resumes(self):
        self.observe.side_effect = lambda *args, **kwargs: kwargs["installed"]
        with self.assertRaises(TimeoutError):
            self.pause()
        self.resumed()
        self.traffic.assert_not_called()


class KernelObservationTests(unittest.TestCase):
    def observe(self, *, dev="pmman-wg", peers="fixture-key", dst="10.88.0.10", installed=True):
        def read(*args):
            self.assertNotIn("dump", args)
            if args[0] == "wg":
                self.assertEqual(args[1:], ("show", "pmman-wg", "peers"))
                return peers.encode()
            if "link" in args:
                self.assertEqual(args[-1], "pmman-wg")
                return json.dumps([{"flags": ["UP"] if installed else []}]).encode()
            target = dst if "-4" in args else "fd88:1000::a"
            return json.dumps([{"table": 58380, "dst": target, "dev": dev}]).encode()
        with patch.object(probe, "run", side_effect=read):
            return probe.peer_state(GENERATION, CONFIG, installed=installed, up=installed)

    def test_route_assertions_match_owned_host_routes_and_interface(self):
        self.assertTrue(self.observe())
        self.assertFalse(self.observe(dev="wg0"))
        self.assertFalse(self.observe(dst="10.88.0.0/24"))
        self.assertFalse(self.observe(peers="fixture-key other-peer"))
        self.assertFalse(self.observe(installed=False, peers=""))

    def test_observation_mode_never_authenticates_or_pauses(self):
        with patch.object(probe, "request") as request, patch.object(probe.signal, "pidfd_send_signal") as send:
            self.assertTrue(self.observe())
            request.assert_not_called()
            send.assert_not_called()


if __name__ == "__main__":
    unittest.main()
