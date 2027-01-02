"""Exact synthetic Python schema reference for supported core read methods.

Only SQLite metadata. No real store, credential/provider rows, voice
dependency, admission construction, or readiness grant.
"""
from contextlib import closing
import json
import re
from pathlib import Path
import sqlite3

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/core_read_schema.json"
TABLES = json.loads(FIXTURE.read_text())


def readonly(path):
    return sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)


def reference_facts(db):
    issues = []
    for case in TABLES:
        table = case["table"]
        main = db.execute(
            "SELECT type,wr FROM pragma_table_list(?) WHERE schema='main'", (table,)
        ).fetchone()
        if main is None:
            issues.append(("missing_table", table))
            continue
        shadow = db.execute(
            "SELECT type FROM pragma_table_list(?) WHERE schema='temp'", (table,)
        ).fetchone()
        rowid_shadow = db.execute(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo(?, 'main') "
            "WHERE name='rowid' COLLATE NOCASE)", (table,)
        ).fetchone()[0]
        explicit_collation = db.execute(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' "
            "AND name=? COLLATE NOCASE AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
            (table,),
        ).fetchone()[0]
        pk_members = db.execute(
            "SELECT count(*) FROM pragma_table_xinfo(?, 'main') WHERE pk>0", (table,)
        ).fetchone()[0]
        expected_pk_members = sum(pk > 0 for _, _, _, pk in case["columns"])
        if (main[0] != "table" or shadow is not None or explicit_collation
                or pk_members > expected_pk_members
                or (case["requires_rowid"] and (main[1] or rowid_shadow))):
            issues.append(("incompatible_table", table))
            continue
        for name, ty, nn, pk in case["columns"]:
            actual = db.execute(
                'SELECT type,"notnull",pk,hidden FROM pragma_table_xinfo(?, \'main\') '
                'WHERE name=?', (table, name)
            ).fetchone()
            if actual is None:
                issues.append(("missing_column", table, name))
            elif (actual[0].strip().upper(), bool(actual[1]), actual[2], actual[3]) != (
                    ty, nn, pk, 0):
                issues.append(("incompatible_column", table, name))
    return issues


def test_actual_python_store_has_required_core_metadata(tmp_path):
    path = tmp_path / "synthetic.sqlite"
    store = SQLiteUserIOStore(path)
    store.close()
    before = path.read_bytes()
    with closing(readonly(path)) as db:
        assert reference_facts(db) == []
    assert path.read_bytes() == before


def test_workspace_event_prerequisites_match_current_legacy_ddl():
    # The current native event query uses these previously unchecked
    # structural facts. Extract only its existing three ordinary DDL
    # statements; do not instantiate an auth/runtime/production database.
    required = {
        "workspace_events": [
            ["seq", "INTEGER", False, 1],
            ["user_id", "TEXT", True, 0],
            ["source", "TEXT", True, 0],
            ["message_id", "TEXT", True, 0],
            ["conversation_id", "TEXT", True, 0],
            ["eligible", "INTEGER", True, 0],
        ],
        "messages": [
            ["sender", "TEXT", True, 0],
            ["sender_is_bot", "INTEGER", True, 0],
        ],
        "conversations": [["route_id", "TEXT", True, 0]],
    }
    reference = {case["table"]: case["columns"] for case in TABLES}
    source = (ROOT / "src/universal_userio/store.py").read_text()
    with closing(sqlite3.connect(":memory:")) as db:
        for table, columns in required.items():
            assert table in reference, f"{table} absent from startup schema observation"
            for spec in columns:
                assert spec in reference[table], f"{table}.{spec[0]} absent from startup schema observation"
            ddl = re.search(
                rf"CREATE TABLE IF NOT EXISTS {table} \(.*?\n\s*\);", source, re.S,
            )
            assert ddl, table
            db.execute(ddl.group())
            facts = {
                name: (ty, bool(nn), pk, hidden)
                for name, ty, nn, pk, hidden in db.execute(
                    "SELECT name,type,\"notnull\",pk,hidden FROM pragma_table_xinfo(?)",
                    (table,),
                )
            }
            for name, ty, nn, pk in columns:
                assert facts[name] == (ty, nn, pk, 0)
    # Older stores are brought to this exact schema before the legacy
    # workspace query can run. Both additions are mandatory legacy startup
    # migrations, not optional fields on the current query.
    assert "ALTER TABLE workspace_events ADD COLUMN eligible INTEGER NOT NULL DEFAULT 0" in source
    assert "ALTER TABLE messages ADD COLUMN sender_is_bot INTEGER NOT NULL DEFAULT 0" in source


