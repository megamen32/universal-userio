"""Review of PR 190: a restart with an incomplete question-phone config still closes old attempts."""
import threading
import types

from universal_userio.question_call_core import PROTOCOL
from universal_userio.question_phone_gateway import install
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


def test_restart_without_generation_finishes_old_attempt_without_dialling(tmp_path):
    import time
    state = {"USERIO_STATE_DIR": str(tmp_path)}
    service = types.SimpleNamespace(_manual_send_lock=threading.Lock(), _question_phone_adapter=NeverDial())
    route = route_for(service, {**FULL, **state})
    route.admit(_payload(time.time() + 3600))
    assert route.readback("att-1")["state"] == "admitted"

    incomplete = {k: v for k, v in FULL.items() if not k.endswith("STORE_GENERATION")}
    install(service, {**incomplete, **state})
    for thread in threading.enumerate():
        if thread.name == "question-phone-start":
            thread.join(10)
    view = route_for(service, {**incomplete, **state}).readback("att-1")
    assert view["state"] == "not_dialled", view
    assert service._question_phone_adapter.calls == 0
