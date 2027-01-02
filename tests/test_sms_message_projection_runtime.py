"""Actual SMS SDK read methods, synthetic decoded gateway page only."""
import asyncio
from datetime import datetime, timezone
import json
from types import SimpleNamespace
from unittest.mock import patch
import pytest
from universal_userio.channels.sms import AndroidSmsChannel
from universal_userio.rust_core_binding import CoreBindingError
from userio_adapter_sdk import stable_ref_id

def rows():
    return [SimpleNamespace(sender="++fixture-a", message_id="opaque-1", body="строка", received_at=1700000000.125),
            SimpleNamespace(sender="fixture-b", message_id="opaque-1", body="foreign fixture", received_at=2.0),
            SimpleNamespace(sender="fixture-a", message_id="opaque-2", body="", received_at=0.0),
            SimpleNamespace(sender="+fixture-a", message_id="opaque-3", body="tail", received_at=-0.000002)]
class FakeGateway:
    def __init__(self): self.calls = 0
    def inbound(self):
        self.calls += 1
        return rows()
def fixture_evaluator(calls, alter=None):
    def evaluate(raw):
        request = json.loads(raw)
        assert request["operation"] == "adapter.sms.project_message"
        p = request["input"]
        calls.append(p)
        ts = p["received_at"]
        result = dict(chat_id=p["sender"], id=p["id"], text=p["body"], sender_id=p["sender"],
                      date=datetime.fromtimestamp(ts, timezone.utc).isoformat() if ts else None,
                      media_type=None, filename=None, caption=None, buttons=[], out=False, reply_to_msg_id=None,
                      provider_message_id=None, provider_reply_to_message_id=None)
        if alter: alter(result)
        return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,result=result)).encode()
    return evaluate
@pytest.mark.parametrize("limit", [0,1,-1,None])
def test_read_chat_native_matches_rollback_and_never_projects_foreign_rows(limit):
    gateway = FakeGateway()
    calls = []
    actual = asyncio.run(AndroidSmsChannel(gateway,projection_evaluator=fixture_evaluator(calls)).read_chat("+fixture-a",limit))
    legacy = asyncio.run(AndroidSmsChannel(FakeGateway(),projection_evaluator=None).read_chat("+fixture-a",limit))
    assert actual == legacy and gateway.calls == 1
    assert calls == [{"sender":"fixture-a","id":stable_ref_id(row.message_id),"body":row.body,"received_at":row.received_at}
                     for row in (rows()[0],rows()[2],rows()[3])]
def test_exact_read_has_one_provider_effect_and_only_projects_matching_id():
    calls = []
    gateway = FakeGateway()
    channel = AndroidSmsChannel(gateway,projection_evaluator=fixture_evaluator(calls))
    message = asyncio.run(channel.read_message("fixture-a",stable_ref_id("opaque-1")))
    assert message.text == "строка" and message.id == stable_ref_id("opaque-1")
    assert len(calls)==1 and gateway.calls==1
    assert asyncio.run(channel.read_message("fixture-a",stable_ref_id("missing"))) is None
    assert len(calls)==1 and gateway.calls==2
def test_default_selects_once_for_two_reads():
    calls = []
    gateway = FakeGateway()
    with patch("universal_userio.rust_core_binding.configured_read_evaluator",
               return_value=fixture_evaluator(calls)) as select:
        channel = AndroidSmsChannel(gateway)
        asyncio.run(channel.read_chat("fixture-a",1))
        asyncio.run(channel.read_message("fixture-a",stable_ref_id("opaque-1")))
        select.assert_called_once_with()
    assert len(calls)==4 and gateway.calls==2
@pytest.mark.parametrize("alter", [
    lambda result: result.update(chat_id="foreign"),
    lambda result: result.update(id=True),
    lambda result: result.update(date=None),
    lambda result: result.update(date="not-a-date"),
    lambda result: result.update(date="2026-01-01T00:00:00+01:00"),
    lambda result: result.update(provider_message_id="not-present"),
])
def test_bad_native_projection_refuses_no_fallback(alter):
    gateway = FakeGateway()
    with pytest.raises(CoreBindingError):
        asyncio.run(AndroidSmsChannel(gateway,projection_evaluator=fixture_evaluator([],alter)).read_chat("fixture-a",1))
    assert gateway.calls==1
def test_installed_native_projection_matches_legacy():
    native = pytest.importorskip("_userio_core")
    actual = asyncio.run(AndroidSmsChannel(FakeGateway(),projection_evaluator=native.evaluate).read_chat("fixture-a"))
    legacy = asyncio.run(AndroidSmsChannel(FakeGateway(),projection_evaluator=None).read_chat("fixture-a"))
    assert actual == legacy
