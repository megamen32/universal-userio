"""Existing local mark_read_through transaction on the same Rust fixture."""
import sqlite3
from pathlib import Path
from threading import RLock
from unittest.mock import patch

import pytest

from universal_userio.store import SQLiteUserIOStore


def test_native_local_read_reference():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/local_read_effect.sql"
    db = store._connection

    def state():
        return [tuple(row) for row in db.execute("SELECT rowid,seen_at FROM messages ORDER BY rowid")]

    def apply(chat, msg, stamp, owner="owner-a"):
        with patch("universal_userio.store.time.time", return_value=stamp):
            return store.mark_read_through(chat, msg, user_id=owner)

    try:
        db.executescript(fixture.read_text())
        initial = state()
        db.executescript("""CREATE TRIGGER fixture_fail AFTER UPDATE ON messages WHEN NEW.message_id='m2'
                               BEGIN SELECT RAISE(FAIL, 'synthetic rollback fixture'); END;""")
        with pytest.raises(sqlite3.IntegrityError):
            apply("canonical", "m2", 10)
        assert state() == initial
        db.executescript("DROP TRIGGER fixture_fail;")
        assert apply("old", "m2", 10) == 2
        assert state() == [(1,10),(2,10),(3,None),(4,None),(5,None),(6,5),(7,None),(8,None),(9,None),(11,None)]
        assert apply("canonical", "m1", 20) == 0
        assert apply("canonical", "m2", 21) == 0
        assert apply("canonical", "m3", 30) == 1
        assert apply("canonical", "later", 40) == 1
        final = [(1,10),(2,10),(3,30),(4,None),(5,None),(6,5),(7,40),(8,None),(9,None),(11,None)]
        assert state() == final
        for msg in ("deleted", "other-only", "missing"):
            with pytest.raises(ValueError, match="message does not belong to this conversation"):
                apply("canonical", msg, 50)
            assert state() == final
    finally:
        db.close()
