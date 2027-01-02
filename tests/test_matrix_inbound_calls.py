"""Inbound Matrix call intake: admission, durable dedup, scope and dispatch."""
import importlib.util
import json
import time
from pathlib import Path

import pytest


def load():
    import sys
    path = Path(__file__).resolve().parents[1] / "src/universal_userio/matrix_inbound_calls.py"
    spec = importlib.util.spec_from_file_location("universal_userio.matrix_inbound_calls", path)
    module = importlib.util.module_from_spec(spec)
    # A dataclass with slots resolves its module through sys.modules.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


OWN = "@aiadmin:chat.bezrabotnyi.com"
CALLER = "@bezrabotnyi:chat.bezrabotnyi.com"
QA_CALLER = "@lhc_voice_tester_a_20261021:chat.bezrabotnyi.com"
QA_CALLEE = "@lhc_voice_tester_b_20261021:chat.bezrabotnyi.com"
ROOM = "!room:chat.bezrabotnyi.com"


def call(module, **overrides):
    values = dict(room_id=ROOM, event_id="$ring1", caller=CALLER, call_id="",
                  focus={"type": "livekit", "livekit_service_url": "https://rtc.example/sfu/get"},
                  expires_ms=240000, origin_server_ts=int(time.time() * 1000),
                  joined=(OWN, CALLER))
    values.update(overrides)
    return module.InboundMatrixCall(**values)


def test_only_an_allowed_account_may_be_answered():
    module = load()
    assert module.admit_call(call(module), own_user_id=OWN, allowed_accounts=(OWN,)) is None
    other = module.admit_call(call(module), own_user_id=QA_CALLEE, allowed_accounts=(OWN,))
    assert other == "account_not_allowed"


def test_the_caller_must_be_trusted_and_the_room_one_to_one():
    module = load()
    assert module.admit_call(call(module, caller=""), own_user_id=OWN, allowed_accounts=(OWN,)) == "caller_not_trusted"
    assert module.admit_call(call(module, caller=OWN), own_user_id=OWN, allowed_accounts=(OWN,)) == "caller_not_trusted"
    crowded = module.admit_call(call(module, joined=(OWN, CALLER, "@third:chat.bezrabotnyi.com")),
                               own_user_id=OWN, allowed_accounts=(OWN,))
    assert crowded == "room_not_one_to_one"


def test_an_expired_call_is_never_answered():
    module = load()
    expired = call(module, expires_ms=1000, origin_server_ts=int(time.time() * 1000))
    reason = module.admit_call(expired, own_user_id=OWN, allowed_accounts=(OWN,),
                               now=time.time() + 10)
    assert reason == "call_expired"


def test_the_qa_pair_uses_the_same_handler_without_an_owner_identity():
    module = load()
    qa = call(module, caller=QA_CALLER, joined=tuple(sorted((QA_CALLEE, QA_CALLER))))
    assert module.admit_call(qa, own_user_id=QA_CALLEE, allowed_accounts=(QA_CALLEE,)) is None


def test_the_answer_request_carries_no_person_and_only_the_trusted_caller():
    module = load()
    request = module.build_answer_request(
        call(module),
        account={"id": "matrix:1", "matrix_user_id": OWN},
        secret={"homeserver": "https://matrix.example", "access_token": "t", "matrix_user_id": OWN},
        identity={"device_id": "D"},
        rtc_auth_url="https://rtc.example/sfu/get")
    assert request["action"] == module.CALLEE_ACTION
    assert request["call"]["caller"] == CALLER
    assert request["call"]["room_id"] == ROOM
    # The person identity is resolved by the voice host, never by the request.
    assert "person" not in request["call"]
    assert "person" not in request


