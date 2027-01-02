"""Actual control callback with a synthetic selected decoder, no call or socket."""
import asyncio
import json
import os
import sys
import types
import unittest
from unittest.mock import AsyncMock, Mock, patch

import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class NativeIncomingControl(unittest.IsolatedAsyncioTestCase):
    async def accept(self, controller, frame):
        reader = asyncio.StreamReader()
        reader.feed_data(frame)
        reader.feed_eof()
        writer = AsyncMock()
        writer.write = Mock()
        writer.close = Mock()
        await controller.accept_incoming(reader, writer)
        writer.close.assert_called_once()
        self.assertEqual(controller.active_admissions, 0)
        return json.loads(writer.write.call_args.args[0])

    async def test_native_incoming_only_receives_original_line_and_only_prepares_caller(self):
        controller = fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(), {})
        good = b'{"action":"prepare_incoming","caller_number":"fixture-caller","host_route_admitted":true}\n'
        wrong = b'{"action":"matrix_transport"}\n'
        seen = []

        def decoder(frame):
            seen.append(frame)
            if frame == good:
                return "decoded-fixture-caller"
            if frame == wrong:
                raise ValueError("The incoming socket only prepares incoming calls")
            self.fail("unexpected frame")

        core = types.SimpleNamespace(evaluate=lambda _: self.fail("not a JSON envelope"),
                                     voice_incoming_caller=decoder)
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": core}), patch.object(
                    controller, "prepare_incoming", return_value={"ok": True, "call_id": "fixture"}) as incoming, patch.object(
                    controller, "prepare", new_callable=AsyncMock) as outbound, patch.object(
                    controller, "stream_matrix_transport", new_callable=AsyncMock) as matrix:
            self.assertEqual(await self.accept(controller, good), {"ok": True, "call_id": "fixture"})
            denied = await self.accept(controller, wrong)
            self.assertFalse(denied["ok"])
            self.assertIn("incoming socket", denied["error"])
            incoming.assert_called_once_with("decoded-fixture-caller", host_route_admitted=True)
            outbound.assert_not_awaited()
            matrix.assert_not_awaited()
        self.assertEqual(seen, [good, wrong])

    async def test_native_missing_decoder_never_falls_back_to_caller_or_dial(self):
        controller = fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(), {})
        core = types.SimpleNamespace(evaluate=lambda _: None)
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": core}), patch.object(
                    controller, "prepare_incoming", return_value={"ok": True}) as incoming, patch.object(
                    controller, "prepare", new_callable=AsyncMock) as outbound:
            denied = await self.accept(controller, b'{"action":"prepare_incoming","caller_number":"fixture"}\n')
            self.assertFalse(denied["ok"])
            incoming.assert_not_called()
            outbound.assert_not_awaited()

    async def test_draining_refuses_before_native_decoder(self):
        controller = fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(), {})
        controller.maintenance("drain")
        core = types.SimpleNamespace(evaluate=lambda _: None,
                                     voice_incoming_caller=lambda _: self.fail("draining must not decode"))
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": core}), patch.object(
                    controller, "prepare_incoming") as incoming:
            denied = await self.accept(controller, b'{"action":"prepare_incoming"}\n')
            self.assertEqual(denied, {"ok": False, "error": "voice_admission_draining"})
            incoming.assert_not_called()
