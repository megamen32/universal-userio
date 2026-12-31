import time

import pytest

from universal_userio import messenger_max_media
from universal_userio.matrix_meetings import MatrixMeetings


class Store:
    def __init__(self):
        self.accounts = []

    def register_account(self, **kwargs):
        self.accounts.append(kwargs)


class Service:
    def __init__(self):
        self._store = Store()
        self.received = []

    def receive(self, message, **kwargs):
        self.received.append((message, kwargs))
        return "one-owned-matrix-recording-conversation", None


def wait_for(predicate, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.01)
    raise AssertionError("recording did not reach the expected state")


def test_mcp_uses_native_receive_only_room(tmp_path, monkeypatch):
    from universal_userio import matrix_meetings
    from dataclasses import replace
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    native = NativeFixture(monkeypatch)
    store = SQLiteUserIOStore(tmp_path / "synthetic.sqlite3")
    user, _ = store.create_user("synthetic-recorder", "synthetic-test-password")
    principal = replace(user, meeting_recorder=True)
    ref = native.account["id"]
    store.register_account(account_id=ref, provider="matrix", display_name="Synthetic",
                           can_read=True, can_reply=False,
                           credential_ref=native.account["credential_ref"], user_id=user.user_id)
    store.bind_channel_route(user_id=user.user_id, source=ref, route_id="matrix-read-only")
    service = UserIOService(store, None, None)
    mcp = UserIOMcpSurface(store, service, principal=principal)
    monkeypatch.setattr(matrix_meetings, "ROOT", tmp_path / "recordings")
    monkeypatch.setattr(messenger_max_media, "transcribe", lambda *_a, **_kw: {
        "transcript": "synthetic text", "diarization": {"speaker_text": "synthetic text"},
    })

    def call(op, arguments):
        payload = mcp.dispatch("tools/call", {"name": "userio.meetings.matrix." + op,
                                              "arguments": arguments}, principal=principal)
        assert payload["ok"], payload
        return payload["meeting"]

    args = {"account_ref": native.account["id"], "room_id": native.room_id,
            "request_id": "synthetic-native-recording-request"}
    recording = call("start", args)
    key = {"meeting_id": recording["id"]}
    wait_for(lambda: len(call("get", key)["tracks"]) == 4)
    call("stop", key)
    wait_for(lambda: call("get", key)["status"] == "recorded")
    result = call("get", key)
    assert len(result["tracks"]) == 4  # One participant with two publications.
    assert len(result["participants"]) == 3
    assert native.connects == 1
    assert native.left and not native.membership
    assert native.notice_before_connect
    assert result["mic_enabled"] is result["camera_enabled"] is False
    assert result["cleanup_pending"] is False
    conversation = store.conversation(result["conversation_id"], user_id=user.user_id)
    assert conversation["account_ref"] == ref
    assert len(conversation["messages"]) == 5
    assert sum("synthetic text" in m["body"] for m in conversation["messages"]) == 4
    assert store.conversation(result["conversation_id"], user_id=store.default_user_id) is None
    assert store.accounts(user_id=user.user_id)[0]["credential_ref"] == native.account["credential_ref"]
    assert call("start", args)["id"] == recording["id"]
    assert native.connects == 1


@pytest.mark.parametrize("reason", ["join_lost", "empty", "not_joined", "encrypted"])
def test_matrix_receipt_and_membership_cleanup(tmp_path, monkeypatch, reason):
    native = NativeFixture(monkeypatch, reason=reason)
    service = Service()
    service._store.accounts = lambda **_: [native.account]
    args = {"user_id": "synthetic-owner", "account_ref": native.account["id"],
            "room_id": native.room_id, "request_id": "synthetic-matrix-request-002"}
    meetings = MatrixMeetings(service, tmp_path)
    started = meetings.start(**args)
    restart = MatrixMeetings(service, tmp_path)
    expected = {"join_lost": "unknown", "empty": "no_audio",
                "not_joined": "failed", "encrypted": "failed"}[reason]
    wait_for(lambda: restart.get(started["id"], args["user_id"])["status"] == expected)
    record = restart.start(**args)
    assert record["id"] == started["id"]
    assert native.connects == (1 if reason in {"join_lost", "empty"} else 0)
    assert not native.membership
    assert native.notice_before_connect == (reason in {"join_lost", "empty"})
    assert record["cleanup_pending"] is False


def test_matrix_resumes_spool_without_a_second_join(tmp_path, monkeypatch):
    from universal_userio.matrix_meetings import matrix_recording_id

    native = NativeFixture(monkeypatch)
    service = Service()
    service._store.accounts = lambda **_: [native.account]
    monkeypatch.setattr(messenger_max_media, "transcribe", lambda *_a, **_kw: {
        "transcript": "recovered", "diarization": {"speaker_text": "recovered"},
    })
    owner, request_id = "synthetic-owner", "synthetic-interrupted-recording"
    identity = matrix_recording_id(owner, request_id)
    meetings = MatrixMeetings(service, tmp_path)
    record = dict(id=identity, owner=owner, request_id=request_id, account_ref=native.account["id"],
                  room_id=native.room_id, max_seconds=30, tracks=[], join_outcome="observed",
                  status="recording")
    meetings._save(record)
    folder = tmp_path / identity
    meetings._write_json(folder / "membership.json", {"user": native.own, "device": "DEVICE"})
    native.membership = {"membershipID": identity}
    meetings._spool(record).append("synthetic-publication", "synthetic-peer", b"\x00\x01" * 16000)
    meetings.resume()
    wait_for(lambda: meetings.get(identity, owner)["status"] == "recorded")
    assert meetings.get(identity, owner)["partial"] is True
    assert native.connects == 0 and not native.membership
    assert meetings.audio(identity, owner, 1).is_file()
    assert len(service.received) == 2


