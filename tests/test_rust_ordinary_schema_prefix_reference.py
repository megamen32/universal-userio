"""Synthetic exact legacy prefix order and extracted fixed SQL rollback.

Does not execute the Rust caller; native transaction tests remain mandatory.
No deployment database, account record, worker or external effect.
"""
import ast
import re
import sqlite3
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store/src"
PREFIX = NATIVE / "ordinary_schema_prefix.rs"


def test_legacy_and_native_prefix_order_remains_explicitly_incomplete():
    source = (ROOT / "src/universal_userio/store.py").read_text()
    order = ("_auth_schema", "_bootstrap_owner", "_data_schema",
             "_sqlite_index_overhead_migration", "_contact_names_migration",
             "_conversation_secretary_jobs_migration", "_workspace_policy_migration")
    tree = ast.parse(source)
    init, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
             and node.name == "__init__"
             and all(any(isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute)
                         and call.func.attr == name for call in ast.walk(node)) for name in order)]
    calls = {}
    for call in ast.walk(init):
        if isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute) and call.func.attr in order:
            calls[call.func.attr] = call.lineno
    assert [calls[name] for name in order] == sorted(calls.values())

    text = PREFIX.read_text()
    stage = text.split("fn stage_prefix(", 1)[1].split("pub(crate) fn observe_ordinary_prefix", 1)[0]
    positions = [stage.index(name) for name in (
        "stage_index_overhead_cleanup(transaction)",
        "migrate_contact_names_schema(transaction)",
        "stage_secretary_schema(transaction)",
    )]
    assert positions == sorted(positions)
    observer = text.split("pub(crate) fn observe_ordinary_prefix", 1)[1]
    assert observer.index(".rollback()") < observer.index("let pending = staged?")
    assert ".commit(" not in text
    assert "BaseAndWorkspacePolicyProofMissing" in observer


def fixture(intermediate=False):
    db = sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE message_attachments(
          user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
          idx INTEGER NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE TABLE visitor_sessions(visitor_hash BLOB PRIMARY KEY,user_id TEXT UNIQUE NOT NULL);
      CREATE INDEX message_attachments_msg_idx ON message_attachments(user_id,source,message_id);
      CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);
      CREATE TABLE contact_names(user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
          name TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,source,sender));
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,message_id TEXT NOT NULL);
      INSERT INTO workspace_events(seq,user_id,message_id) VALUES(1,'fixture-owner','fixture-event');
      INSERT INTO contact_names VALUES('fixture-owner','fixture-source','fixture-contact','fictional-label',1);
      INSERT INTO message_attachments VALUES('fixture-owner','fixture-source','fixture-event',0);
      INSERT INTO visitor_sessions VALUES(X'00','fixture-owner');
    """)
    schema = (NATIVE / "secretary_schema_migration_tests.rs").read_text()
    name = "INTERMEDIATE_DDL" if intermediate else "PRE_RETRY"
    ddl, = re.findall(rf'const {name}: &str = r#"(.*?)"#;', schema, re.S)
    db.execute(ddl)
    if intermediate:
        db.execute("ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT ''")
        db.executemany("""INSERT INTO conversation_secretary_jobs
          (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,source,account_ref,
           peer_id,attempt,status,created_at,updated_at)
          VALUES('fixture-owner',?,'fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer',?,'failed',1,2)""",
          [("fixture-root", 1), ("fixture-gap", 3)])
    else:
        db.execute("""INSERT INTO conversation_secretary_jobs
          (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,status,created_at,updated_at)
          VALUES('fixture-owner','fixture-root','fixture-chat',1,'fixture-request','fixture-actor','failed',1,2)""")
        for declaration in (
            "source TEXT NOT NULL DEFAULT ''", "account_ref TEXT NOT NULL DEFAULT ''",
            "peer_id TEXT NOT NULL DEFAULT ''", "message_id TEXT NOT NULL DEFAULT ''",
        ):
            db.execute("ALTER TABLE conversation_secretary_jobs ADD COLUMN " + declaration)
    db.commit()
    return db


def snapshot(db):
    result = [
        db.execute("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name").fetchall(),
        db.execute("PRAGMA main.schema_version").fetchone(),
        db.execute("PRAGMA main.user_version").fetchone(),
    ]
    for table in ("message_attachments", "visitor_sessions", "contact_names", "conversation_secretary_jobs"):
        result.append(db.execute("SELECT * FROM " + table).fetchall())
    return result


def fixed_statements(intermediate):
    index_source = (NATIVE / "sqlite_index_overhead_migration.rs").read_text()
    index, = re.findall(r'const FIXED_DROP_SQL: &str = r#"(.*?)"#;', index_source, re.S)
    contact_source = (NATIVE / "contact_names_schema_migration.rs").read_text()
    contact, = re.findall(r'"(ALTER TABLE main\.contact_names ADD COLUMN is_explicit INTEGER NOT NULL DEFAULT 0)"', contact_source)
    secretary = (NATIVE / "secretary_schema_migration.rs").read_text()
    create, = re.findall(r'const CREATE_TABLE: &str = r#"(.*?)"#;', secretary, re.S)
    status, = re.findall(r'const CREATE_STATUS: &str = "([^"]+)";', secretary, re.S)
    root, = re.findall(r'const CREATE_ROOT: &str = "([^"]+)";', secretary, re.S)
    copy_name = "secretary_migration_copy_intermediate_additive.sql" if intermediate else "secretary_migration_copy_pre_additive.sql"
    copy = (NATIVE / copy_name).read_text()
    return [s.strip() for s in index.split(";") if s.strip()] + [
        contact,
        "DROP INDEX IF EXISTS main.conversation_secretary_jobs_status_idx",
        "DROP INDEX IF EXISTS main.conversation_secretary_jobs_root_idx",
        "ALTER TABLE main.conversation_secretary_jobs RENAME TO legacy_conversation_secretary_jobs",
        create, copy, "DROP TABLE main.legacy_conversation_secretary_jobs", status, root,
    ]


@pytest.mark.parametrize("intermediate", [False, True])
def test_exact_staged_sql_rolls_back_whole_prefix_even_at_late_constraint_failure(intermediate):
    db = fixture(intermediate)
    try:
        before = snapshot(db)
        db.execute("BEGIN IMMEDIATE")

        def stage():
            for sql in fixed_statements(intermediate):
                db.execute(sql)
        if intermediate:
            with pytest.raises(sqlite3.IntegrityError):
                stage()
        else:
            stage()
            assert db.execute("SELECT is_explicit FROM contact_names").fetchone() == (0,)
            assert db.execute("SELECT message_id,attempt FROM conversation_secretary_jobs").fetchone() == ("fixture-event", 1)
        assert db.execute("PRAGMA main.user_version").fetchone() == (0,)
        assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='message_attachments_msg_idx'").fetchone()
        db.rollback()
        assert snapshot(db) == before
    finally:
        db.close()
