"""Synthetic legacy fixed-index cleanup reference and Rust staged SQL parity.

No deployment database, account/visitor record or external effect.
"""
import ast
import re
import sqlite3
from pathlib import Path
from types import SimpleNamespace


ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/sqlite_index_overhead_migration.rs"
LEGACY = ROOT / "src/universal_userio/store.py"


def legacy_migration():
    tree = ast.parse(LEGACY.read_text())
    version, = [
        item for item in tree.body if isinstance(item, ast.Assign)
        and any(isinstance(target, ast.Name) and target.id == "SQLITE_SCHEMA_VERSION"
                for target in item.targets)
    ]
    method, = [
        item for item in ast.walk(tree) if isinstance(item, ast.FunctionDef)
        and item.name == "_sqlite_index_overhead_migration"
    ]
    namespace = {}
    exec(compile(ast.Module(body=[version, method], type_ignores=[]),
                 "<legacy fixed-index migration>", "exec"), namespace)
    return namespace["SQLITE_SCHEMA_VERSION"], namespace[method.name]


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE message_attachments(
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE TABLE visitor_sessions(
        visitor_hash BLOB PRIMARY KEY,user_id TEXT UNIQUE NOT NULL);
      CREATE INDEX message_attachments_msg_idx
        ON message_attachments(user_id,source,message_id);
      CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);
      INSERT INTO message_attachments VALUES('fictional-owner','fixture','m',0);
      INSERT INTO visitor_sessions VALUES(X'00','fictional-owner');
    """)
    return db


def indexes(db, table):
    return {row[1] for row in db.execute("SELECT * FROM pragma_index_list(?1,'main')", (table,))}


def marker(db):
    return db.execute("PRAGMA main.user_version").fetchone()[0]


def fixed_native_statements():
    text = MODULE.read_text()
    raw, = re.findall(r'const FIXED_DROP_SQL: &str = r#"(.*?)"#;', text, re.S)
    statements = [part.strip() for part in raw.split(";") if part.strip()]
    assert statements == [
        'DROP INDEX IF EXISTS main.message_attachments_msg_idx',
        'DROP INDEX IF EXISTS main.visitor_sessions_user_idx',
    ]
    return statements


def test_native_staged_sql_matches_legacy_constraint_coverage_and_rolls_back():
    version, migrate = legacy_migration()
    assert version == 1
    old, staged = fixture(), fixture()
    try:
        old.execute("BEGIN")
        migrate(SimpleNamespace(_connection=old))
        assert marker(old) == version
        staged.execute("BEGIN")
        for statement in fixed_native_statements():
            staged.execute(statement)  # retain caller transaction; no executescript auto-commit
        assert marker(staged) == 0  # global marker awaits actual prior schema proof
        for table in ("message_attachments", "visitor_sessions"):
            assert indexes(staged, table) == indexes(old, table)
            assert staged.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 1
        plans = [
            ("SELECT * FROM message_attachments WHERE user_id=? AND source=? AND message_id=?",
             ("fictional-owner", "fixture", "m"),
             "sqlite_autoindex_message_attachments_1"),
            ("SELECT * FROM visitor_sessions WHERE user_id=?",
             ("fictional-owner",), "sqlite_autoindex_visitor_sessions_2"),
        ]
        for query, values, automatic in plans:
            assert automatic in staged.execute("EXPLAIN QUERY PLAN " + query, values).fetchone()[3]
            assert automatic in old.execute("EXPLAIN QUERY PLAN " + query, values).fetchone()[3]
        staged.rollback()
        old.rollback()
        assert marker(staged) == marker(old) == 0
        assert "message_attachments_msg_idx" in indexes(staged, "message_attachments")
        assert "visitor_sessions_user_idx" in indexes(staged, "visitor_sessions")
    finally:
        staged.close()
        old.close()


def test_native_stage_checks_constraints_and_never_owns_marker_or_transaction():
    text = MODULE.read_text().split("pub(crate) fn stage_index_cleanup_with_marker", 1)[0]
    assert "const LEGACY_SCHEMA_VERSION: i64 = 1;" in text
    assert "PRAGMA main.user_version" in text
    assert "if observed_version >= LEGACY_SCHEMA_VERSION" in text
    assert "ConstraintCoverage" in text and "UnexpectedRedundantIndex" in text
    assert "pragma_index_xinfo" in text and "pragma_index_list" in text
    assert "PendingSchemaMarker" in text
    assert "tx.execute_batch(FIXED_DROP_SQL)?" in text
    assert "PRAGMA main.user_version=" not in text and "PRAGMA user_version=" not in text
    assert ".commit()" not in text and "Connection::open" not in text

def test_exact_native_index_inspection_sql_observes_constraint_and_wrong_shapes():
    text = MODULE.read_text()
    queries = re.findall(r'r#"(SELECT .*?)"#', text, re.S)
    meta, = [query for query in queries if "pragma_index_list" in query]
    keys, = [query for query in queries if "pragma_index_xinfo" in query]
    db = fixture()
    try:
        cases = [
            ("message_attachments", "sqlite_autoindex_message_attachments_1",
             (1, "pk", 0), ["user_id", "source", "message_id", "idx"]),
            ("visitor_sessions", "sqlite_autoindex_visitor_sessions_2",
             (1, "u", 0), ["user_id"]),
            ("message_attachments", "message_attachments_msg_idx",
             (0, "c", 0), ["user_id", "source", "message_id"]),
            ("visitor_sessions", "visitor_sessions_user_idx",
             (0, "c", 0), ["user_id"]),
        ]
        for table, index, expected_meta, columns in cases:
            assert db.execute(meta, (table, index)).fetchone() == expected_meta
            assert db.execute(keys, (index,)).fetchall() == [
                (column, "BINARY", 0) for column in columns
            ]
        db.execute("DROP INDEX visitor_sessions_user_idx")
        db.execute("CREATE UNIQUE INDEX visitor_sessions_user_idx "
                   "ON visitor_sessions(user_id COLLATE NOCASE DESC)")
        assert db.execute(meta, ("visitor_sessions", "visitor_sessions_user_idx")).fetchone() == (1, "c", 0)
        assert db.execute(keys, ("visitor_sessions_user_idx",)).fetchall() == [("user_id", "NOCASE", 1)]
    finally:
        db.close()
