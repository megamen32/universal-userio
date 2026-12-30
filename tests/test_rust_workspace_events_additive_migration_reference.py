"""Exact additive-only legacy workspace flag DDL versus native source.

All SQLite stores are fictional and isolated. The later legacy policy/backfill
phase is intentionally not called, and no global marker is advanced here.
"""
import re
import sqlite3
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "rust/userio-read-store/src/workspace_events_additive_migration.rs"
LEGACY = ROOT / "src/universal_userio/store.py"


def old_and_new_statements():
    legacy = LEGACY.read_text()
    old = []
    new = []
    rust = SOURCE.read_text()
    for flag in ("reconciled", "eligible"):
        statement = f"ALTER TABLE workspace_events ADD COLUMN {flag} INTEGER NOT NULL DEFAULT 0"
        assert statement in legacy
        native, = re.findall(rf'const ADD_{flag.upper()}: &str =\s*"([^"]+)";', rust)
        assert native == statement.replace("TABLE workspace_events", "TABLE main.workspace_events")
        old.append(statement)
        new.append(native)
    return old, new


def fixture(db, flags=()):
    declarations = "".join(f", {flag} INTEGER NOT NULL DEFAULT 0" for flag in flags)
    db.executescript(f"""
      CREATE TABLE workspace_events (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id TEXT NOT NULL,source TEXT NOT NULL,
        message_id TEXT NOT NULL,conversation_id TEXT NOT NULL{declarations},
        UNIQUE(user_id,source,message_id));
      CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
      INSERT INTO workspace_events(user_id,source,message_id,conversation_id)
        VALUES('fictional-owner','fixture','m1','chat'),('other-fixture','fixture','m1','chat');
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
      INSERT INTO settings VALUES('fixture-schema','unmodified');
      PRAGMA user_version=17;
    """)


def columns(db):
    return {row[1]: (row[2], row[3], row[4], row[5]) for row in
            db.execute("PRAGMA main.table_info(workspace_events)")}


def flags(db):
    return db.execute("SELECT seq,user_id,eligible,reconciled FROM workspace_events ORDER BY seq").fetchall()


def test_exact_additive_ddl_preserves_identity_defaults_and_outer_rollback():
    old, new = old_and_new_statements()
    reference, staged = sqlite3.connect(":memory:"), sqlite3.connect(":memory:")
    try:
        for db, statements in ((reference, old), (staged, new)):
            fixture(db)
            db.execute("BEGIN")
            for statement in statements:
                db.execute(statement)
            assert columns(db)["eligible"] == ("INTEGER", 1, "0", 0)
            assert columns(db)["reconciled"] == ("INTEGER", 1, "0", 0)
            assert flags(db) == [(1, "fictional-owner", 0, 0), (2, "other-fixture", 0, 0)]
            assert db.execute("PRAGMA user_version").fetchone()[0] == 17
            assert db.execute("SELECT * FROM settings").fetchall() == [("fixture-schema", "unmodified")]
        assert columns(reference) == columns(staged)
        staged.rollback()
        reference.rollback()
        assert "eligible" not in columns(staged) and "reconciled" not in columns(staged)
    finally:
        reference.close()
        staged.close()


def test_partial_fixture_preserves_existing_flag_values_after_disposable_file_reopen():
    _, new = old_and_new_statements()
    for flag, missing, statement in (("eligible", "reconciled", new[0]),
                                      ("reconciled", "eligible", new[1])):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fictional.sqlite"
            db = sqlite3.connect(path)
            fixture(db, (flag,))
            db.execute(f"UPDATE workspace_events SET {flag}=1 WHERE seq=1")
            db.commit()
            db.execute("BEGIN")
            db.execute(statement)
            db.commit()
            db.close()
            reopened = sqlite3.connect(path)
            try:
                assert reopened.execute(
                    f"SELECT seq,{flag},{missing} FROM workspace_events ORDER BY seq"
                ).fetchall() == [(1, 1, 0), (2, 0, 0)]
                assert reopened.execute("PRAGMA user_version").fetchone()[0] == 17
                assert reopened.execute("SELECT * FROM settings").fetchall() == [("fixture-schema", "unmodified")]
            finally:
                reopened.close()


def test_native_stage_has_only_exact_fixed_additions_and_no_policy_or_commit():
    source = SOURCE.read_text().split("#[cfg(test)]", 1)[0]
    assert "require_isolated_transaction" in source and "PRAGMA database_list" in source
    assert "PRAGMA main.table_xinfo(workspace_events)" in source
    assert "pragma_index_xinfo" in source and "pragma_index_list" in source
    assert "eligible_added" in source and "reconciled_added" in source
    compact = re.sub(r"\s+", "", source)
    assert "transaction.execute_batch(ADD_RECONCILED)" in compact
    assert "transaction.execute_batch(ADD_ELIGIBLE)" in compact
    assert "UPDATE workspace_events" not in source
    assert "queued_at" not in source and "workspace_conversation_kind_backfilled_v1" not in source
    assert "PRAGMA user_version" not in source and ".commit()" not in source
    assert "Connection::open" not in source

def test_exact_native_metadata_queries_distinguish_ordinary_identity_and_invalid_flags():
    source = SOURCE.read_text()
    queries = re.findall(r'r#"(SELECT .*?)"#', source, re.S)
    meta, = [query for query in queries if "pragma_index_list" in query]
    keys, = [query for query in queries if "pragma_index_xinfo" in query]
    db = sqlite3.connect(":memory:")
    try:
        fixture(db, ("eligible",))
        assert db.execute(meta).fetchone() == (1, "u", 0)
        assert db.execute(keys).fetchall() == [
            ("user_id", "BINARY", 0), ("source", "BINARY", 0), ("message_id", "BINARY", 0)
        ]
        info = {row[1]: (row[2], row[3], row[4], row[5], row[6]) for row in
                db.execute("PRAGMA main.table_xinfo(workspace_events)")}
        assert info["eligible"] == ("INTEGER", 1, "0", 0, 0)
        db.execute("ALTER TABLE workspace_events ADD COLUMN reconciled TEXT NOT NULL DEFAULT 'bad'")
        bad = {row[1]: (row[2], row[3], row[4], row[5], row[6]) for row in
               db.execute("PRAGMA main.table_xinfo(workspace_events)")}
        assert bad["reconciled"] != ("INTEGER", 1, "0", 0, 0)
    finally:
        db.close()