def test_the_control_route_must_be_the_private_voice_route(tmp_path):
    module = load()
    path = tmp_path / "matrix-call-control.json"
    path.write_text(json.dumps({"socket_path": "/run/agentcall/primary88/control.sock",
                                "execution_host": "roomhacker-server-88"}))
    path.chmod(0o600)
    assert module.control_socket_path(path) == "/run/agentcall/primary88/control.sock"
    path.write_text(json.dumps({"socket_path": "/run/agentcall/primary88/control.sock",
                                "execution_host": "somewhere-else"}))
    with pytest.raises(ValueError):
        module.control_socket_path(path)
    path.write_text(json.dumps({"socket_path": "/run/agentcall/primary88/control.sock",
                                "execution_host": "roomhacker-server-88"}))
    path.chmod(0o644)
    with pytest.raises(PermissionError):
        module.control_socket_path(path)


@pytest.mark.parametrize("variant", [
    "exact", "unanswered", "foreign", "missing_id", "malformed_type",
    "malformed_turns", "zero_turns", "cleanup_unknown", "legacy", "missing_receipt",
    "answer_exception", "pcm_unknown", "pcm_missing",
])
def test_the_worker_answers_an_admitted_call_and_keeps_no_guard_receipt(tmp_path, variant):
    module = load()
    root = tmp_path / "calls"
    sent = []
    live = [False]

    class Store:
        class _Connection:
            def execute(self, query):
                class Rows(list):
                    def __iter__(self):
                        return iter([{"user_id": "u", "id": "matrix:1", "provider": "matrix",
                                      "credential_ref": "connector:abc"}])
                return Rows()
        _lock = __import__("threading").RLock()
        _connection = _Connection()

    class Service:
        _store = Store()

    class Reader:
        def __init__(self, account, secret):
            self.account = account

        def poll(self, cursor, limit=50):
            return [call(module, device_in_call=live[0])], "next"

    def answers(request):
        sent.append(request)
        exact = {"type": "receipt", "state": "answered", "text": "Synthetic greeting",
                 "callId": request["call"]["engine_call_id"], "turns": 1,
                 "cleanup_acknowledged": True, "local_speech_acknowledged": True}
        if variant == "unanswered":
            exact.update(state="unanswered", turns=0, text="")
        elif variant == "foreign":
            exact["callId"] = "foreign"
        elif variant == "missing_id":
            exact.pop("callId")
        elif variant == "malformed_type":
            exact["type"] = ["receipt"]
        elif variant == "malformed_turns":
            exact["turns"] = True
        elif variant == "zero_turns":
            exact["turns"] = 0
        elif variant == "cleanup_unknown":
            exact["cleanup_acknowledged"] = False
        elif variant == "legacy":
            exact.pop("cleanup_acknowledged")
        elif variant == "pcm_unknown":
            exact["local_speech_acknowledged"] = False
        elif variant == "pcm_missing":
            exact.pop("local_speech_acknowledged")
        elif variant == "missing_receipt":
            return None
        elif variant == "answer_exception":
            raise TimeoutError("synthetic missing receipt")
        return exact

    class Vault:
        def load(self, credential_ref, *, user_id, provider):
            return {"homeserver": "https://matrix.example", "access_token": "t",
                    "matrix_user_id": OWN, "device_id": "D"}

    projected = []
    worker = module.MatrixInboundCallWorker(
        Service(), allowed_accounts=(OWN,), rtc_auth_url="https://rtc.example/sfu/get",
        reader_factory=lambda account, secret: Reader(account, secret),
        answers=answers, vault=Vault())
    worker._project_verified_history = lambda record, **kw: projected.append(record)
    verified = variant == "exact"
    assert worker.poll_once() == (1 if verified else 0)
    assert len(sent) == 1
    assert sent[0]["call"]["caller"] == CALLER
    if verified:
        assert len(projected) == 1
        assert projected[0]["status"] == "sent" and projected[0]["answered"] is True
        assert projected[0]["call_id"] == call(module).receipt_id("matrix:1")
        assert projected[0]["engine_call_id"] == sent[0]["call"]["engine_call_id"]
    else:
        assert projected == []
    assert not list(root.rglob("call.json"))
    # A live own membership is the only reason not to answer the same call again.
    live[0] = True
    assert worker.poll_once() == 0
    restarted = module.MatrixInboundCallWorker(
        Service(), allowed_accounts=(OWN,), rtc_auth_url="https://rtc.example/sfu/get",
        reader_factory=lambda account, secret: Reader(account, secret),
        answers=answers, vault=Vault())
    restarted._project_verified_history = lambda record, **kw: projected.append(record)
    assert restarted.poll_once() == 0
    assert len(sent) == 1


