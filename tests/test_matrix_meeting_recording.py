import time

from universal_userio import messenger_max_media
from universal_userio.matrix_meetings import MatrixMeetings, MatrixRTCRecordingTransport


class FakeRoom:
    def __init__(self):
        self.join_calls = []
        self.left = False
        self._pcm = b"\x01\x02" * 16000

    def authorize(self):
        return True

    def join(self, **kwargs):
        self.join_calls.append(kwargs)

    def remote_tracks(self):
        return [
            {"participant_id": "test-participant-a", "pcm": self._pcm},
            {"participant_id": "test-participant-b", "pcm": self._pcm},
            {"participant_id": "test-participant-c", "pcm": self._pcm},
        ]

    def participant_count(self):
        return 0 if self.left else 3

    def leave(self):
        self.left = True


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


def test_matrix_group_recording_is_muted_and_leaves_on_explicit_stop(tmp_path, monkeypatch):
    room = FakeRoom()
    service = Service()
    transcribe_calls = []

    def transcribe(audio, mime, *, diarize):
        transcribe_calls.append((audio, mime, diarize))
        return {
            "transcript": "synthetic group text",
            "diarization": {
                "speaker_text": "SPEAKER_00: synthetic group text",
                "segments": [{"start": 0, "end": 1, "speaker": "SPEAKER_00",
                              "text": "synthetic group text"}],
            },
        }

    monkeypatch.setattr(messenger_max_media, "transcribe", transcribe)
    meetings = MatrixMeetings(
        service,
        tmp_path,
        transport_factory=lambda **kwargs: MatrixRTCRecordingTransport(
            room, account_ref=kwargs["account_ref"], room_id=kwargs["room_id"]
        ),
    )
    started = meetings.start(
        user_id="synthetic-owner",
        account_ref="matrix:test-recorder",
        room_id="!synthetic-room:test",
        request_id="synthetic-matrix-request-001",
        max_seconds=30,
    )
    wait_for(lambda: meetings.get(started["id"], "synthetic-owner")["status"] == "recording")
    duplicate = meetings.start(
        user_id="synthetic-owner",
        account_ref="matrix:test-recorder",
        room_id="!synthetic-room:test",
        request_id="synthetic-matrix-request-001",
        max_seconds=30,
    )
    assert duplicate["id"] == started["id"]
    assert len(room.join_calls) == 1
    meetings.stop(started["id"], "synthetic-owner")
    wait_for(lambda: meetings.get(started["id"], "synthetic-owner")["status"] == "recorded")

    record = meetings.get(started["id"], "synthetic-owner")
    assert len(record["tracks"]) == 3
    assert len(transcribe_calls) == 3
    assert record["conversation_id"] == "one-owned-matrix-recording-conversation"
    assert room.left
    assert room.join_calls == [{
        "muted": True,
        "camera": False,
        "display_name": "UserIO recorder",
    }]
    assert record["mic_enabled"] is False
    assert record["camera_enabled"] is False


def test_matrix_unknown_join_is_not_repeated(tmp_path):
    class RejectingRoom(FakeRoom):
        def join(self, **kwargs):
            self.join_calls.append(kwargs)
            raise RuntimeError("synthetic transport loss")

    room = RejectingRoom()
    meetings = MatrixMeetings(
        Service(),
        tmp_path,
        transport_factory=lambda **kwargs: MatrixRTCRecordingTransport(
            room, account_ref=kwargs["account_ref"], room_id=kwargs["room_id"]
        ),
    )
    started = meetings.start(
        user_id="synthetic-owner",
        account_ref="matrix:test-recorder",
        room_id="!synthetic-room:test",
        request_id="synthetic-matrix-request-002",
        max_seconds=30,
    )
    wait_for(lambda: meetings.get(started["id"], "synthetic-owner")["status"] == "failed")
    duplicate = meetings.start(
        user_id="synthetic-owner",
        account_ref="matrix:test-recorder",
        room_id="!synthetic-room:test",
        request_id="synthetic-matrix-request-002",
        max_seconds=30,
    )
    assert duplicate["id"] == started["id"]
    assert len(room.join_calls) == 1
