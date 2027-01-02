"""Synthetic owner-form configuration fixtures; no PBX, network, Dot or real phone."""
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import test_voice_engine_fast_agent as fixtures
from universal_userio.voice import agentcall_dot as dot
from universal_userio.voice import phone_dot_routes as routes
from universal_userio.voice.agentcall_bridge import controller as control

FIRST = "12025550123"
SECOND = "12025550124"
UNKNOWN = "12025550125"
REGISTRY = "First First 192.0.2.1:9092:9096; Second Second 192.0.2.2:9192:9196"
PCM = b'\xe8\x03' * 30000


class PhoneDotRouteConfiguration(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.mapping = Path(self.tmp.name) / "named-dot-map"
        self.switch = Path(self.tmp.name) / "incoming-dot"
        self.switch.write_text("First\n")
        env = patch.dict(os.environ, {
            "AGENTCALL_DOTS": REGISTRY,
            "AGENTCALL_DOT_SWITCH": str(self.switch),
            "AGENTCALL_PHONE_DOT_MAP": str(self.mapping),
            "AGENTCALL_OUTBOUND_TARGET": "+" + FIRST,
        }, clear=True)
        env.start()
        self.addCleanup(env.stop)

    def test_save_reads_back_and_preserves_primary_and_unknown_runtime_behavior(self):
        saved = routes.save_phone_dot_routes([{"caller": SECOND, "dot": "Second"}])
        self.assertEqual(self.mapping.read_text(), f"{SECOND} Second\n")
        self.assertEqual(stat.S_IMODE(self.mapping.stat().st_mode), 0o600)
        self.assertEqual(saved, {
            "configured": True,
            "routes": [{"caller": SECOND, "dot": "Second"}],
            "registered_dots": ["First", "Second"],
            "primary_dot": "First",
        })
        self.assertEqual(routes.load_phone_dot_routes(), saved)
        self.assertEqual(dot.phone_dot().name, "First")
        self.assertEqual(dot.named_phone_dot(SECOND).name, "Second")
        self.assertIsNone(dot.named_phone_dot(UNKNOWN))
        self.assertIsNone(dot.named_phone_dot(FIRST))
        self.assertEqual(routes.save_phone_dot_routes([])["routes"], [])
        self.assertEqual(self.mapping.read_text(), "")
        self.assertIsNone(dot.named_phone_dot(SECOND))

    def test_invalid_values_and_errors_do_not_change_existing_file(self):
        self.mapping.write_text(f"{SECOND} Second\n")
        before = self.mapping.read_bytes()
        bad_payloads = [
            None, "not-a-list", [{"caller": SECOND}], [{"caller": SECOND, "dot": "Second", "extra": 1}],
            [{"caller": "+" + SECOND, "dot": "Second"}],
            [{"caller": "82025550124", "dot": "Second"}],
            [{"caller": "02025550124", "dot": "Second"}],
            [{"caller": "1202555", "dot": "Second"}],
            [{"caller": SECOND, "dot": "on"}],
            [{"caller": SECOND, "dot": "Missing"}],
            [{"caller": SECOND, "dot": "First"}],
            [{"caller": SECOND, "dot": "Second"}, {"caller": SECOND, "dot": "Second"}],
            [{"caller": SECOND, "dot": "Second"}, {"caller": UNKNOWN, "dot": "Second"}],
            [{"caller": SECOND, "dot": "Second"}, {"caller": UNKNOWN, "dot": "First"}],
        ]
        for payload in bad_payloads:
            with self.assertRaises(routes.PhoneDotRouteError) as caught:
                routes.save_phone_dot_routes(payload)
            self.assertEqual(str(caught.exception), routes.INVALID)
            self.assertEqual(self.mapping.read_bytes(), before)
            self.assertEqual(routes.load_phone_dot_routes()["routes"],
                             [{"caller": SECOND, "dot": "Second"}])

    def test_endpoint_collision_and_corrupt_active_file_are_refused(self):
        self.mapping.write_text(f"{SECOND} Second\n")
        with patch.dict(os.environ, {"AGENTCALL_DOTS": REGISTRY + "; Conflict Conflict 192.0.2.2:9192:9397"}):
            with self.assertRaisesRegex(routes.PhoneDotRouteError, routes.INVALID):
                routes.save_phone_dot_routes([{"caller": SECOND, "dot": "Second"}])
        self.assertEqual(self.mapping.read_text(), f"{SECOND} Second\n")
        self.mapping.write_text(f"{SECOND} Missing\n")
        with self.assertRaisesRegex(routes.PhoneDotRouteError, routes.UNAVAILABLE):
            routes.load_phone_dot_routes()
        self.assertEqual(self.mapping.read_text(), f"{SECOND} Missing\n")

    def test_saved_map_changes_only_the_exact_alternate_caller(self):
        routes.save_phone_dot_routes([{"caller": SECOND, "dot": "Second"}])
        bridge = fixtures.bridge
        controller = bridge.CallController(bridge.BackendConfig.from_environment(), {})
        with patch.dict(sys.modules, {"agentcall_dot": dot}), \
                patch.object(Path, "read_bytes", return_value=b'fixture'), \
                patch.object(control, "wav_to_native_pcm", return_value=PCM), \
                patch.object(control, "load_wait_prompts", return_value=(("Жду.", PCM),)):
            def prepare(caller):
                receipt = controller.prepare_incoming(caller, host_route_admitted=True)
                return controller.prepared_calls[receipt["call_id"]]
            primary = prepare("+" + FIRST)
            self.assertEqual(primary.agent_context["call_mode"], "incoming")
            self.assertEqual(primary.dot.name, "First")
            self.assertFalse(primary.named_dot_route)
            alternate = prepare("+" + SECOND)
            self.assertEqual(alternate.agent_context["call_mode"], "incoming_guest")
            self.assertEqual(alternate.dot.name, "Second")
            self.assertTrue(alternate.named_dot_route)
            unknown = prepare("+" + UNKNOWN)
            self.assertEqual(unknown.agent_context["call_mode"], "incoming_guest")
            self.assertIsNone(unknown.dot)
            self.assertFalse(unknown.named_dot_route)

    def test_unconfigured_map_refuses_save_without_creating_a_file(self):
        with patch.dict(os.environ, {"AGENTCALL_PHONE_DOT_MAP": ""}):
            self.assertEqual(routes.load_phone_dot_routes(), {
                "configured": False, "routes": [],
                "registered_dots": ["First", "Second"], "primary_dot": "First",
            })
            with self.assertRaisesRegex(routes.PhoneDotRouteError, routes.UNCONFIGURED):
                routes.save_phone_dot_routes([{"caller": SECOND, "dot": "Second"}])
        self.assertFalse(self.mapping.exists())


if __name__ == "__main__":
    unittest.main()