def _sync_payload(room_id, caller, own):
    """A realistic /sync answer: the room id is in the envelope, not the event."""
    return {
        "next_batch": "s2",
        "rooms": {"join": {room_id: {
            "timeline": {"events": [
                {"type": "org.matrix.msc3401.call.member", "event_id": "$m1",
                 "state_key": "_" + caller + "_DEV_m.call", "sender": caller,
                 "origin_server_ts": int(time.time() * 1000),
                 "content": {"call_id": "mcall1", "expires": 240000,
                             "foci_preferred": [{"type": "livekit",
                                                 "livekit_service_url": "https://rtc.example/sfu/get"}]}},
                {"type": "org.matrix.msc4075.rtc.notification", "event_id": "$r1",
                 "sender": caller, "origin_server_ts": 1700000000000,
                 "content": {"m.mentions": {"user_ids": [own]}}},
            ]},
            "state": {"events": [
                {"type": "m.room.member", "state_key": own, "sender": own,
                 "content": {"membership": "join"}},
                {"type": "m.room.member", "state_key": caller, "sender": caller,
                 "content": {"membership": "join"}},
            ]},
        }}},
    }


def test_the_reader_uses_the_room_envelope_and_the_callers_own_membership():
    module = load()
    payload = _sync_payload(ROOM, CALLER, OWN)

    class Response:
        def __init__(self, value):
            self.value = value

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.value).encode()

    def runner(request, timeout):
        if request.full_url.endswith("/state"):
            return Response(payload["rooms"]["join"][ROOM]["timeline"]["events"][:1])
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    calls, nxt = reader.poll("s1")
    assert nxt == "s2"
    assert len(calls) == 1
    call = calls[0]
    assert call.room_id == ROOM
    assert call.caller == CALLER
    assert call.joined == tuple(sorted((OWN, CALLER)))
    assert call.focus["livekit_service_url"] == "https://rtc.example/sfu/get"


def test_the_reader_falls_back_to_the_persistent_room_members():
    module = load()
    payload = _sync_payload(ROOM, CALLER, OWN)
    payload["rooms"]["join"][ROOM].pop("state")

    class Response:
        def __init__(self, value):
            self.value = value

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.value).encode()

    def runner(request, timeout):
        if "joined_members" in request.full_url:
            return _MembersResponse()
        if request.full_url.endswith("/state"):
            return Response(payload["rooms"]["join"][ROOM]["timeline"]["events"][:1])
        return Response(payload)

    class _MembersResponse:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps({"joined": {OWN: {}, CALLER: {}}}).encode()

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    calls, _nxt = reader.poll("s1")
    assert len(calls) == 1
    assert calls[0].joined == tuple(sorted((OWN, CALLER)))


def test_the_receipt_identity_follows_the_call_not_the_device():
    module = load()
    # The same call keeps its membership id across its notifications.
    first = call(module, event_id="$ring1", membership_id="M1", caller_device="DEV")
    second = call(module, event_id="$ring2", membership_id="M1", caller_device="DEV")
    assert first.receipt_id("matrix:1") == second.receipt_id("matrix:1")
    # A new call on the same device publishes a new membership id.
    other = call(module, event_id="$ring3", membership_id="M2", caller_device="DEV")
    assert other.receipt_id("matrix:1") != first.receipt_id("matrix:1")


