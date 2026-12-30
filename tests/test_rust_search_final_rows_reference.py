"""Existing exact/fuzzy final live MESSAGE_SELECT + scope, synthetic SQLite only."""
import json
from pathlib import Path
import sqlite3
from universal_userio.search import MESSAGE_SELECT, _message_scope

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


def reference(db, case):
    where, args = _message_scope(None, user_id=case["owner"],
        source=case["source"], account_ref=case["account_ref"],
        conversation_ids=case["conversation_ids"] or [])
    ids = [item["document_id"] for item in case["locators"]]
    result = {row["document_id"]: dict(row) for row in db.execute(
        MESSAGE_SELECT + ' WHERE d.id IN (SELECT value FROM json_each(?)) AND ' + ' AND '.join(where),
        [json.dumps(ids), *args])}
    rows = []
    for doc in ids:
        if doc in result:
            row = result[doc]
            # Existing _hit normalizes these nullable stored string fields;
            # direction remains empty at the prepared-row boundary.
            for field in ("message_id", "body", "account_ref", "peer_id", "conversation_kind",
                          "direction", "provider_thread_id", "provider_reply_to"):
                row[field] = str(row[field] or "")
            rows.append(row)
    return rows


def test_native_search_final_rows_reference():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURE / "search_final_rows.sql").read_text())
        for filename in (
            "search_final_rows.json",
            "search_final_rows_scope.json",
            "search_final_rows_revalidation.json",
        ):
            for case in json.loads((FIXTURE / filename).read_text()):
                assert reference(db, case) == case["expected_python"], case["name"]
    finally:
        db.close()
