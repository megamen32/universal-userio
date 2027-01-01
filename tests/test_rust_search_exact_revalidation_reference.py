"""Existing Python exact terms, live message normalization and exact SQL, synthetic only."""
import json
import math
from pathlib import Path
import sqlite3

from universal_userio.search import normalize, _message_scope, _exact_message_rows

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


def test_native_exact_live_revalidation_reference():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURE / "search_final_rows.sql").read_text())
        where, args = _message_scope(None, user_id="owner-a", source="telegram",
                                     account_ref="acc-a", conversation_ids=["a"])
        for case in json.loads((FIXTURE / "search_exact_revalidation.json").read_text()):
            raw = case["body"] + " " + case["message_sender"]
            terms = normalize(case["query"])[:256].split()
            normalized = normalize(raw)
            assert raw == case["raw_input"]
            assert terms == case["terms"]
            assert normalized == case["normalized"]
            db.execute("UPDATE messages SET body=?,sender=?,received_at=10.25 WHERE rowid=10",
                       (case["body"], case["message_sender"]))
            db.execute("UPDATE search_documents SET text=? WHERE id=1", (normalized,))
            hits = _exact_message_rows(None, where, args, terms, offset=0, limit=200,
                                       db=db, exact_match="")
            assert bool(hits) == case["matches"], case["name"]
            if hits:
                assert [hit["document_id"] for hit in hits] == [1]
                assert hits[0]["body"] == case["body"]
            if case.get("stale_index") is not None:
                db.execute("UPDATE search_documents SET text=? WHERE id=1", (case["stale_index"],))
                stale_hits = _exact_message_rows(None, where, args, terms, offset=0, limit=200,
                                                  db=db, exact_match="")
                # A stale index can still satisfy the old SQL. The composed
                # native gate must compare the exact live normalized input.
                assert bool(stale_hits) and not case["matches"]
        db.execute("UPDATE messages SET received_at=? WHERE rowid=10", (float("inf"),))
        db.execute("UPDATE search_documents SET text='finite check' WHERE id=1")
        hits = _exact_message_rows(None, where, args, ["finite"], offset=0, limit=200,
                                   db=db, exact_match="")
        assert hits and not math.isfinite(hits[0]["received_at"])
    finally:
        db.close()