def fixture_database(path, sql=""):
    db = sqlite3.connect(path)
    db.executescript(";\n".join(case["ddl"] for case in TABLES) + ";")
    db.executescript(sql)
    db.close()


@pytest.mark.parametrize(
    "change,expected",
    [
        ("DROP TABLE user_preferences", [("missing_table", "user_preferences")]),
        ("ALTER TABLE messages DROP COLUMN provider_read",
         [("missing_column", "messages", "provider_read")]),
        ("DROP TABLE workspace_events", [("missing_table", "workspace_events")]),
        ("ALTER TABLE workspace_events DROP COLUMN eligible",
         [("missing_column", "workspace_events", "eligible")]),
        ("ALTER TABLE messages DROP COLUMN sender",
         [("missing_column", "messages", "sender")]),
        ("ALTER TABLE messages DROP COLUMN sender_is_bot",
         [("missing_column", "messages", "sender_is_bot")]),
        ("ALTER TABLE conversations DROP COLUMN route_id",
         [("missing_column", "conversations", "route_id")]),
        ("DROP TABLE workspace_events;"
         "CREATE TABLE workspace_events(seq TEXT PRIMARY KEY,user_id TEXT NOT NULL,"
         "source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL);",
         [("incompatible_column", "workspace_events", "seq")]),
        ("DROP TABLE user_preferences;"
         "CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,"
         "value INTEGER NOT NULL, PRIMARY KEY(user_id,key));",
         [("incompatible_column", "user_preferences", "value")]),
        ("DROP TABLE user_preferences;"
         "CREATE VIEW user_preferences AS SELECT '' user_id,'' key,'' value;",
         [("incompatible_table", "user_preferences")]),
        ("DROP TABLE user_preferences;"
         "CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,"
         "value TEXT NOT NULL,version INTEGER NOT NULL,PRIMARY KEY(user_id,key,version));",
         [("incompatible_table", "user_preferences")]),
        ("ALTER TABLE messages ADD COLUMN rowid INTEGER",
         [("incompatible_table", "messages")]),
        ("DROP TABLE user_preferences;"
         "CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,"
         "key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));",
         [("incompatible_table", "user_preferences")]),
        ("DROP TABLE user_preferences;"
         "CREATE TABLE user_preferences(user_id TEXT COLLATE RTRIM NOT NULL,"
         "key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id COLLATE BINARY,key));",
         [("incompatible_table", "user_preferences")]),
    ],
)
def test_missing_or_malformed_fixture_metadata(tmp_path, change, expected):
    path = tmp_path / "changed.sqlite"
    fixture_database(path, change)
    before = path.read_bytes()
    with closing(readonly(path)) as db:
        assert reference_facts(db) == expected
    assert path.read_bytes() == before


def test_fixture_omits_voice_auth_data_and_cannot_grant_readiness(tmp_path):
    path = tmp_path / "selected-core.sqlite"
    fixture_database(path)
    before = path.read_bytes()
    with closing(readonly(path)) as db:
        assert reference_facts(db) == []
        names = {row[0] for row in db.execute(
            "SELECT name FROM main.sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'"
        )}
        assert names == {case["table"] for case in TABLES}
        assert "users" not in names and "api_tokens" not in names
    assert path.read_bytes() == before
    # Structural metadata facts are only one prerequisite; the independently
    # implemented pure plan and the private bootstrap stay unverified/503.
    plan = (ROOT / "rust/userio-read-store/src/core_read_dependency_plan.rs").read_text()
    assert "ReadDependencyState::Unverified" in plan
