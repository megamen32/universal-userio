"""Synthetic reference for the non-phone stored selection, not full GET parity."""
from pathlib import Path

from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/ordinary_stored_history.sql"


def test_ordinary_stored_history_reference(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "synthetic.sqlite")
    try:
        with store._lock, store._connection:
            store._connection.executescript(FIXTURE.read_text())
        record = store.conversation("alias", user_id="owner-a")
        assert record["id"] == "raw%2Fid"
        messages = record["messages"]
        assert [m["message_id"] for m in messages] == [f"m{i:03}" for i in range(1, 201)]
        assert messages[-1] == {
            "source": "telegram", "message_id": "m200", "sender": "fixture",
            "body": "m200", "direction": "outgoing", "received_at": 10,
            "seen_at": 11, "edited_at": 12, "provider_read": 0,
        }
        assert messages[0]["provider_read"] is None
        assert [m["body"] for m in store.conversation("raw%2Fid", user_id="owner-b")["messages"]] == ["other"]
        for cid in ("raw/id", "foreign", "other-only", "chain"):
            assert store.conversation(cid, user_id="owner-a") is None
        assert store.conversation("phone", user_id="owner-a")["source"] == "phone"
        assert store.conversation("empty", user_id="owner-a")["messages"] == []
    finally:
        store._connection.close()
