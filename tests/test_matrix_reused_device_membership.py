"""Regression: an Element X device can reuse its membership ID on every call."""
import io
import json
import logging
import time
from types import SimpleNamespace
from urllib.parse import unquote

import pytest

from universal_userio import matrix_inbound_calls as inbound


CALLER = "@caller-bot:example.invalid"
CALLEE = "@callee-bot:example.invalid"
ROOM = "!isolated:example.invalid"
ACCOUNT = "matrix:isolated"
DEVICE = "TESTDEVICE"


@pytest.mark.parametrize("with_created_ts", [True, False])
def test_two_calls_with_the_same_device_membership_are_answered(tmp_path, caplog, monkeypatch,
                                                              with_created_ts):
    started = int(time.time() * 1000) - 60_000
    events = {}

    def add_member(event_id, seconds, *, started_at=None, replaces=None, hangup=False):
        content = {} if hangup else {
            "application": "m.call", "call_id": "", "device_id": DEVICE,
            "membershipID": f"{CALLER}:{DEVICE}", "expires": 14_400_000,
            "foci_preferred": [{"type": "livekit", "livekit_service_url": "https://rtc.example.invalid"}],
        }
        if with_created_ts and not hangup:
            content["created_ts"] = started_at
        events[event_id] = {
            "type": inbound.MEMBER, "event_id": event_id, "sender": CALLER,
            "state_key": f"_{CALLER}_{DEVICE}_m.call",
            "origin_server_ts": started + seconds * 1000, "content": content,
            "unsigned": {"replaces_state": replaces} if replaces else {},
        }
        return events[event_id]

    def ring(event_id, seconds, member=None):
        content = {"m.mentions": {"user_ids": [CALLEE]}, "notification_type": "ring"}
        if member:
            content["m.relates_to"] = {"rel_type": "m.reference", "event_id": member["event_id"]}
        return {"type": inbound.RING, "event_id": event_id, "sender": CALLER,
                "origin_server_ts": started + seconds * 1000, "content": content}

    first = add_member("$first", 0, started_at=started)
    refresh = add_member("$refresh", 5, started_at=started, replaces="$first")
    end = add_member("$end", 10, replaces="$refresh", hangup=True)
    second = add_member("$second", 20, started_at=started + 20_000, replaces="$end")
    batches = iter([
        ([], None), ([first], first), ([ring("$ring1", 1)], first),
        ([refresh, ring("$repeat", 6, refresh)], refresh), ([end], end),
        ([second, ring("$ring2", 21)], second),
    ])
    current = None

    def sync(cursor):
        nonlocal current
        timeline, current = next(batches)
        return {"next_batch": "next", "rooms": {"join": {
            ROOM: {"timeline": {"events": timeline}},
        }}}

    def http(request, timeout):
        path = request.full_url
        if path.endswith("/joined_members"):
            data = {"joined": {CALLEE: {}, CALLER: {}}}
        elif path.endswith("/state"):
            data = [current]
            if current in (first, refresh) and sent:
                data.append({
                    "type": inbound.MEMBER, "event_id": "$own", "sender": CALLEE,
                    "state_key": f"_{CALLEE}_SELF_m.call",
                    "origin_server_ts": int(time.time() * 1000),
                    "content": {"membershipID": "own", "expires": 240000,
                                "foci_preferred": [{"type": "livekit"}]},
                })
        elif "/event/" in path:
            data = events[unquote(path.rsplit("/", 1)[-1])]
        else:
            pytest.fail(f"unexpected Matrix request: {path}")
        return io.BytesIO(json.dumps(data).encode())

    def reader(account, secret):
        # The worker creates a new reader on every poll.
        return inbound.MatrixCallReader("https://matrix.example.invalid", "fake", CALLEE,
                                        runner=http, sync=sync)

    sent = []

    def answer(request):
        sent.append(request["call"])
        return {"type": "receipt", "state": "answered", "text": "Fixture reply",
                "callId": request["call"]["engine_call_id"], "turns": 1,
                "cleanup_acknowledged": True, "local_speech_acknowledged": True}

    secret = SimpleNamespace(load=lambda *args, **kwargs: {"matrix_user_id": CALLEE})
    worker = inbound.MatrixInboundCallWorker(
        None, allowed_accounts=(CALLEE,), rtc_auth_url="https://rtc.example.invalid",
        call_root=tmp_path, reader_factory=reader, answers=answer, vault=secret)
    monkeypatch.setattr(worker, "_accounts", lambda: [
        {"id": ACCOUNT, "user_id": "test", "credential_ref": "connector:test"},
    ])
    monkeypatch.setattr(worker, "_project_verified_history", lambda *args, **kwargs: None)

    with caplog.at_level(logging.WARNING, logger=inbound.log.name):
        assert [worker.poll_once() for _ in range(6)] == [0, 1, 0, 0, 0, 1]
    assert len({call["engine_call_id"] for call in sent}) == 2
    receipts = [json.loads(path.read_text()) for path in tmp_path.glob("*/call.json")]
    assert len(receipts) == 2
    assert {receipt["engine_call_id"] for receipt in receipts} == {
        call["engine_call_id"] for call in sent
    }
    assert all(receipt["answered"] is True and receipt["status"] == "sent" for receipt in receipts)
    assert sum("reason=already_joined" in record.message for record in caplog.records) == 2
