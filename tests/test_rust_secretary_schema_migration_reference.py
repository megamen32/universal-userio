"""Fixed secretary migration SQL vs existing legacy implementation.

All fixtures use isolated in-memory SQLite. No job is executed or dispatched.
This witnesses the exact copy/DDL fragments, not the Rust transaction or
schema-fingerprint implementation; native tests are required separately.
"""
import re
import sqlite3
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
SOURCE_PATH = ROOT / "rust/userio-read-store/src/secretary_schema_migration.rs"
SOURCE = SOURCE_PATH.read_text()
RUST_TESTS = (ROOT / "rust/userio-read-store/src/secretary_schema_migration_tests.rs").read_text()


def constant(source, name):
    raw = re.search(rf'const {name}: &str\s*=\s*r#"(.*?)"#;', source, re.S)
    if raw:
        return raw.group(1)
    included = re.search(rf'const {name}: &str\s*=\s*include_str!\("([^"]+)"\);', source)
    if included:
        return (SOURCE_PATH.parent / included.group(1)).read_text()
    return re.search(rf'const {name}: &str\s*=\s*"([^"]+)";', source, re.S).group(1)


def fixture(schema):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.execute("""CREATE TABLE workspace_events(
        seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,
        source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,
        UNIQUE(user_id,source,message_id))""")
    db.executemany(
        "INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id) VALUES(?,?,?,?,?)",
        [(1, "fixture-owner", "fixture-source", "fixture-event", "fixture-chat"),
         (2, "fixture-other-owner", "fixture-source", "fixture-foreign", "fixture-chat")],
    )
    db.execute(schema)
    return db


def insert_pre(db):
    db.executemany("""INSERT INTO conversation_secretary_jobs
      (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,status,
       worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
      VALUES(?,?,?,?,?,?,'failed',?,?,?,?,?,?,?)""",
        [("fixture-owner", name, "fixture-chat", seq, "fixture-request", "fixture-actor",
          "fixture-worker", "fixture-session", "fixture-url", "fixture-result", "fixture-error", 10.5, 11.5)
         for name, seq in [("fixture-first", 1), ("fixture-no-owner-event", 2)]])


def insert_intermediate(db, jobs):
    db.executemany("""INSERT INTO conversation_secretary_jobs
      (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
       source,account_ref,peer_id,attempt,status,worker_id,last_error,created_at,updated_at)
      VALUES(?,?,'fixture-chat',1,'fixture-request','fixture-actor',
        'fixture-source','fixture-account','fixture-peer',?,'failed','fixture-worker','fixture-error',1,2)""",
        jobs)


def schema(db):
    return [tuple(row) for row in db.execute(
        "SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name"
    )]


def rows(db):
    return [dict(row) for row in db.execute(
        "SELECT * FROM conversation_secretary_jobs ORDER BY user_id,job_id"
    )]


def legacy(db):
    # The method accesses only _connection. Invoke the actual source on the
    # fictional database, not the service or its runtime components.
    with db:
        SQLiteUserIOStore._conversation_secretary_jobs_migration(SimpleNamespace(_connection=db))


def fixed_sql(db, copy):
    db.commit()
    db.execute("BEGIN IMMEDIATE")
    try:
        # execute individually; sqlite executescript could implicitly commit.
        for statement in (
            "DROP INDEX IF EXISTS main.conversation_secretary_jobs_status_idx",
            "DROP INDEX IF EXISTS main.conversation_secretary_jobs_root_idx",
            "ALTER TABLE main.conversation_secretary_jobs RENAME TO legacy_conversation_secretary_jobs",
            constant(SOURCE, "CREATE_TABLE"),
            constant(SOURCE, copy),
            "DROP TABLE main.legacy_conversation_secretary_jobs",
            constant(SOURCE, "CREATE_STATUS"),
            constant(SOURCE, "CREATE_ROOT"),
        ):
            db.execute(statement)
        db.commit()
    except Exception:
        db.rollback()
        raise


def assert_index_contract(db):
    indexes = {}
    for entry in db.execute("SELECT * FROM pragma_index_list('conversation_secretary_jobs','main')"):
        indexes[(entry["unique"], entry["partial"], entry["origin"],
                 tuple(r["name"] for r in db.execute(
                     'SELECT name FROM pragma_index_xinfo(?1,\'main\') WHERE "key"=1 ORDER BY seqno',
                     (entry["name"],))))] = entry["name"]
    assert set(indexes) == {
        (1, 0, "pk", ("user_id", "job_id")),
        (1, 0, "u", ("user_id", "parent_job_id")),
        (1, 0, "u", ("user_id", "conversation_id", "event_seq", "attempt")),
        (0, 0, "c", ("user_id", "status", "created_at")),
        (1, 1, "c", ("user_id", "conversation_id", "event_seq")),
    }


