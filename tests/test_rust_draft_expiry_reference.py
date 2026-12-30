"""Existing owner-wide expiry on the same synthetic Rust lifecycle fixture."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore


def test_native_draft_expiry_reference():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    db = store._connection
    db.row_factory = sqlite3.Row
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/draft_expiry.sql"

    def snapshot():
        return [[tuple(row) for row in db.execute(f"SELECT * FROM {table} ORDER BY user_id,2")]
                for table in ("drafts", "workspace_triage", "draft_context_snapshots", "draft_reply_origins")]

    try:
        db.executescript(fixture.read_text())
        before = snapshot()
        db.executescript("""CREATE TRIGGER expiry_failure AFTER DELETE ON drafts WHEN OLD.id='old'
                               BEGIN SELECT RAISE(FAIL,'synthetic rollback fixture'); END;""")
        with pytest.raises(sqlite3.IntegrityError):
            store.expire_proposed_drafts(now=300_000, user_id="owner-a")
        assert snapshot() == before
        db.executescript("DROP TRIGGER expiry_failure;")
        assert store.expire_proposed_drafts(now=300_000, user_id="owner-a") == 2
        after = snapshot()
        for index in (0, 2, 3):
            assert after[index] == [r for r in before[index]
                                     if r[:2] not in {("owner-a", "old"), ("owner-a", "boundary")}]
        assert after[1] == [
            ("owner-a", 1, '["fresh","\\u00e9clair"]', None, "none"),
            ("owner-a", 2, '["protected-sending","old"]', "protected-sending", "sending"),
            ("owner-a", 3, '["protected-sent","boundary"]', "protected-sent", "sent"),
            ("owner-a", 4, '[ "fresh" ]', "fresh", "none"),
            ("owner-a", 5, '["fresh"]', "fresh", "none"),
            ("owner-b", 1, '["old"]', "old", "none"),
        ]
        assert store.expire_proposed_drafts(now=300_000, user_id="owner-a") == 0
        assert store.expire_proposed_drafts(now=300_000, user_id="absent") == 0
        assert snapshot() == after
    finally:
        db.close()