def test_the_reader_checks_our_own_live_device_membership():
    module = load()
    payload = _sync_payload(ROOM, CALLER, OWN)
    now_ms = int(time.time() * 1000)
    live = {"application": "m.call", "call_id": "", "device_id": "D", "expires": 240000,
            "foci_preferred": [{"type": "livekit",
                                "livekit_service_url": "https://rtc.example/sfu/get"}]}

    def own(content, *, ts=now_ms, device="D"):
        return {"type": module.MEMBER, "event_id": "$own1",
                "state_key": "_" + OWN + "_" + device + "_m.call", "sender": OWN,
                "origin_server_ts": ts, "content": content}

    state = [own(live)]

    class Response:
        def __init__(self, value):
            self.value = value

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.value).encode()

    def runner(request, timeout):
        if request.full_url.endswith("/state"):
            return Response(payload["rooms"]["join"][ROOM]["timeline"]["events"][:1] + state)
        if request.full_url.endswith("/account/whoami"):
            return Response({"user_id": OWN, "device_id": "D"})
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner)
    calls, _ = reader.poll("s1")
    assert len(calls) == 1 and calls[0].device_in_call is True
    assert calls[0].own_device == "D"
    state[:] = [own({})]
    calls, _ = reader.poll("s1")
    assert len(calls) == 1 and calls[0].device_in_call is False
    state[:] = [own(live, ts=now_ms - 300000)]
    calls, _ = reader.poll("s1")
    assert len(calls) == 1 and calls[0].device_in_call is False
    state[:] = [own(live, device="OTHER")]
    calls, _ = reader.poll("s1")
    assert len(calls) == 1 and calls[0].device_in_call is False
    assert calls[0].own_device == "D"


@pytest.mark.parametrize("replacement", ["absent", "cleared", "new_session"])
def test_a_ring_cannot_answer_after_its_referenced_membership_is_replaced(replacement):
    module = load()
    now_ms = int(time.time() * 1000)
    member = {
        "type": module.MEMBER, "event_id": "$m1",
        "state_key": "_" + CALLER + "_DEV_m.call", "sender": CALLER,
        "origin_server_ts": now_ms - 1000,
        "content": {"call_id": "mcall1", "expires": 240000,
                    "membershipID": "session-1",
                    "foci_preferred": [{"type": "livekit",
                                        "livekit_service_url": "https://rtc.example/sfu/get"}]},
    }
    ring = {
        "type": module.RING, "event_id": "$r1", "sender": CALLER,
        "origin_server_ts": now_ms,
        "content": {"m.mentions": {"user_ids": [OWN]},
                    "m.relates_to": {"event_id": "$m1", "rel_type": "m.reference"},
                    "notification_type": "ring"},
    }
    replacements = {
        "cleared": {"type": module.MEMBER, "event_id": "$clear",
                    "state_key": member["state_key"], "sender": CALLER,
                    "origin_server_ts": now_ms, "content": {}},
        "new_session": {"type": module.MEMBER, "event_id": "$m2",
                         "state_key": member["state_key"], "sender": CALLER,
                         "origin_server_ts": now_ms,
                         "content": {"call_id": "mcall1", "expires": 240000,
                                     "membershipID": "session-2",
                                     "foci_preferred": [{"type": "livekit",
                                                         "livekit_service_url": "https://rtc.example/sfu/get"}]}},
    }
    current = [replacements[replacement]] if replacement != "absent" else []
    joined = [
        {"type": "m.room.member", "state_key": OWN, "sender": OWN,
         "content": {"membership": "join"}},
        {"type": "m.room.member", "state_key": CALLER, "sender": CALLER,
         "content": {"membership": "join"}},
    ]
    payload = {"next_batch": "s3", "rooms": {"join": {ROOM: {
        "timeline": {"events": [member, ring]}, "state": {"events": joined}}}}}

    class Response:
        def __init__(self, value):
            self.value = value
        def __enter__(self):
            return self
        def __exit__(self, *args):
            return False
        def read(self):
            return json.dumps(self.value).encode()

    def runner(request, timeout):
        if "/event/" in request.full_url:
            return Response(member)
        if request.full_url.endswith("/state"):
            return Response(joined + current)
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN,
                                     runner=runner, own_device="D")
    calls, cursor = reader.poll("s2")
    assert cursor == "s3"
    assert calls == []


