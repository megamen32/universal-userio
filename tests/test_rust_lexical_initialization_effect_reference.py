from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_constructor_invokes_actual_lexical_initialization():
    parent=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert "stage_lexical_initialization(tx)" in parent
    assert "MissingPostBasePhase::LexicalReadyMarkerAndExistingSchemaProof" not in parent

def test_initial_marker_preserves_existing_and_rolls_back():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE search_index_state(key TEXT PRIMARY KEY,value TEXT NOT NULL)")
    sql=(RUST/"search_initial_marker.sql").read_text()
    db.execute("BEGIN")
    assert db.execute(sql).rowcount==1
    assert db.execute("SELECT value FROM search_index_state").fetchone()==("0",)
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM search_index_state").fetchone()==(0,)
    for marker in ("1","0","invalid"):
        db.execute("INSERT INTO search_index_state VALUES('text_backfill_complete',?)",(marker,))
        assert db.execute(sql).rowcount==0
        assert db.execute("SELECT value FROM search_index_state").fetchone()==(marker,)
        db.rollback()
