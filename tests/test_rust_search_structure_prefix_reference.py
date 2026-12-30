"""Exact structural substage order; no marker write or backfill."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/search.py").read_text()
RUST = ROOT / "rust/userio-read-store/src/search_structure_prefix.rs"


def test_structure_order_and_explicit_incomplete_outcome():
    rust = RUST.read_text()
    legacy = LEGACY[LEGACY.index("def initialize_search("):LEGACY.index("def backfill_search(")]
    inner = legacy[legacy.index("def _initialize_search("):]
    assert inner.index("search_profiles") < inner.index("CREATE TABLE search_documents") < inner.index("CREATE TRIGGER search_chat_") < inner.index("CREATE TRIGGER search_message_")
    outer = legacy[:legacy.index("def _initialize_search(")]
    assert outer.index("_initialize_search(store)") < outer.index("CREATE TABLE IF NOT EXISTS attachment_search_text") < outer.index("CREATE VIRTUAL TABLE IF NOT EXISTS attachment_search_fts") < outer.index("CREATE TRIGGER IF NOT EXISTS attachment_text_replace")
    order = ("register_search_text_udf(tx)", "stage_relational_tables(tx, &TABLES[..2])", "create_search_document_base(tx)", "stage_contact_search_triggers(tx)", "stage_search_message_triggers(tx)", "stage_relational_tables(tx, &TABLES[2..])", "stage_attachment_fts_base_schema(tx)", "stage_attachment_cleanup_revision_structure(tx)")
    positions = [rust.index(stage) for stage in order]
    assert positions == sorted(positions)
    assert "BaseAndBackfillMarkerProofMissing" in rust
    assert "transaction.rollback()" in "".join(rust.split())
    assert "remove_function" in rust
    assert ".commit()" not in rust
    assert "INSERT INTO" not in rust and "UPDATE search_index_state" not in rust
