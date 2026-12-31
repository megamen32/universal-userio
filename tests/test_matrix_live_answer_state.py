"""Incoming answer admission depends on current Matrix state, not local claims."""
import io
import json
import time
from types import SimpleNamespace

import pytest

from universal_userio import matrix_inbound_calls as inbound

CALLER = "@caller:example.invalid"
CALLEE = "@callee:example.invalid"
ROOM = "!room:example.invalid"
ACCOUNT = "matrix:fixture"


def member(user, device, *, active=True, event_id="$m", stamp=None):
    return {"type": inbound.MEMBER, "event_id": event_id, "sender": user,
            "state_key": f"_{user}_{device}_m.call",
            "origin_server_ts": stamp if stamp is not None else int(time.time() * 1000),
            "content": {"membershipID": "session", "expires": 240000,
                        "foci_preferred": [{"type": "livekit", "livekit_service_url": "https://rtc.example.invalid"}]}
                       if active else {}}


def reader_for(delta, state):
    def sync(cursor):
        return {"next_batch": "next", "rooms": {"join": {
            ROOM: {"timeline": {"events": delta}}}}}
    def http(request, timeout):
        path = request.full_url
        if path.endswith("/state"):
            data = state
        elif path.endswith("/joined_members"):
            data = {"joined": {CALLEE: {}, CALLER: {}}}
        else:
            pytest.fail(f"unexpected Matrix request: {path}")
        return io.BytesIO(json.dumps(data).encode())
    return inbound.MatrixCallReader("https://matrix.example.invalid", "synthetic",
                                    CALLEE, runner=http, sync=sync, own_device_id="SELF")


def worker(tmp_path, reader, sent):
    def answer(request):
        sent.append(request)
        return {"type": "receipt", "state": "answered", "text": "synthetic",
                "callId": request["call"]["engine_call_id"], "turns": 1,
                "cleanup_acknowledged": True, "local_speech_acknowledged": True}
    w = inbound.MatrixInboundCallWorker(None, allowed_accounts=(CALLEE,),
        rtc_auth_url="https://rtc.example.invalid", call_root=tmp_path,
        reader_factory=lambda *_: reader, answers=answer,
        vault=SimpleNamespace(load=lambda *args, **kwargs: {"matrix_user_id": CALLEE, "device_id": "SELF"}))
    w._accounts = lambda: [{"id": ACCOUNT, "user_id": "fixture",
                             "credential_ref": "connector:fixture"}]
    w._project_verified_history = lambda *args, **kwargs: None
    return w


def test_restart_answers_current_membership_despite_prior_receipt(tmp_path):
    caller = member(CALLER, "CALLER")
    reader = reader_for([caller], [caller])
    sent = []
    first = worker(tmp_path, reader, sent)
    first._cursors[ACCOUNT] = "before"
    assert first.poll_once() == 1
    # Fresh worker must inspect the still-live caller instead of skipping the
    # first sync or using the receipt to refuse another local transport.
    assert worker(tmp_path, reader, sent).poll_once() == 1
    assert len(sent) == 2


@pytest.mark.parametrize("reason", ["own", "cleared", "expired"])
def test_stale_signal_is_not_current_call(tmp_path, reason):
    caller = member(CALLER, "CALLER")
    if reason == "own":
        state = [caller, member(CALLEE, "SELF", event_id="$own")]
    elif reason == "cleared":
        state = [member(CALLER, "CALLER", active=False, event_id="$clear")]
    else:
        state = [member(CALLER, "CALLER", stamp=int(time.time() * 1000) - 300000)]
    sent = []
    w = worker(tmp_path, reader_for([caller], state), sent)
    w._cursors[ACCOUNT] = "before"
    assert w.poll_once() == 0
    assert sent == []

def test_own_device_leaving_does_not_hide_still_live_caller(tmp_path):
    caller = member(CALLER, "CALLER")
    own_cleared = member(CALLEE, "SELF", active=False, event_id="$leave")
    sent = []
    w = worker(tmp_path, reader_for([own_cleared], [caller, own_cleared]), sent)
    w._cursors[ACCOUNT] = "before"
    assert w.poll_once() == 1
    assert len(sent) == 1


@pytest.mark.parametrize("reason", ["missing_timestamp", "missing_expiry"])
def test_caller_membership_without_lifetime_is_not_live(tmp_path, reason):
    caller = member(CALLER, "CALLER")
    if reason == "missing_timestamp":
        caller.pop("origin_server_ts")
    else:
        caller["content"].pop("expires")
    sent = []
    w = worker(tmp_path, reader_for([caller], [caller]), sent)
    w._cursors[ACCOUNT] = "before"
    assert w.poll_once() == 0
    assert sent == []


def test_other_device_membership_does_not_replace_our_device(tmp_path):
    caller = member(CALLER, "CALLER")
    other = member(CALLEE, "OTHER", event_id="$other")
    sent = []
    w = worker(tmp_path, reader_for([caller], [caller, other]), sent)
    w._cursors[ACCOUNT] = "before"
    assert w.poll_once() == 1
