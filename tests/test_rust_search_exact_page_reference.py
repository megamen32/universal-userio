"""Exact indexed text-only candidate ordering from the old Python query.

The SQLite database is entirely synthetic/in-memory. This is candidate-page
parity, not final live-row/readback, attachment, fuzzy or semantic output.
"""
import json
from pathlib import Path
import sqlite3

from universal_userio.search import _exact_message_rows, _fts_terms, _message_scope

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
COLUMNS = ("document_id", "conversation_id", "message_rowid", "message_id",
           "received_at", "source", "account_ref")


def test_native_indexed_exact_page_reference():
    cases = json.loads((FIXTURES / "search_exact_page.json").read_text())
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        db.executescript((FIXTURES / "search_exact_page.sql").read_text())
        for case in cases:
            where, args = _message_scope(None, user_id=case["owner"],
                                         source=case["source"], account_ref=case["account"],
                                         conversation_ids=case["ids"] or [])
            exact_match, _ = _fts_terms(case["tokens"])
            assert exact_match  # only the FTS indexed text path
            rows = _exact_message_rows(None, where, args, case["tokens"],
                                       offset=case["offset"], limit=case["limit"], db=db,
                                       include_attachments=False, exact_match=exact_match)
            assert [[row[column] for column in COLUMNS] for row in rows] == case["expected"], case["name"]
