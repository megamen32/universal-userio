"""Fixture-only attachment eligibility and actual legacy message hit fields.

No production live extraction source is assumed. The independent fictional
extraction table is populated solely in an owned in-memory SQLite fixture.
"""
import json
from pathlib import Path

from test_rust_search_combined_final_reference import store_fixture, OWNER, TOKENS, BASE
from universal_userio.search import normalize, _message_scope, _exact_message_rows, _fts_terms, _hit

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
SOURCE = ROOT / "rust/userio-read-store/src"
EXPECTED = FIXTURES / "search_attachment_live_proof.json"
SQL = (FIXTURES / "search_attachment_live_proof_select.sql").read_text()


def fixture(mode="current"):
    store = store_fixture()
    db = store._connection
    db.executescript((FIXTURES / "search_attachment_live_proof.sql").read_text())
    if mode == "stale":
        db.execute("UPDATE fixture_live_attachment_text SET extracted_text='alpha gamma' WHERE user_id=? AND message_id=? AND idx=0",
                   (OWNER, "telegram:a|42:2"))
    if mode == "missing":
        db.execute("DELETE FROM fixture_live_attachment_text WHERE user_id=? AND message_id=? AND idx=0",
                   (OWNER, "telegram:a|42:2"))
    db.commit()
    db.execute("PRAGMA query_only=ON")
    db.execute("BEGIN")
    return store


def proof(store, locator):
    # Existing attachment eligibility is not enough; this test-only source
    # must correlate the exact current extracted and indexed normalized text.
    owner = OWNER
    args = (owner, locator[0], locator[2], locator[5], locator[6], locator[1],
            locator[3], locator[4], 128000, 65)
    rows = store._connection.execute(SQL, args).fetchall()
    if len(rows) > 64 or any(r[0] is None or r[1] is None for r in rows):
        return False
    return any(normalize(r[0]) == r[1] and all(t in normalize(r[0]) for t in TOKENS)
               for r in rows)


def reference(store):
    db = store._connection
    exact, _ = _fts_terms(TOKENS)
    where, args = _message_scope(None, user_id=OWNER, source="telegram", account_ref=None,
                                 conversation_ids=[])
    rows = _exact_message_rows(store, where, args, TOKENS, offset=0, limit=200,
                               db=db, exact_match=exact, include_attachments=True)
    candidates = db.execute((SOURCE / "search_combined_exact.sql").read_text(),
                            (OWNER, exact, json.dumps(TOKENS), "telegram", None, None,
                             None, 200, 0)).fetchall()
    assert [r["document_id"] for r in rows] == [c[0] for c in candidates]
    locator = next(c for c in candidates if c[0] == 102)
    row = next(r for r in rows if r["document_id"] == 102)
    assert "beta" not in normalize(row["body"])
    if not proof(store, locator):
        return None
    hit = _hit(store, OWNER, dict(row), kind="exact", score=1.0, base_url=BASE)
    assert hit["snippet"] == row["body"][:300] and len(hit["snippet"]) == 300
    assert "beta" not in hit["snippet"] and "ＡＬＰＨＡ" not in hit["snippet"]
    return hit


def test_synthetic_live_attachment_proof_matches_actual_legacy_hit_without_extracted_snippet():
    store = fixture()
    try:
        assert reference(store) == json.loads(EXPECTED.read_text())
    finally:
        store._connection.close()


def test_stale_index_or_missing_current_extraction_does_not_authorize_fixture_hit():
    for mode in ("stale", "missing"):
        store = fixture(mode)
        try:
            assert reference(store) is None
        finally:
            store._connection.close()


if __name__ == "__main__":
    store = fixture()
    try:
        EXPECTED.write_text(json.dumps(reference(store), ensure_ascii=False, indent=2) + "\n")
    finally:
        store._connection.close()

def test_fixture_proof_has_no_production_constructor_or_extraction_path():
    combined = (SOURCE / "search_combined_final.rs").read_text()
    fixture_module = (SOURCE / "search_combined_attachment_fixture.rs").read_text()
    assert '#[cfg(test)]\n#[path = "search_combined_attachment_fixture.rs"]\nmod attachment_fixture;' in combined
    assert "fixture_live_attachment_text" not in combined
    assert "Connection::open_in_memory()" in fixture_module
    assert "PRAGMA query_only=ON" in fixture_module
    assert "std::ptr::eq(&self.store, pending.store)" in fixture_module
    assert "std::ptr::eq(fact, pending.fact)" in fixture_module
    assert "indexed_exact_combined_page(fact)" in fixture_module
    assert "current_attachment_index_evidence" in fixture_module
    assert "body: &row.body" in fixture_module
    assert "ReadStore::open_read_only" not in fixture_module
