"""Actual MatrixReader sync request/order reference; fake runner only."""
import json
import pytest

from universal_userio.channels.matrix import MatrixReader as Reader


def fixture(data, rooms):
    calls = []

    class Response:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            pass

        def read(self):
            return json.dumps(data).encode()

    def runner(request, timeout):
        calls.append((request.get_method(), request.full_url, timeout,
                      request.get_header("Authorization") == "Bearer fictional"))
        return Response()

    return Reader("https://fixture.invalid/base/", "fictional", rooms,
                  "fixture-own", runner=runner), calls


def event(label):
    return {"event_id": "$" + label, "sender": "fixture",
            "type": "m.room.message", "content": {"msgtype": "m.text", "body": label}}


def test_sync_fixed_request_and_wire_room_order():
    reader, calls = fixture({"next_batch": "n", "rooms": {"join": {
        "z": {"timeline": {"events": [None, event("Z")]}},
        "foreign": {"timeline": None},
        "a": {"timeline": {"events": [event("A")]}},
    }}}, ("z", "a"))
    rows, cursor = reader.poll("prior /?~")
    assert cursor == "n" and [(row.room_id, row.body) for row in rows] == [("z", "Z"), ("a", "A")]
    assert calls == [("GET", "https://fixture.invalid/base/_matrix/client/v3/sync?timeout=0&since=prior+%2F%3F~", 30, True)]


def test_initial_sync_receipt_only():
    reader, calls = fixture({"next_batch": "n", "rooms": {"join": {
        "bad": {"timeline": None}
    }}}, ("*",))
    assert reader.poll(None) == ([], "n")
    assert calls == [("GET", "https://fixture.invalid/base/_matrix/client/v3/sync?timeout=0", 30, True)]


@pytest.mark.parametrize("data", [{"next_batch": 0}, {"next_batch": "n", "rooms": {"join": []}}])
def test_bad_sync_envelope_fails_after_one_request(data):
    reader, calls = fixture(data, ("*",))
    with pytest.raises(RuntimeError, match="invalid Matrix sync response"):
        reader.poll(None)
    assert len(calls) == 1
