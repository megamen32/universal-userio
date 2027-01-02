"""Review of PR 190: a restart with an incomplete question-phone config still closes old attempts."""
from types import SimpleNamespace
import json
import threading

import pytest

from universal_userio import question_phone_gateway
from universal_userio.question_call_core import PROTOCOL
from universal_userio.question_phone_route import route_for
from universal_userio.voice_runtime import voice_runtime_plan

FULL = {
    "USERIO_QUESTION_PHONE_ENABLED": "1",
    "USERIO_QUESTION_PHONE_ACCOUNT": "phone:fixture",
    "USERIO_QUESTION_PHONE_TARGET_REF": "agentcall.owner",
    "USERIO_QUESTION_PHONE_ACTOR": "owner",
    "USERIO_QUESTION_PHONE_STORE_GENERATION": "gen-1",
}


class NeverDial:
    def __init__(self):
        self.calls = 0

    def originate(self, spec):
        self.calls += 1
        raise AssertionError("an incomplete configuration must never dial")


def _payload(not_after):
    return {"protocol": PROTOCOL, "request_id": "req-1", "attempt_id": "att-1", "not_after": not_after,
            "question": "Deploy the fix now?",
            "choices": [{"value": "yes", "label": "да"}, {"value": "no", "label": "нет"}],
            "store_generation": "gen-1",
            "expected_binding": {"actor_id": "owner", "account_ref": "phone:fixture",
                                 "target_ref": "agentcall.owner"}}


def test_plan_still_drains_when_enabled_but_incomplete():
    env = {k: v for k, v in FULL.items() if not k.endswith("STORE_GENERATION")}
    plan = voice_runtime_plan(env)
    assert plan.question_phone is False
    assert plan.question_phone_drain is True
    assert voice_runtime_plan({}).question_phone_drain is False


@pytest.mark.parametrize(("missing", "now", "reason"), [
    ("STORE_GENERATION", 10.0, "store_generation_changed"),
    ("TARGET_REF", 60.0, "not_after_passed"),
    ("TARGET_REF", 10.0, None),
])
def test_incomplete_restart_only_closes_unservable_attempts(tmp_path, monkeypatch, missing, now, reason):
    state = {"USERIO_STATE_DIR": str(tmp_path)}
    adapter = NeverDial()
    service = SimpleNamespace(_manual_send_lock=threading.Lock(), _question_phone_adapter=adapter)
    route = route_for(service, {**FULL, **state})
    route.clock = lambda: 10.0
    route.admit(_payload(60.0))
    assert route.readback("att-1")["state"] == "admitted"
    route.clock = lambda: now

    created = []

    def make_adapter(socket_path):
        created.append(socket_path)
        return adapter

    class InlineThread:
        def __init__(self, *, target, args=(), **_):
            self.run = lambda: target(*args)

        def start(self):
            self.run()

    from universal_userio import question_terminal_receipt
    original_selector = question_terminal_receipt.select_question_receipt
    receipt_calls = []

    def selected():
        build = original_selector()
        def receipt(intent, call_id, status):
            receipt_calls.append((intent.attempt_id, call_id, status))
            return build(intent, call_id, status)
        return receipt

    monkeypatch.setattr(question_terminal_receipt, "select_question_receipt", selected)
    monkeypatch.setattr(question_phone_gateway, "GatewayAdapter", make_adapter)
    monkeypatch.setattr(question_phone_gateway, "threading", SimpleNamespace(Thread=InlineThread))
    incomplete = {key: value for key, value in FULL.items() if not key.endswith(missing)}
    question_phone_gateway.install(service, {**incomplete, **state})
    assert not created
    assert adapter.calls == 0
    row = route.store.get("att-1")
    if reason is None:
        assert row["status"] == "admitted"
        assert row["receipt"] is None and receipt_calls == []
    else:
        assert row["status"] == "not_dialled"
        assert row["reason"] == reason
        assert receipt_calls == [("att-1", row["call_id"], "not_dialled")]
        receipt = json.loads(row["receipt"])
        assert receipt["attempt_id"] == "att-1" and receipt["request_id"] == "req-1"
        assert receipt["actor"] == "owner" and receipt["call_id"] == row["call_id"]
        assert receipt["state"] == "not_dialled"
        assert not {"confirmed", "confirmation", "value", "readback"} & receipt.keys()
