"""Fictional caller-specific route fixtures; no PBX, network, Dot or real phone."""
import asyncio
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

import test_voice_engine_fast_agent as fixtures
from universal_userio.voice import agentcall_dot as dot
from universal_userio.voice import agentcall_voice_access as access

FIRST = "12025550123"
SECOND = "12025550124"
UNKNOWN = "12025550125"
REGISTRY = "First First 192.0.2.1:9092:9096; Second Second 192.0.2.2:9192:9196"
PCM = b'\xe8\x03' * 30000


class NamedDotRoute(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.mapping = Path(self.tmp.name) / "named-dot-map"
        self.switch = Path(self.tmp.name) / "incoming-dot"
        self.mapping.write_text(f"{SECOND} Second\n")
        self.switch.write_text("First\n")
        env = patch.dict("os.environ", {
            "AGENTCALL_DOTS": REGISTRY,
            "AGENTCALL_DOT_SWITCH": str(self.switch),
            "AGENTCALL_PHONE_DOT_MAP": str(self.mapping),
            "AGENTCALL_OUTBOUND_TARGET": "+" + FIRST,
            # This fictional controller fixture isolates the Python host route;
            # native decoder admission is tested separately.
            "USERIO_CORE_READ_VALIDATION": "python",
        }, clear=True)
        env.start()
        self.addCleanup(env.stop)

    def test_exact_named_mapping_does_not_select_an_unregistered_or_default_dot(self):
        self.assertEqual(dot.phone_dot().name, "First")
        self.assertEqual(dot.named_phone_dot(SECOND).name, "Second")
        self.assertIsNone(dot.named_phone_dot(UNKNOWN))
        self.assertIsNone(dot.named_phone_dot("1" + SECOND))
        for bad in (f"{SECOND} on\n", f"{SECOND} Missing\n", f"{SECOND} First\n",
                    f"{SECOND} Second\n{SECOND} Second\n",
                    f"{SECOND} First\n{SECOND} Second\n",
                    f"{SECOND} Second\n{UNKNOWN} Second\n"):
            self.mapping.write_text(bad)
            with self.assertRaisesRegex(ValueError, "named_dot_route_unavailable"):
                dot.named_phone_dot(SECOND)

    def test_ambiguous_named_registry_endpoints_refuse(self):
        with patch.dict("os.environ", {"AGENTCALL_DOTS": REGISTRY + "; Second Alias 192.0.2.3:9292:9296"}):
            with self.assertRaisesRegex(ValueError, "named_dot_route_unavailable"):
                dot.named_phone_dot(SECOND)
        with patch.dict("os.environ", {"AGENTCALL_DOTS": REGISTRY + "; Alias Alias 192.0.2.2:9192:9396"}):
            with self.assertRaisesRegex(ValueError, "named_dot_route_unavailable"):
                dot.named_phone_dot(SECOND)

    def test_prepare_preserves_primary_mode_and_alt_requires_host_socket_without_owner_context(self):
        bridge = fixtures.bridge
        controller = bridge.CallController(bridge.BackendConfig.from_environment(), {})
        with patch.dict(sys.modules, {"agentcall_dot": dot}), patch.object(bridge.Path,"read_bytes",return_value=b'fixture'), patch.object(bridge,"wav_to_native_pcm",return_value=PCM), patch.object(bridge,"load_wait_prompts",return_value=(("Жду.",PCM),)):
            def prepare(caller, host):
                receipt=controller.prepare_incoming(caller,host_route_admitted=host)
                return controller.prepared_calls[receipt["call_id"]]
            primary=prepare("+"+FIRST,False)
            self.assertEqual(primary.agent_context["call_mode"],"incoming")
            self.assertEqual(primary.dot.name,"First")
            self.assertFalse(primary.named_dot_route)
            alternate=prepare("+1 (202) 555-0124",True)
            self.assertEqual(alternate.agent_context["call_mode"],"incoming_guest")
            self.assertEqual(alternate.context,"")
            self.assertEqual(alternate.dot.name,"Second")
            self.assertTrue(alternate.named_dot_route)
            self.assertTrue(alternate.host_answered_incoming)
            for caller, host in (("+"+SECOND,False),("+"+UNKNOWN,True),("text "+SECOND,True)):
                guest=prepare(caller,host)
                self.assertEqual(guest.agent_context["call_mode"],"incoming_guest")
                self.assertEqual(guest.context,"")
                self.assertIsNone(guest.dot)
                self.assertFalse(guest.named_dot_route)
            with patch.dict("os.environ",{"AGENTCALL_PHONE_DOT_MAP":""}):
                disabled=prepare("+"+SECOND,True)
                self.assertIsNone(disabled.dot)
                self.assertFalse(disabled.named_dot_route)
                self.assertEqual(disabled.agent_context["call_mode"],"incoming_guest")
            self.mapping.write_text(f"{SECOND} Second\n{SECOND} First\n")
            before=set(controller.prepared_calls)
            with self.assertRaisesRegex(ValueError,"named_dot_route_unavailable"):
                prepare("+"+SECOND,True)
            self.assertEqual(set(controller.prepared_calls),before)


class NamedDotRedial(unittest.IsolatedAsyncioTestCase):
    async def test_only_server_owned_socket_flag_reaches_named_route_preparation(self):
        import json
        bridge=fixtures.bridge
        controller=bridge.CallController(bridge.BackendConfig.from_environment(),{})
        for trusted_socket in (False,True):
            reader=Mock(readline=AsyncMock(return_value=json.dumps({
                "action":"prepare_incoming","caller_number":"+"+SECOND,
                "host_route_admitted":True}).encode()))
            writer=Mock(drain=AsyncMock(),wait_closed=AsyncMock())
            with patch.object(controller,"prepare_incoming",return_value={"ok":True,"call_id":"fictional"}) as prepare:
                await controller._accept_admitted(reader,writer,incoming_only=trusted_socket)
            prepare.assert_called_once_with("+"+SECOND,host_route_admitted=trusted_socket)

    async def test_named_route_hangup_does_not_overwrite_primary_redial_history(self):
        reader=asyncio.StreamReader()
        reader.feed_data(dot.frame(dot.HANGUP))
        writer=Mock(sample_rate=8000,drain=AsyncMock())
        async def never_connect(*args):
            await asyncio.Event().wait()
        origin=(100.0,12.0)
        with patch.dict(sys.modules,{"agentcall_voice_access":access}), patch.object(dot,"ask_for_dot",side_effect=never_connect), patch.object(dot,"_last_dot_call",origin):
            result=await dot.talk_to_dot(reader,writer,dot.Dot("Second","Second","192.0.2.2",9192,9196),remember_redial=False)
            self.assertEqual(result,"hung_up")
            self.assertEqual(dot._last_dot_call,origin)


if __name__=="__main__":
    unittest.main()
