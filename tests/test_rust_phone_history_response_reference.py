"""Actual Python local store-page reference; not the enriched public HTTP route."""
import json
from pathlib import Path
import sqlite3
from threading import RLock

from universal_userio.store import SQLiteUserIOStore


def test_native_phone_history_response_reference():
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript((fixture / "phone_history_response.sql").read_text())
        for case in json.loads((fixture / "phone_history_response.json").read_text()):
            # The existing HTTP route maps these two expected failures before
            # any success enrichment; compare only the store-page JSON shape.
            try:
                result = store.phone_history_page(case["conversation"], before_message_id=case["before"],
                                                  limit=case["limit"], user_id=case["owner"])
                status = 200
            except KeyError:
                status, result = 404, {"error": "conversation not found"}
            except ValueError as error:
                status, result = 400, {"error": str(error)}
            assert status == case["status"]
            # Canonical serialization preserves exact null/omission and JSON
            # bool versus integer types; dict equality alone conflates them.
            assert json.dumps(result, sort_keys=True, ensure_ascii=False) == json.dumps(
                case["body"], sort_keys=True, ensure_ascii=False)
    finally:
        store._connection.close()