def test_the_reader_finds_the_call_membership_in_the_room_state():
    """In production the call membership is a state event published before the ring.

    The ring arrives in the timeline of a sync delta; the call membership that
    carries the LiveKit focus is a state event of the room and is therefore not
    part of that delta. The reader has to take it from the room state, or the
    call would be lost while the sync cursor moves on.
    """
    module = load()
    payload = _sync_payload(ROOM, CALLER, OWN)
    room = payload["rooms"]["join"][ROOM]
    membership = [event for event in room["timeline"]["events"]
                  if event["type"] == "org.matrix.msc3401.call.member"]
    room["timeline"]["events"] = [event for event in room["timeline"]["events"]
                                   if event["type"] != "org.matrix.msc3401.call.member"]
    state = list(room["state"]["events"]) + membership

    class Response:
        def __init__(self, payload):
            self.payload = payload

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.payload).encode()

    def runner(request, timeout):
        if request.full_url.endswith("/state"):
            return Response(state)
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    calls, nxt = reader.poll("s1")
    assert nxt == "s2"
    assert len(calls) == 1
    call = calls[0]
    assert call.caller == CALLER
    assert call.focus["livekit_service_url"] == "https://rtc.example/sfu/get"
    assert call.joined == tuple(sorted((OWN, CALLER)))


def test_the_reader_answers_a_ring_that_arrives_after_its_call_membership():
    """The call membership and the ring need not arrive in the same batch.

    The membership is a state event published before the ring, so a sync may
    carry it in one batch and the ring in the next one. The ring references
    its own membership event, so the reader resolves the exact membership of
    that ring instead of dropping it with the batch that carried it.
    """
    module = load()
    now_ms = int(time.time() * 1000)
    member_event = {
        "type": "org.matrix.msc3401.call.member", "event_id": "$m1",
        "state_key": "_" + CALLER + "_DEV_m.call", "sender": CALLER,
        "origin_server_ts": now_ms,
        "content": {"call_id": "mcall1", "expires": 240000,
                    "membershipID": "session-1",
                    "foci_preferred": [{"type": "livekit",
                                        "livekit_service_url": "https://rtc.example/sfu/get"}]},
    }
    ring_event = {
        "type": "org.matrix.msc4075.rtc.notification", "event_id": "$r1",
        "sender": CALLER, "origin_server_ts": now_ms + 1000,
        "content": {"m.mentions": {"user_ids": [OWN]},
                    "m.relates_to": {"event_id": "$m1", "rel_type": "m.reference"},
                    "notification_type": "ring"},
    }
    room_state = [
        {"type": "m.room.member", "state_key": OWN, "sender": OWN,
         "content": {"membership": "join"}},
        {"type": "m.room.member", "state_key": CALLER, "sender": CALLER,
         "content": {"membership": "join"}},
        member_event,
    ]
    batches = {
        # The membership was published in an earlier batch and is only in the
        # room state now; the ring arrives in the next one.
        "s1": {"next_batch": "s2", "rooms": {"join": {ROOM: {
            "timeline": {"events": []}, "state": {"events": room_state[:2]}}}}},
        "s2": {"next_batch": "s3", "rooms": {"join": {ROOM: {
            "timeline": {"events": [ring_event]}, "state": {"events": room_state}}}}},
    }

    class Response:
        def __init__(self, payload):
            self.payload = payload

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.payload).encode()

    def runner(request, timeout):
        url = request.full_url
        if "/sync" in url:
            since = "s1" if "since=s0" in url else "s2"
            return Response(batches[since])
        if "/event/" in url:
            return Response(member_event)
        if url.endswith("/state"):
            return Response(room_state)
        return Response({"joined": {OWN: {}, CALLER: {}}})

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    # The first batch carries the membership only: no call yet.
    first, cursor = reader.poll("s0")
    assert first == []
    assert cursor == "s2"
    # The ring arrives in the next batch and resolves its own membership.
    calls, cursor = reader.poll(cursor)
    assert cursor == "s3"
    assert len(calls) == 1
    call = calls[0]
    assert call.room_id == ROOM
    assert call.caller == CALLER
    assert call.call_id == "mcall1"
    assert call.membership_id == "session-1"
    assert call.caller_device == "DEV"
    assert call.focus["livekit_service_url"] == "https://rtc.example/sfu/get"
    assert call.joined == tuple(sorted((OWN, CALLER)))
    # The call is admitted inside its own lifetime.
    assert module.admit_call(call, own_user_id=OWN, allowed_accounts=(OWN,),
                             now=now_ms / 1000 + 1) is None
    assert module.admit_call(call, own_user_id=OWN, allowed_accounts=(OWN,),
                             now=now_ms / 1000 + 242) == "call_expired"