@pytest.mark.parametrize("shape,copy", [
    ("PRE_RETRY", "COPY_PRE_RETRY"),
    ("INTERMEDIATE_DDL", "COPY_INTERMEDIATE"),
])
def test_fixed_copy_matches_actual_legacy_rows_and_index_contract(shape, copy):
    expected = fixture(constant(RUST_TESTS, shape))
    native_sql = fixture(constant(RUST_TESTS, shape))
    try:
        for db in (expected, native_sql):
            if shape == "PRE_RETRY":
                insert_pre(db)
            else:
                insert_intermediate(db, [
                    ("fixture-owner", "fixture-root", 1),
                    ("fixture-owner", "fixture-child", 2),
                    ("fixture-other-owner", "fixture-other-root", 1),
                    ("fixture-other-owner", "fixture-other-child", 2),
                ])
        legacy(expected)
        fixed_sql(native_sql, copy)
        assert rows(native_sql) == rows(expected)
        assert_index_contract(expected)
        assert_index_contract(native_sql)
    finally:
        native_sql.close()
        expected.close()


def test_current_columns_legacy_event_unique_preserves_exact_message_and_owner_fallback():
    expected = fixture(constant(SOURCE, "CREATE_TABLE"))
    native_sql = fixture(constant(SOURCE, "CREATE_TABLE"))
    try:
        for db in (expected, native_sql):
            db.execute("CREATE UNIQUE INDEX old_event_unique_fixture ON conversation_secretary_jobs(user_id,conversation_id,event_seq)")
            db.executemany("""INSERT INTO conversation_secretary_jobs
                (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
                 source,account_ref,peer_id,message_id,parent_job_id,attempt,status,created_at,updated_at)
                 VALUES('fixture-owner',?,'fixture-chat',?,'fixture-request','fixture-actor',
                   'fixture-source','fixture-account','fixture-peer',?,NULL,1,'failed',1,2)""",
                [("fixture-root", 1, "fixture-exact"), ("fixture-other", 2, "")])
        legacy(expected)
        fixed_sql(native_sql, "COPY_CURRENT_OLD_UNIQUE")
        assert rows(native_sql) == rows(expected)
        assert_index_contract(native_sql)
        by_id = {row["job_id"]: row for row in rows(native_sql)}
        assert by_id["fixture-root"]["message_id"] == "fixture-exact"
        assert by_id["fixture-other"]["message_id"] == ""
    finally:
        native_sql.close()
        expected.close()


def test_late_constraint_failure_rolls_back_fixed_sql():
    db = fixture(constant(RUST_TESTS, "INTERMEDIATE_DDL"))
    try:
        db.execute(constant(SOURCE, "CREATE_STATUS"))
        insert_intermediate(db, [("fixture-owner", "fixture-root", 1), ("fixture-owner", "fixture-gap", 3)])
        db.commit()
        before = schema(db), rows(db), db.execute("PRAGMA schema_version").fetchone()[0]
        with pytest.raises(sqlite3.IntegrityError):
            fixed_sql(db, "COPY_INTERMEDIATE")
        after = schema(db), rows(db), db.execute("PRAGMA schema_version").fetchone()[0]
        assert after == before
    finally:
        db.close()


@pytest.mark.parametrize("shape,copy", [
    ("PRE_RETRY", "COPY_PRE_RETRY_ADDITIVE"),
    ("INTERMEDIATE_DDL", "COPY_INTERMEDIATE_ADDITIVE"),
])
def test_actual_data_schema_additions_then_fixed_retry_copy(shape, copy):
    expected = fixture(constant(RUST_TESTS, shape))
    native_sql = fixture(constant(RUST_TESTS, shape))
    try:
        # Exact fixed additions that occur in _data_schema BEFORE the
        # secretary migration is called by the legacy store constructor.
        declarations = (
            "source TEXT NOT NULL DEFAULT ''",
            "account_ref TEXT NOT NULL DEFAULT ''",
            "peer_id TEXT NOT NULL DEFAULT ''",
            "message_id TEXT NOT NULL DEFAULT ''",
        )
        source = (ROOT / "src/universal_userio/store.py").read_text()
        block = source[source.index('for column in (\n            "source TEXT NOT NULL DEFAULT'):source.index("def _sqlite_index_overhead_migration")]
        assert all(declaration in block for declaration in declarations)
        for db in (expected, native_sql):
            if shape == "PRE_RETRY":
                insert_pre(db)
            else:
                insert_intermediate(db, [
                    ("fixture-owner", "fixture-root", 1),
                    ("fixture-owner", "fixture-child", 2),
                ])
            names = {row["name"] for row in db.execute("PRAGMA table_info(conversation_secretary_jobs)")}
            for declaration in declarations:
                if declaration.split()[0] not in names:
                    db.execute("ALTER TABLE conversation_secretary_jobs ADD COLUMN " + declaration)
            if shape == "PRE_RETRY":
                db.execute("UPDATE conversation_secretary_jobs SET source='fixture-source',account_ref='fixture-account',peer_id='fixture-peer' WHERE job_id='fixture-first'")
            else:
                db.execute("UPDATE conversation_secretary_jobs SET message_id='fixture-exact' WHERE job_id='fixture-child'")
        legacy(expected)
        fixed_sql(native_sql, copy)
        assert rows(native_sql) == rows(expected)
        assert_index_contract(native_sql)
    finally:
        native_sql.close()
        expected.close()
