"""Fixed search FTS structure on fictional empty in-memory SQLite only."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/search.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/search_document_base_schema.rs").read_text()


def structural_objects():
    return re.findall(r'\("([^"]+)",\s*"([^"]+)",\s*"(CREATE [^"]+)"\s*\)', RUST)


def normalized(sql):
    return "".join(sql.split())


def test_exact_seven_legacy_objects():
    objects = structural_objects()
    assert len(objects) == 7
    for _, _, sql in objects:
        assert normalized(sql) in normalized(LEGACY)
    assert "text_backfill_complete" not in RUST


def test_catalogue_external_content_and_shadow_shape():
    db = sqlite3.connect(":memory:")
    for name, kind, sql in structural_objects():
        db.execute(sql)
        stored = db.execute("SELECT sql FROM sqlite_schema WHERE name=? AND type=?", (name,kind)).fetchone()[0]
        assert normalized(stored)==normalized(sql)
    shadows = {r[0] for r in db.execute("SELECT name FROM pragma_table_list WHERE type='shadow'")}
    assert shadows == {"search_fts_data","search_fts_idx","search_fts_config","search_fts_docsize"}
    assert db.execute("SELECT type FROM pragma_table_list WHERE name='search_fts'").fetchone()==("virtual",)
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='search_index_state'").fetchone()


def test_savepoint_rollback_all_structural_objects():
    db = sqlite3.connect(":memory:")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for _,_,sql in structural_objects():
        db.execute(sql)
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("SELECT name FROM sqlite_schema WHERE name LIKE 'search_%'").fetchall()


def test_partial_catalogue_observation_is_not_complete():
    db = sqlite3.connect(":memory:")
    first=structural_objects()[0]
    db.execute(first[2])
    names={r[0] for r in db.execute("SELECT name FROM sqlite_schema")}
    assert first[0] in names
    assert not all(name in names for name,_,_ in structural_objects())
