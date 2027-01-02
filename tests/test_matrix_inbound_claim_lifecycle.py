"""Synthetic incoming call lifecycle under the owner's later live-state policy.

The earlier durable answered-call claim suite is superseded by WISHES.md
2026-12-31 and main's live room state policy (7408b465/5865108f). Those
commits remain in merge ancestry. No provider, real call, or credentials.
"""
import dataclasses
import time

import pytest

from universal_userio import matrix_inbound_calls as module

OWN = "@callee:matrix.invalid"
CALLER = "@caller:matrix.invalid"
ROOM = "!fixture:matrix.invalid"
ACCOUNT = {"user_id": "fixture-owner", "id": "matrix:fixture", "provider": "matrix",
           "credential_ref": "connector:synthetic"}


def ring(event="ring-1", *, in_call=False):
    return module.InboundMatrixCall(
        room_id=ROOM, event_id="$"+event, caller=CALLER, call_id=event,
        focus={"type": "livekit", "livekit_service_url": "https://rtc.invalid/sfu"},
        expires_ms=240000, origin_server_ts=int(time.time()*1000),
        joined=(OWN, CALLER), membership_id=event, device_in_call=in_call)


def verified(request):
    return {"type": "receipt", "state": "answered", "text": "synthetic greeting",
            "callId": request["call"]["engine_call_id"], "turns": 1,
            "cleanup_acknowledged": True, "local_speech_acknowledged": True}


def worker_for(monkeypatch, calls, answers, after_poll=None):
    seen = []
    class Vault:
        def load(self, *args, **kwargs):
            return {"homeserver": "https://matrix.invalid", "access_token": "synthetic",
                    "matrix_user_id": OWN, "device_id": "synthetic"}
    class Reader:
        def poll(self, cursor):
            if after_poll:
                after_poll()
            return calls, "synthetic-cursor"
    worker = module.MatrixInboundCallWorker(None, allowed_accounts=(OWN,),
        rtc_auth_url="https://rtc.invalid/sfu", reader_factory=lambda *a: Reader(),
        answers=answers, vault=Vault())
    worker._accounts = lambda: [ACCOUNT]
    worker._project_verified_history = lambda record, **kw: seen.append(record) or True
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: None)
    return worker, seen


@pytest.mark.parametrize("accepted", [True, False])
def test_selected_receipt_controls_history_without_answered_call_guard(monkeypatch, accepted):
    calls = [ring()]
    sent = []
    def answer(request):
        sent.append(request)
        return verified(request)
    worker, projected = worker_for(monkeypatch, calls, answer)
    marker = object()
    seen = []
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: marker)
    def evaluate(selected, operation, payload):
        assert selected is marker and operation == "matrix.verify_answer_receipt"
        seen.append(payload)
        return {"verified": accepted}
    monkeypatch.setattr(module, "evaluate_result", evaluate)
    assert worker.poll_once() == int(accepted)
    assert len(sent) == 1 and len(projected) == int(accepted)
    assert seen == [{"engine_call_id": sent[0]["call"]["engine_call_id"],
                     "receipt": verified(sent[0])}]
    # Live own membership, not old success, fences the next answer.
    calls[:] = [dataclasses.replace(calls[0], device_in_call=True)]
    assert worker.poll_once() == 0 and len(sent) == 1
    # A restarted receiver may rejoin when its device is absent.
    calls[:] = [dataclasses.replace(calls[0], device_in_call=False)]
    restarted, projected2 = worker_for(monkeypatch, calls, answer)
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: marker)
    assert restarted.poll_once() == int(accepted)
    assert len(sent) == 2 and len(projected2) == int(accepted)


def test_stop_after_poll_never_dispatches_returned_calls(monkeypatch):
    worker, _ = worker_for(monkeypatch, [ring()], lambda _: pytest.fail("stopped receiver answered"),
                           after_poll=lambda: worker.stop.set())
    assert worker.poll_once() == 0


def test_stop_after_first_answer_never_dispatches_next(monkeypatch):
    sent = []
    def answer(request):
        sent.append(request)
        worker.stop.set()
        return verified(request)
    worker, projected = worker_for(monkeypatch, [ring("first"), ring("second")], answer)
    assert worker.poll_once() == 1
    assert len(sent) == len(projected) == 1


def test_selected_receipt_malformed_result_cannot_mark_answered(monkeypatch):
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: object())
    receipt = {"type":"receipt","state":"answered","callId":"fixture-engine","turns":1,
               "text":"synthetic","cleanup_acknowledged":True,"local_speech_acknowledged":True}
    for bad in [{"verified":1}, {"verified":True, "extra":"data"}, {}, None]:
        monkeypatch.setattr(module, "evaluate_result", lambda *args: bad)
        assert module.verified_answer_receipt(receipt, "fixture-engine") is False
