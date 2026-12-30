"""Actual Python local scoped routing metadata read/projection, no real store."""
import json
from pathlib import Path
import sqlite3
from threading import RLock
from universal_userio.source_projection import _routing_lexemes, routing_for
from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


def test_native_search_routing_reference():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript((FIXTURE / "search_routing.sql").read_text())
        for case in json.loads((FIXTURE / "search_routing.json").read_text()):
            result = _routing_lexemes(routing_for(store.attachments_for_message(
                source=case["source"], message_id=case["message"], user_id=case["owner"])))
            assert result == case["expected"], case["name"]
    finally:
        store._connection.close()
