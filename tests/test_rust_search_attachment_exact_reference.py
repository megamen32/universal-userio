"""Existing indexed attachment arm reference; all rows are fictional."""
import json
from pathlib import Path
import sqlite3

from universal_userio.search import _exact_message_rows, _fts_terms, _message_scope

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
SQL = (ROOT / "rust/userio-read-store/src/search_attachment_exact.sql").read_text()
CASES = json.loads((FIXTURES / "search_attachment_exact.json").read_text())
TOKENS = ["needle", "gamma"]


def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    for name in ["search_exact_page.sql", "search_attachment_exact.sql"]:
        db.executescript((FIXTURES / name).read_text())
    return db


def actual_page(db, case, locator=None):
    exact, _ = _fts_terms(TOKENS)
    return db.execute(SQL, (
        "fixture-a", exact, json.dumps(TOKENS), case["source"], case["account"],
        None if case["ids"] is None else json.dumps(case["ids"]),
        None if locator is None else json.dumps(list(locator)),
        case["limit"], case["offset"],
    )).fetchall()


def test_attachment_only_candidate_page_matches_actual_python_union_with_no_body_match():
    with fixture() as db:
        for case in CASES:
            where, args = _message_scope(
                None, user_id="fixture-a", source=case["source"],
                account_ref=case["account"], conversation_ids=case["ids"] or [],
            )
            exact, _ = _fts_terms(TOKENS)
            legacy = _exact_message_rows(
                None, where, args, TOKENS, offset=case["offset"], limit=case["limit"],
                db=db, include_attachments=True, exact_match=exact,
            )
            body_only = _exact_message_rows(
                None, where, args, TOKENS, offset=case["offset"], limit=case["limit"],
                db=db, include_attachments=False, exact_match=exact,
            )
            assert not body_only
            assert [r["document_id"] for r in legacy] == case["expected"]
            assert [r[0] for r in actual_page(db, case)] == case["expected"]


def test_revalidation_is_metadata_only_and_rejects_removed_current_attachment():
    with fixture() as db:
        case = CASES[0]
        candidate = actual_page(db, case)[-1]
        assert len(actual_page(db, case, candidate)) == 1
        db.execute("DELETE FROM message_attachments WHERE user_id=? AND source=? AND message_id=?",
                   ("fixture-a", "telegram", "m11"))
        assert actual_page(db, case, candidate) == []


def test_attachment_page_and_revalidation_use_one_immutable_fact():
    source = (ROOT / "rust/userio-read-store/src/search_attachment_exact.rs").read_text()
    fact = source.split("pub(crate) struct VerifiedAttachmentRead", 1)[1].split("}", 1)[0]
    assert "pub(crate)" not in fact and "pub " not in fact
    assert "impl VerifiedAttachmentRead" not in source
    assert "impl Default for VerifiedAttachmentRead" not in source
    assert "std::ptr::eq(fact, candidate.fact)" in source
    revalidation = source.split("fn revalidate_indexed_exact_attachment", 1)[1].split(
        "fn attachment_matches", 1
    )[0]
    assert revalidation.index("std::ptr::eq") < revalidation.index("attachment_matches")
    matcher = source.split("fn attachment_matches", 1)[1]
    assert matcher.index("!fact.capabilities.read || !fact.capabilities.download") < matcher.index(
        "self.connection.prepare"
    )

def test_attachment_candidate_revalidation_requires_original_opened_store():
    # Identical fixture rows in two independent stores do not prove that the
    # candidate from one is valid evidence for the other. The actual SQL
    # cannot distinguish them; the private identity gate must precede SQL.
    with fixture() as original, fixture() as other:
        case = CASES[0]
        candidate = actual_page(original, case)[-1]
        assert len(actual_page(original, case, candidate)) == 1
        assert list(actual_page(original, case, candidate)[0]) == list(
            actual_page(other, case, candidate)[0]
        )
    source = (ROOT / "rust/userio-read-store/src/search_attachment_exact.rs").read_text()
    candidate = source.split("pub(crate) struct ScopedExactAttachmentCandidate", 1)[1].split("}", 1)[0]
    assert "store: &'s ReadStore" in candidate
    revalidation = source.split("fn revalidate_indexed_exact_attachment", 1)[1].split(
        "fn attachment_matches", 1
    )[0]
    assert revalidation.index("std::ptr::eq(self, candidate.store)") < revalidation.index("attachment_matches")
    assert revalidation.index("std::ptr::eq(fact, candidate.fact)") < revalidation.index("attachment_matches")
