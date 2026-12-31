from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_constructor_advances_exact_legacy_index_marker():
    text=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert "stage_index_cleanup_with_marker(tx, unchanged_marker)" in text
    assert "MissingPostBasePhase::IndexVersionMarker" not in text
    assert "after != expected_marker" in text

def test_sqlite_index_marker_is_transactional_and_exact_one():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE fixture(id INTEGER PRIMARY KEY);CREATE INDEX redundant ON fixture(id);")
    db.execute("BEGIN")
    db.execute("DROP INDEX redundant")
    db.execute((RUST/"sqlite_index_version_marker.sql").read_text())
    assert db.execute("PRAGMA user_version").fetchone()==(1,)
    assert db.execute("SELECT COUNT(*) FROM sqlite_schema WHERE name='redundant'").fetchone()==(0,)
    db.rollback()
    assert db.execute("PRAGMA user_version").fetchone()==(0,)
    assert db.execute("SELECT COUNT(*) FROM sqlite_schema WHERE name='redundant'").fetchone()==(1,)
