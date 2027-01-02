"""Compare native SQL against actual existing notification selection, no send."""
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

import pytest

from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


@pytest.mark.parametrize("owner,ids,expected", [
    ("owner-a", ["same", "seen", "approved", "rejected", "missing",
                 "pending-receipt", "same", "foreign-only"],
     ["same", "pending-receipt", "same"]),
    ("owner-b", ["same", "foreign-only", "pending-receipt"], ["foreign-only"]),
    ("missing", ["same", "foreign-only"], []),
])
def test_native_notification_selection_reference(owner, ids, expected):
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/draft_notification_read.sql").read_text())
        db.execute("PRAGMA query_only=ON")
        seen = []
        store.conversation = lambda cid, *, user_id: {"id": cid}
        service = UserIOService.__new__(UserIOService)
        service._store = store
        service.draft_notifier = SimpleNamespace(
            notify=lambda *, user_id, conversation, drafts: seen.extend(
                (d.id, d.conversation_id, d.body, d.status, d.receipt) for d in drafts))
        service._notify_drafts_if_still_proposed(ids, user_id=owner)
        assert [x[0] for x in seen] == expected
        marker_query = (NATIVE / "src/draft_browser_notified.sql").read_text()
        candidate_query = (NATIVE / "src/draft_notification_candidate.sql").read_text()
        actual = []
        for id_ in ids:
            marker = db.execute(marker_query, (owner, id_)).fetchone()
            assert bool(marker and marker[0]) == store.draft_browser_notified(id_, user_id=owner)
            row = db.execute(candidate_query, (owner, id_)).fetchone()
            if row is not None:
                actual.append(tuple(row))
        assert actual == seen
    finally:
        db.close()