class NativeFixture:
    """Fake protocol boundary; no provider credentials or sockets."""
    room_id = "!synthetic-room:test"
    own = "@synthetic-recorder:test"
    focus = "https://rtc.invalid"
    account = {"id": "matrix:synthetic", "provider": "matrix", "enabled": True,
               "credential_ref": "connector:fake"}

    def __init__(self, monkeypatch, *, reason=None):
        import asyncio
        from types import SimpleNamespace as NS
        from universal_userio import matrix_rtc_recording as adapter

        self.reason = reason
        self.membership = {}
        self.connects = 0
        self.left = False
        self.notice_before_connect = False
        monkeypatch.setenv("USERIO_MATRIX_RTC_AUTH_URL", self.focus)
        monkeypatch.setattr(adapter.ConnectorSecrets, "load", lambda _, ref, **kwargs: {
            "matrix_user_id": self.own, "homeserver": "https://matrix.invalid",
            "access_token": "synthetic",
        })
        monkeypatch.setattr(adapter, "request_json", self.http)
        fixture = self

        class Room:
            def __init__(self):
                self.handlers = {}
                self.remote_participants = {}
                self.local_participant = NS(identity=fixture.own + ":DEVICE")

            def on(self, name, callback):
                self.handlers[name] = callback

            async def connect(self, _, __, options):
                assert options.auto_subscribe is True
                assert fixture.membership and fixture.notice_before_connect
                fixture.connects += 1
                if reason == "join_lost":
                    raise RuntimeError("synthetic connect acknowledgement lost")
                if reason == "empty":
                    return
                for n in range(3):
                    identity = "@synthetic-peer-" + str(n) + ":test:DEVICE"
                    peer = NS(identity=identity)
                    self.remote_participants[identity] = peer
                    for i in range(2 if n == 0 else 1):
                        self.handlers["track_subscribed"](
                            NS(kind=1), NS(sid=f"track-{n}-{i}", encryption_type=0), peer)

            async def disconnect(self):
                fixture.left = True

        class AudioStream:
            def __init__(self, _, **kwargs):
                assert kwargs["num_channels"] == 1 and kwargs["sample_rate"] == 16000

            async def __aiter__(self):
                yield NS(frame=NS(data=b"\x00\x01" * 16000))
                await asyncio.Event().wait()

            async def aclose(self):
                pass

        monkeypatch.setattr(adapter, "_sdk", lambda: NS(
            Room=Room, RoomOptions=NS, AudioStream=AudioStream,
            TrackKind=NS(KIND_AUDIO=1), EncryptionType=NS(NONE=0)))

    def http(self, url, token="", payload=None, method="GET"):
        if url.endswith("/account/whoami"):
            return {"user_id": self.own, "device_id": "DEVICE"}
        if url.endswith("/joined_members"):
            joined = {"@synthetic-peer:test": {}}
            if self.reason != "not_joined":
                joined[self.own] = {}
            return {"joined": joined}
        if url.endswith("/state"):
            if self.reason == "encrypted":
                return [{"type": "m.room.encryption"}]
            return [{
                "type": "org.matrix.msc3401.call.member", "sender": "@synthetic-peer:test",
                "state_key": "_synthetic",
                "origin_server_ts": int(time.time() * 1000),
                "content": {"application": "m.call", "scope": "m.room", "call_id": "",
                            "device_id": "PEER", "expires": 60000,
                            "foci_preferred": [{"type": "livekit", "livekit_service_url": self.focus,
                                                "livekit_alias": self.room_id}]},
            }]
        if url.endswith("/openid/request_token"):
            return {"synthetic": "openid"}
        if url.endswith("/sfu/get"):
            assert not token and payload["room"] == self.room_id
            return {"url": "wss://sfu.invalid", "jwt": "synthetic"}
        if "/send/m.room.message/" in url:
            assert method == "PUT" and payload["msgtype"] == "m.notice"
            assert payload["body"] == "UserIO recorder: подключается для записи звонка."
            self.notice_before_connect = True
            return {"event_id": "$synthetic"}
        if "/state/org.matrix.msc3401.call.member/" in url:
            if method == "PUT":
                self.membership = payload
                return {"event_id": "$synthetic"}
            return self.membership
        raise AssertionError("unexpected synthetic request")


def test_recording_limit_is_inclusive():
    from universal_userio.matrix_rtc_recording import end_reason

    assert end_reason(stopped=False, empty=False, elapsed=29, max_seconds=30) is None
    assert end_reason(stopped=False, empty=False, elapsed=30, max_seconds=30) == "limit"
