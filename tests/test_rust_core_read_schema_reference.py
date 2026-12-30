"""Exact synthetic Python schema reference for supported core read methods.

Only SQLite metadata. No real store, credential/provider rows, voice
dependency, admission construction, or readiness grant.
"""
from contextlib import closing
import json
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
            "SELECT name FROM main.sqlite_schema WHERE type='table'"
        )}
        assert names == {case["table"] for case in TABLES}
        assert "users" not in names and "api_tokens" not in names
    assert path.read_bytes() == before
    # Structural metadata facts are only one prerequisite; the independently
    # implemented pure plan and the private bootstrap stay unverified/503.
    plan = (ROOT / "rust/userio-read-store/src/core_read_dependency_plan.rs").read_text()
    assert "ReadDependencyState::Unverified" in plan
