"""Exact legacy browser marker lifecycle versus native SQL on disposable memory."""
import sqlite3
from pathlib import Path
from threading import RLock
from unittest.mock import patch

import pytest

from universal_userio.store import SQLiteUserIOStore

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


def fixture():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript((NATIVE / "tests/fixtures/draft_notification_read.sql").read_text())
    db.executemany("INSERT INTO drafts VALUES ('owner-a',?,'chat-a','fictional','proposed',NULL,NULL)",
                   [(f"bulk-{n}",) for n in range(205)])
    db.commit()
    return store


def legacy(store, owner, ids, stamp):
    with patch("universal_userio.store.time.time", return_value=stamp):
        return store.mark_drafts_browser_notified(ids, user_id=owner)


def native(store, owner, ids, stamp):
    query = (NATIVE / "src/draft_browser_mark.sql").read_text()
    with store._connection:
        return sum(store._connection.execute(query, (stamp, owner, draft_id)).rowcount
                   for draft_id in list(dict.fromkeys(x.strip() for x in ids if x.strip()))[:200])


def state(store):
    return [tuple(row) for row in store._connection.execute(
        "SELECT * FROM drafts ORDER BY user_id,id")]


def test_marker_selection_limit_and_idempotence():
    a, b = fixture(), fixture()
    try:
        cases = [
            ("owner-a", ["  same ", "\x1c", "\u2003pending-receipt\x1f", "same", "seen",
                         "approved", "rejected", "missing", "foreign-only"], 12.5, 2),
            ("owner-a", ["same", "pending-receipt"], 14, 0),
            ("owner-b", ["same", "foreign-only", "bulk-0"], 15, 1),
            ("missing", ["same", "foreign-only"], 16, 0),
            ("owner-a", ["bulk-0", "bulk-0"] + [f"bulk-{n}" for n in range(1,205)], 17, 200),
            ("owner-a", ["bulk-200", "bulk-201", "bulk-202", "bulk-203", "bulk-204"], 18, 5),
            ("owner-a", ["", " ", "\x1c"], 19, 0),
        ]
        for owner, ids, stamp, count in cases:
            assert legacy(a, owner, ids, stamp) == count
            assert native(b, owner, ids, stamp) == count
            assert state(a) == state(b)
    finally:
        a._connection.close()
        b._connection.close()


def test_marker_rollback_rejects_partial_commit():
    a, b = fixture(), fixture()
    try:
        for store, operation in ((a, legacy), (b, native)):
            db = store._connection
            db.executescript("""CREATE TRIGGER fixture_fail AFTER UPDATE ON drafts
                                 WHEN NEW.id='pending-receipt'
                                 BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;""")
            before = state(store)
            with pytest.raises(sqlite3.IntegrityError):
                operation(store, "owner-a", ["same", "pending-receipt"], 42)
            assert state(store) == before
            db.executescript("DROP TRIGGER fixture_fail")
            assert operation(store, "owner-a", ["same", "pending-receipt"], 43) == 2
        assert state(a) == state(b)
    finally:
        a._connection.close()
        b._connection.close()
