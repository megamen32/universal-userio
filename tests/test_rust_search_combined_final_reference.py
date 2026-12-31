"""Actual legacy mixed page and current-row classification on synthetic SQL.

Only body-proved rows can be projected using the existing legacy hit fields.
Attachment matches retain a metadata-only next gate; this fixture provides no
live extraction proof. Stale body/attachment index data is not a hit.
"""
import json
from pathlib import Path
import re
import sqlite3
from threading import RLock

from universal_userio.search import normalize, _message_scope, _exact_message_rows, _fts_terms, _hit
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
SOURCE = ROOT / "rust/userio-read-store/src"
OWNER = "fixture-owner"
TOKENS = ["alpha", "beta"]
BASE = "https://msg.bezrabotnyi.com"
FIXTURE = FIXTURES / "search_combined_final.json"


def store_fixture():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    for name in ("search_exact_composition.sql", "search_combined_final.sql"):
        store._connection.executescript((FIXTURES / name).read_text())
    return store


def reference(store, *, offset=0, limit=200):
    db = store._connection
    exact, _ = _fts_terms(TOKENS)
    where, args = _message_scope(None, user_id=OWNER, source="telegram", account_ref=None,
                                 conversation_ids=[])
    legacy = _exact_message_rows(store, where, args, TOKENS, offset=offset, limit=limit,
                                 db=db, exact_match=exact, include_attachments=True)
    candidates = db.execute((SOURCE / "search_combined_exact.sql").read_text(),
                            (OWNER, exact, json.dumps(TOKENS), "telegram", None, None,
                             None, limit, offset)).fetchall()
    assert [r["document_id"] for r in legacy] == [r[0] for r in candidates]
    # Execute the actual existing current-row SQL; its locators do not include
    # index/body text, only stable scoped identity metadata.
    final_sql = re.search(r'const QUERY: &str = "(.*?)";', (SOURCE / "search_final_rows.rs").read_text(), re.S).group(1)
    final_locators = [[c[0], c[2], c[5], c[6], c[1], c[3]] for c in candidates]
    live = db.execute(final_sql, (OWNER, json.dumps(final_locators), "telegram", None, None)).fetchall()
    assert [r[0] for r in live] == [c[0] for c in candidates]
    body_proved, pending = {}, []
    for c, row in zip(candidates, live):
        assert tuple(c) == (row[0], row[1], row[2], row[3], row[5], row[6], row[8])
        assert row[4] is not None and row[17] is not None
        if all(token in normalize(row[4] + " " + row[17]) for token in TOKENS):
            original = next(r for r in legacy if r["document_id"] == c[0])
            body_proved[c[0]] = _hit(store, OWNER, dict(original), kind="exact", score=1.0, base_url=BASE)
        else:
            pending.append(tuple(c))
    attachment_ids = {row[0] for row in db.execute(
        (SOURCE / "search_attachment_recheck_page.sql").read_text(),
        (OWNER, exact, json.dumps(TOKENS), "telegram", None, None, json.dumps(pending)),
    )}
    outcomes = []
    for c in candidates:
        document_id = c[0]
        if document_id in body_proved:
            outcomes.append({"document_id": document_id, "body_hit": body_proved[document_id]})
        elif document_id in attachment_ids:
            outcomes.append({"document_id": document_id, "next_gate": "attachment_evidence_required"})
        else:
            outcomes.append({"document_id": document_id, "unavailable": "no_current_matching_arm"})
    return outcomes


def test_actual_combined_current_row_proof_and_metadata_only_next_gate():
    store = store_fixture()
    try:
        store._connection.execute("PRAGMA query_only=ON")
        assert reference(store) == json.loads(FIXTURE.read_text())
    finally:
        store._connection.close()


def test_attachment_recheck_is_bounded_to_exact_rows_and_current_attachment_identity():
    store = store_fixture()
    try:
        db = store._connection
        exact, _ = _fts_terms(TOKENS)
        sql = (SOURCE / "search_attachment_recheck_page.sql").read_text()
        # The one real pending attachment row from our fictional fixture.
        locator = [102, "chat", 11, "telegram:a|42:2", 10, "telegram", "telegram:a"]
        args = (OWNER, exact, json.dumps(TOKENS), "telegram", None, None, json.dumps([locator]))
        assert [r[0] for r in db.execute(sql, args)] == [102]
        wrong = locator.copy()
        wrong[3] = "telegram:a|42:1"
        assert not db.execute(sql, (*args[:-1], json.dumps([wrong]))).fetchall()
        assert not db.execute(sql, ("other-owner", *args[1:])).fetchall()
        db.execute("DELETE FROM message_attachments WHERE user_id=? AND source=? AND message_id=?",
                   (OWNER, "telegram", locator[3]))
        assert not db.execute(sql, args).fetchall()
    finally:
        store._connection.close()


