"""Synthetic reference for the indexed fuzzy candidate page, not final results.

Legacy globally ranks FTS IDs and later filters per owner. The native slice
must avoid global materialization; here only synthetic data is used to
demonstrate the eligible rank order. Equal FTS ranks get a deterministic
document-ID tie, and corrupt source pairs are refused before selection.
"""
import ast
import inspect
import json
from pathlib import Path
import sqlite3
import time

from universal_userio.search import (
    MESSAGE_SELECT, _fts_terms, _fuzzy_message_rows, _message_scope, _rows_until,
)

FIXTURES = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


def reference(db, case):
    # Read the actual legacy initial FTS index-order SQL, not a recreated
    # ranking heuristic. Extra rank column only observes ties.
    ranked_sql = next(
        n.value for n in ast.walk(ast.parse(inspect.getsource(_fuzzy_message_rows)))
        if isinstance(n, ast.Constant) and n.value ==
        "SELECT rowid FROM search_fts WHERE search_fts MATCH ? ORDER BY rank")
    _, fuzzy_match = _fts_terms(case["tokens"])
    assert fuzzy_match
    ranked_ids = [row[0] for row in _rows_until(time.monotonic() + 2, db, ranked_sql, (fuzzy_match,))]
    ranks = dict((row[0], row[1]) for row in db.execute(
        ranked_sql.replace("SELECT rowid", "SELECT rowid,rank"), (fuzzy_match,)))
    assert set(ranked_ids) == set(ranks)
    where, args = _message_scope(None, user_id=case["owner"], source=case["source"],
                                 account_ref=case["account"], conversation_ids=case["ids"] or [])
    eligible = {row["document_id"]: row for row in db.execute(
        MESSAGE_SELECT + " WHERE " + " AND ".join(where) + " AND m.source=c.source", args)}
    ordered = sorted((doc for doc in ranked_ids if doc in eligible), key=lambda doc: (ranks[doc], doc))
    chosen = ordered[case["offset"]:case["offset"] + case["limit"]]
    result = []
    for doc in chosen:
        row = eligible[doc]
        text = db.execute("SELECT text FROM search_documents WHERE id=? AND user_id=?",
                          (doc, case["owner"])).fetchone()[0]
        result.append([doc, row["message_rowid"], row["conversation_id"], row["message_id"],
                       row["source"], row["account_ref"], text])
    return result


def cases_and_results():
    cases = json.loads((FIXTURES / "search_fuzzy_page.json").read_text())
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        db.executescript((FIXTURES / "search_fuzzy_page.sql").read_text())
        return [(case, reference(db, case)) for case in cases]


def test_native_indexed_fuzzy_page_reference():
    for case, actual in cases_and_results():
        assert actual == case["expected"], case["name"]


if __name__ == "__main__":
    print(json.dumps([{**case, "expected": actual} for case, actual in cases_and_results()], indent=2))
