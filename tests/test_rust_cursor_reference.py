"""Actual Python local read-cursor reference on the same Rust SQL fixture."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore


def test_native_read_cursor_reference():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/read_cursor.sql"
    try:
        store._connection.executescript(fixture.read_text())
        for owner, conversation, message_id, expected in [
            ("owner-a", "canonical", "target", (11, 12.5, "incoming")),
            ("owner-a", "old", "target", (11, 12.5, "incoming")),
            ("owner-a", "old", "stale", None),
            ("owner-a", "chain", "target", None),
            ("owner-a", "chain", "stale", (12, 13.5, "outgoing")),
            ("owner-a", "canonical", "deleted", None),
            ("owner-a", "canonical", "different", None),
            ("owner-a", "canonical", "foreign-only", None),
            ("owner-a", "foreign-alias", "target", None),
            ("owner-a", "canonical", "none", None),
            ("owner-b", "old", "target", (21, 99.0, "outgoing")),
            ("owner-b", "canonical", "target", None),
            ("missing", "canonical", "target", None),
        ]:
            actual = store.read_cursor(conversation, message_id, user_id=owner)
            assert actual == (None if expected is None else dict(zip(
                ("rowid", "received_at", "direction"), expected)))
        store._connection.execute("DROP TABLE messages")
        with pytest.raises(sqlite3.OperationalError):
            store.read_cursor("canonical", "target", user_id="owner-a")
    finally:
        store._connection.close()
