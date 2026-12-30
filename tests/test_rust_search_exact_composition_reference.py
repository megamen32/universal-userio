"""Existing actual indexed exact page and full search hit projection, synthetic only."""
import json
from pathlib import Path
import sqlite3
from threading import RLock

from universal_userio.search import normalize, _message_scope, _exact_message_rows, _fts_terms, _hit
from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


def reference(store, case):
    normalized = normalize(case["query"])
    tokens = normalized[:256].split()
    if not tokens or len(normalized[:256]) < 2:
        return []
    where, args = _message_scope(None, user_id=case["owner"], source=case["source"],
        account_ref=case["account_ref"], conversation_ids=case["conversation_ids"] or [])
    exact, _ = _fts_terms(tokens, evaluator=None)
    assert exact  # this candidate deliberately supports indexed text only
    rows = _exact_message_rows(store, where, args, tokens, offset=case["offset"],
                               limit=case["limit"], db=store._connection, exact_match=exact)
    return [_hit(store, case["owner"], dict(row), kind="exact", score=1.0,
                 base_url=case["base_url"]) for row in rows]


def fixture():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    store._connection.executescript((FIXTURE / "search_exact_composition.sql").read_text())
    return store


def test_native_exact_search_composition_reference():
    store = fixture()
    try:
        # All except intentional stale witness are current trigger-normalized.
        for row in store._connection.execute("SELECT d.id,d.text,m.body,m.sender FROM search_documents d JOIN messages m ON m.rowid=d.message_rowid"):
            expected = normalize(row["body"] + " " + row["sender"])
            assert (row["text"] != expected) if row["id"] == 105 else (row["text"] == expected)
        for case in [case for filename in ("search_exact_composition.json", "search_exact_composition_filters.json")
                     for case in json.loads((FIXTURE / filename).read_text())]:
            assert json.dumps(reference(store,case),sort_keys=True,ensure_ascii=False) == json.dumps(case["expected_python"],sort_keys=True,ensure_ascii=False),case["name"]
    finally:
        store._connection.close()