if __name__ == "__main__":
    store = store_fixture()
    try:
        FIXTURE.write_text(json.dumps(reference(store), ensure_ascii=False, indent=2) + "\n")
    finally:
        store._connection.close()

def test_private_source_never_projects_unverified_attachment_or_replaces_authority():
    source = (SOURCE / "search_combined_final.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert production.index("!fact.capabilities.read || !fact.capabilities.download") < production.index(
        ".unchecked_transaction()"
    )
    assert "indexed_exact_combined_page(fact)" in production
    assert "search_final_rows(owner, final_scope, &locators)" in production
    # The shared verifier now retains unmatched live rows for separate
    # attachment evidence instead of returning None. Both arms still pass
    # through the live body verifier before any projection.
    assert "verify_exact_body_row_with_unmatched(self, owner, row, &terms.tokens)" in production
    assert "Ok(ExactBodyEvidence::Matched(verified))" in production
    assert "body_rows.push(verified)" in production
    assert "Ok(ExactBodyEvidence::Unmatched(row))" in production
    assert "Slot::PotentialAttachment(candidate, row)" in production
    verifier = (SOURCE / "search_exact_composition.rs").read_text().split(
        "fn verify_exact_body_row_with_unmatched", 1
    )[1].split("/// Internal ordered identity observation", 1)[0]
    assert "exact_live_normalizer_input(owner, &row)" in verifier
    assert "exact_live_matches(owner, &row, tokens, Some(evidence))" in verifier
    assert "ExactBodyEvidence::Unmatched(row)" in verifier
    assert "ExactBodyEvidence::Matched(VerifiedExactBodyRow" in verifier
    assert "AttachmentEvidenceRequired" in production
    assert "std::ptr::eq(self, c.store)" in production and "std::ptr::eq(fact, c.fact)" in production
    assert "AdmittedOwner::from_admission" not in production
    assert "serde::Serialize" not in production
    # The attachment proof query selects only document/attachment identity
    # to bind revision and account evidence, never extraction text, transcript,
    # file location or attachment bytes. Its consumer returns id + proof bit.
    sql = (SOURCE / "search_attachment_recheck_page.sql").read_text()
    assert sql.splitlines()[0] == (
        "SELECT DISTINCT d.id AS document_id,a.user_id,a.source,a.message_id,a.idx,c.account_ref"
    )
    assert "SELECT DISTINCT m.document_id, {} FROM matching m" in production

def test_combined_page_complete_or_explicitly_unavailable():
    store = store_fixture()
    try:
        store._connection.execute("PRAGMA query_only=ON")
        whole = reference(store)
        assert [row["document_id"] for row in whole] == [105, 104, 102, 101]
        # Real legacy query with the original global offset and limit.
        for offset, limit, ids in [(0, 4, [105,104,102,101]), (0, 1, [105]),
                                    (1, 1, [104]), (2, 1, [102]), (3, 1, [101]),
                                    (4, 1, [])]:
            rows = reference(store, offset=offset, limit=limit)
            assert [row["document_id"] for row in rows] == ids
            issues = [row for row in rows if "body_hit" not in row]
            if issues:
                # The candidate count/legacy next_offset cannot substitute for
                # a complete live page. No backfill or partial success.
                assert offset in (0, 2)
            else:
                assert all(row["body_hit"] == whole[ids.index(row["document_id"]) + offset]["body_hit"]
                           for row in rows)
    finally:
        store._connection.close()


def test_private_completeness_source_has_no_partial_success_or_public_serialization():
    source = (SOURCE / "search_combined_final.rs").read_text()
    start = source.index("fn complete_private_combined_exact_page")
    end = source.index("fn current_attachment_index_evidence", start)
    body = source[start:end]
    assert "project_private_combined_exact_page(fact)" in body
    assert "CombinedProjectionRow::BodyProjected" in body
    assert "CombinedProjectionRow::AttachmentEvidenceRequired" in body
    assert "CombinedProjectionRow::Unavailable" in body
    assert "if !issues.is_empty()" in body
    assert body.index("if !issues.is_empty()") < body.index("checked_add")
    assert "CombinedPageOutcome::Incomplete" in body and "CombinedPageOutcome::Complete" in body
    assert "serde::Serialize" not in body
