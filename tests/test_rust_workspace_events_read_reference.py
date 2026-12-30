"""Exact legacy workspace cursor/page versus native SQL, disposable DB only."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


@pytest.mark.parametrize("owner,after,limit,ids,head,cursor", [
    ("owner-a", 0, 2, [1,3], 9, 3),
    ("owner-a", 3, 100, [4], 9, 4),
    ("owner-a", 4, 100, [], 9, 4),
    ("owner-a", 99, 1, [], 9, 99),
    ("owner-b", 0, 100, [2], 10, 2),
    ("missing", 0, 100, [], 0, 0),
])
def test_workspace_cursor_page_parity(owner, after, limit, ids, head, cursor):
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/workspace_events_read.sql").read_text())
        db.execute("PRAGMA query_only=ON")
        old = store.workspace_events(after=after, limit=limit, user_id=owner)
        assert [x["seq"] for x in old["events"]] == ids
        assert old["cursor"] == cursor
        assert old["head"] == head
        native_head = db.execute((NATIVE / "src/workspace_events_head.sql").read_text(),
                                 (owner,)).fetchone()[0]
        rows = [dict(x) for x in db.execute((NATIVE / "src/workspace_events_page.sql").read_text(),
                                          (owner,after,limit))]
        assert {"events":rows, "cursor":rows[-1]["seq"] if rows else after,
                "head":native_head} == old
        assert db.execute("SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL").fetchone()[0] == 0
    finally:
        db.close()

def test_native_verified_workspace_event_path_uses_existing_opened_store():
    source = (NATIVE / "src/verified_raw_read.rs").read_text()
    dispatch = source.split("pub(crate) fn serve_verified_raw_read_with_context", 1)[1]
    dispatch = dispatch.split("fn verified_raw_request", 1)[0]
    gate = dispatch.index("verified_raw_request(method, raw_target, fact)")
    route = dispatch.index('if parsed.path == "/v1/workspace/events"')
    call = dispatch.index("workspace_events_read::serve_workspace_events(")
    assert gate < route < call
    assert "let Some(opened) = context else {" in dispatch[route:call]
    normalized_args = " ".join(dispatch[call:].split())
    assert "opened.store(), method, raw_target, Some(&admission)" in normalized_args
    # Reuse the standalone exact owner/read/query/cursor handler. No
    # alternate authority, connector or public route is constructed here.
    assert "VerifiedReadDecision::DirectOwner" not in dispatch
    assert "AdmittedOwner::" not in dispatch
