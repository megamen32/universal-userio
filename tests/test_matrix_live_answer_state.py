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


@pytest.mark.parametrize("bad", [None, 42, {"type": "livekit"}])
def test_invalid_foci_do_not_starve_valid_membership(tmp_path, bad):
    invalid = member(CALLER, "BAD", event_id="$bad")
    invalid["content"]["foci_preferred"] = bad
    own = member(CALLEE, "SELF", event_id="$own")
    own["content"]["foci_preferred"] = bad
    live = member(CALLER, "GOOD", event_id="$live")
    sent = []
    w = worker(tmp_path, reader_for([invalid, live], [invalid, own, live]), sent)
    assert w.poll_once() == 1 and len(sent) == 1
    assert w._cursors[ACCOUNT] == "next"


def test_expired_history_entries_cannot_starve_a_live_call():
    expired = [member(CALLER, f"OLD{i}", event_id=f"$old{i}",
                      stamp=int(time.time() * 1000) - 300000) for i in range(50)]
    for i, old in enumerate(expired):
        old["content"]["membershipID"] = f"old-{i}"
    live = member(CALLER, "LIVE", event_id="$live")
    calls, cursor = reader_for(expired + [live], expired + [live]).poll(None)
    assert cursor == "next"
    assert any(c.event_id == "$live" for c in calls)
    assert any(c.event_id == "$old0" for c in calls)


@pytest.mark.parametrize("stale", ["caller", "own"])
def test_membership_expiry_uses_initial_created_timestamp(tmp_path, stale):
    caller = member(CALLER, "CALLER")
    own = member(CALLEE, "SELF", event_id="$own")
    if stale == "caller":
        caller["content"]["created_ts"] = int(time.time() * 1000) - 300000
        states = [caller]
    else:
        own["content"]["created_ts"] = int(time.time() * 1000) - 300000
        states = [caller, own]
    sent = []
    w = worker(tmp_path, reader_for([caller], states), sent)
    assert w.poll_once() == (0 if stale == "caller" else 1)
    assert len(sent) == (0 if stale == "caller" else 1)


@pytest.mark.parametrize("second_state", ["cleared", "temporary_error"])
def test_next_answer_uses_current_state_and_retries_failed_read(tmp_path, second_state):
    from urllib.parse import unquote

    second_room = "!second:example.invalid"
    first = member(CALLER, "FIRST", event_id="$first")
    second = member(CALLER, "SECOND", event_id="$second")
    second["content"]["membershipID"] = "second-session"
    rooms = {ROOM: [first], second_room: [second]}
    sent, cursor_reads = [], []
    fail_second = [second_state == "temporary_error"]

    def sync(cursor):
        cursor_reads.append(cursor)
        return {"next_batch": "next", "rooms": {"join": {
            key: {"timeline": {"events": events}} for key, events in rooms.items()
        } if cursor is None else {}}}

    def http(request, timeout):
        room_id = unquote(request.full_url.split("/rooms/")[1].split("/")[0])
        if request.full_url.endswith("/joined_members"):
            data = {"joined": {CALLEE: {}, CALLER: {}}}
        else:
            if room_id == second_room and sent:
                if fail_second[0]:
                    raise TimeoutError("synthetic room state outage")
                if second_state == "cleared":
                    return io.BytesIO(b"[]")
            data = rooms[room_id]
        return io.BytesIO(json.dumps(data).encode())

    reader = inbound.MatrixCallReader("https://matrix.example.invalid", "fixture", CALLEE,
                                     runner=http, sync=sync, own_device_id="SELF")
    w = worker(tmp_path, reader, sent)
    assert w.poll_once() == 1 and len(sent) == 1
    fail_second[0] = False
    assert w.poll_once() == (1 if second_state == "temporary_error" else 0)
    assert len(sent) == (2 if second_state == "temporary_error" else 1)
    assert cursor_reads == [None, "next"]
