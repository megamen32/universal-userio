"""Synthetic public SDK entry point; no gateway network or real messages."""
import asyncio
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from universal_userio.channels.sms import AndroidSmsChannel
from universal_userio.rust_core_binding import CoreBindingError


class FakeGateway:
    def __init__(self, senders):
        self.rows = [SimpleNamespace(sender=sender, body="synthetic") for sender in senders]
        self.calls = 0

    def inbound(self):
        self.calls += 1
        return self.rows


def summary(sender):
    return dict(id=sender, title=sender, username=None, kind="dm", unread_count=0)


class SmsSummaryRuntime(unittest.TestCase):
    def invoke(self, gateway, **kwargs):
        result = asyncio.run(AndroidSmsChannel(gateway, **kwargs).list_chats())
        self.assertEqual(gateway.calls, 1)
        return result

    def test_selected_projection_equals_rollback_and_only_receives_sender_strings(self):
        rows = ["++first", "", "second", "+first", None, "+", "  "]
        calls = []

        def evaluate(raw):
            request = json.loads(raw)
            self.assertEqual(request["operation"], "adapter.sms.list_chats")
            self.assertEqual(request["input"], {"senders": ["first", "", "second", "first", "", "", "  "]})
            calls.append(request["operation"])
            return json.dumps(dict(version=1, request_id=request["request_id"], ok=True,
                                   result=[summary("first"), summary("second"), summary("  ")])).encode()

        legacy = self.invoke(FakeGateway(rows), projection_evaluator=None)
        selected = self.invoke(FakeGateway(rows), projection_evaluator=evaluate)
        self.assertEqual(selected, legacy)
        self.assertEqual([row.id for row in selected], ["first", "second", "  "])
        self.assertEqual(calls, ["adapter.sms.list_chats"])

    def test_default_selects_once_and_runs_even_on_empty_page(self):
        calls = []

        def evaluate(raw):
            request = json.loads(raw)
            calls.append(request["input"])
            return json.dumps(dict(version=1, request_id=request["request_id"], ok=True,
                                   result=[])).encode()

        gateway = FakeGateway([])
        with patch("universal_userio.rust_core_binding.configured_read_evaluator",
                   return_value=evaluate) as select:
            channel = AndroidSmsChannel(gateway)
            self.assertEqual(asyncio.run(channel.list_chats()), [])
            self.assertEqual(asyncio.run(channel.list_chats()), [])
            select.assert_called_once_with()
        self.assertEqual(calls, [{"senders": []}, {"senders": []}])
        self.assertEqual(gateway.calls, 2)

    def test_bad_selected_result_never_falls_back(self):
        for result in (None, [], [summary("second"), summary("first")],
                       [summary("first"), summary("other")],
                       [dict(summary("first"), unread_count=True), summary("second")]):
            def evaluate(raw):
                request = json.loads(raw)
                return json.dumps(dict(version=1, request_id=request["request_id"],
                                       ok=True, result=result)).encode()
            gateway = FakeGateway(["first", "second"])
            with self.assertRaises(CoreBindingError):
                asyncio.run(AndroidSmsChannel(gateway, projection_evaluator=evaluate).list_chats())
            self.assertEqual(gateway.calls, 1)

    def test_explicit_configured_rollback_keeps_existing_result(self):
        gateway = FakeGateway(["+first"])
        with patch("universal_userio.rust_core_binding.configured_read_evaluator",
                   return_value=None):
            self.assertEqual([row.id for row in self.invoke(gateway)], ["first"])


if __name__ == "__main__":
    unittest.main()
