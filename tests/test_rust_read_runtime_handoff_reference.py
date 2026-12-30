"""Connection-local SQLite handoff prerequisites, no real startup or owner."""
from pathlib import Path
import sqlite3

import pytest

ROOT = Path(__file__).resolve().parents[1]


def test_fictional_database_readonly_connection_marker(tmp_path):
    path = tmp_path / "fictional.sqlite"
    with sqlite3.connect(path) as writer:
        writer.execute("CREATE TABLE fixture(value TEXT)")
        writer.execute("INSERT INTO fixture VALUES ('fictional')")
    writer.close()
    original = path.read_bytes()
    db = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)
    try:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA cache_size=37")
        # These are connection-local, not properties of the database file.
        assert db.execute("PRAGMA query_only").fetchone()[0] == 1
        assert db.execute("PRAGMA cache_size").fetchone()[0] == 37
        assert db.execute("SELECT value FROM fixture").fetchone()[0] == "fictional"
        with pytest.raises(sqlite3.OperationalError):
            db.execute("CREATE TEMP TABLE forbidden(value TEXT)")
        with pytest.raises(sqlite3.OperationalError):
            db.execute("INSERT INTO fixture VALUES ('must not write')")
    finally:
        db.close()
    assert path.read_bytes() == original
    source = (ROOT / "rust/userio-read-store/src/read_trusted_startup_composition.rs").read_text()
    assert "fn compose_read_runtime(" in source
    assert "fn into_read_runtime(" in source
    assert "PrivateReadService::from_opened" in source