@pytest.mark.parametrize("since", [None, "s1"])
def test_the_reader_answers_the_call_form_of_a_real_client(since):
    """A real client publishes the call membership and no notification.

    The owner client sends only the call membership of the caller; the ring
    notification is absent. The intake has to recognise the call from the
    membership, or the call stays unanswered.
    """
    module = load()
    now_ms = int(time.time() * 1000)
    membership = {
        "type": "org.matrix.msc3401.call.member", "event_id": "$m1",
        "state_key": "_" + CALLER + "_9KrATrt4uw_m.call", "sender": CALLER,
        "origin_server_ts": now_ms,
        "content": {"application": "m.call", "call_id": "", "device_id": "9KrATrt4uw",
                    "expires": 14400000, "membershipID": "session-1",
                    "foci_preferred": [{"type": "livekit",
                                        "livekit_service_url": "https://rtc.chat.bezrabotnyi.com/sfu/get"}]},
    }
    payload = {
        "next_batch": "s2",
        "rooms": {"join": {ROOM: {
            # The membership arrives as a state event; there is no ring.
            "state": {"events": [membership]},
            "timeline": {"events": []},
        }}},
    }

    class Response:
        def __init__(self, payload):
            self.payload = payload

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.payload).encode()

    def runner(request, timeout):
        if request.full_url.endswith("/state"):
            return Response([membership])
        if request.full_url.endswith("/joined_members"):
            return Response({"joined": {OWN: {}, CALLER: {}}})
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    calls, cursor = reader.poll(since)
    assert cursor == "s2"
    assert len(calls) == 1
    call = calls[0]
    assert call.caller == CALLER
    assert call.membership_id == "session-1"
    assert call.caller_device == "9KrATrt4uw"
    assert call.focus["livekit_service_url"].startswith("https://rtc.chat.bezrabotnyi.com")
    # The call of a real client is admitted in a one-to-one room.
    assert module.admit_call(call, own_user_id=OWN, allowed_accounts=(OWN,),
                             now=now_ms / 1000 + 1) is None


def test_a_new_call_of_the_same_device_is_not_the_previous_call():
    """The state key of a device is constant; the session identifies a call."""
    module = load()
    membership = {
        "type": "org.matrix.msc3401.call.member", "event_id": "$m2",
        "state_key": "_" + CALLER + "_DEV_m.call", "sender": CALLER,
        "origin_server_ts": int(time.time() * 1000),
        "content": {"application": "m.call", "call_id": "", "device_id": "DEV",
                    "expires": 14400000, "membershipID": "session-2",
                    "foci_preferred": [{"type": "livekit",
                                        "livekit_service_url": "https://rtc.example/sfu/get"}]},
    }
    payload = {"next_batch": "s2", "rooms": {"join": {ROOM: {
        "state": {"events": [membership]}, "timeline": {"events": []}}}}}

    class Response:
        def __init__(self, payload):
            self.payload = payload

        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

        def read(self):
            return json.dumps(self.payload).encode()

    def runner(request, timeout):
        if request.full_url.endswith("/state"):
            return Response([membership])
        if request.full_url.endswith("/joined_members"):
            return Response({"joined": {OWN: {}, CALLER: {}}})
        return Response(payload)

    reader = module.MatrixCallReader("https://matrix.example", "t", OWN, runner=runner, own_device="D")
    calls, _ = reader.poll("s1")
    assert len(calls) == 1
    # The same device with a new session is a new call.
    assert calls[0].membership_id == "session-2"
    assert module._call_identity(membership) == "session-2"
