"""Exact configured preference SQL and legacy metadata parity on fictional rows."""
from pathlib import Path
import json
import re
import sqlite3

import pytest

ROOT = Path(__file__).resolve().parents[1] / "rust/userio-read-store"
SOURCE = ROOT / "src/owner_capability_preferences.rs"


def sql_query():
    source = SOURCE.read_text()
    match = re.search(r'const CONFIGURED_CAPABILITY_SQL: &str = "([^"]+)";', source)
    assert match, "configured same-store fixed preference observation SQL missing"
    return match.group(1)


def legacy_display(value):
    return str("1" if value is None else value).strip().lower() not in {"0", "false", "no", "off"}


def test_exact_fixed_query_uses_existing_legacy_fixture():
    query = sql_query()
    assert "main.user_preferences" in query
    with sqlite3.connect(":memory:") as db:
        db.executescript((ROOT / "tests/fixtures/owner_capability_preferences.sql").read_text())
        db.execute("INSERT INTO user_preferences VALUES('fixture-all-OFF','capability:read','1',0)")
        before = db.total_changes
        cases = json.loads((ROOT / "tests/fixtures/owner_capability_preferences.json").read_text())
        for case in cases:
            rows = db.execute(query, (case["owner"],)).fetchall()
            assert all(owner == case["owner"] for owner, _, _ in rows)
            raw = {key: value for _, key, value in rows}
            assert len(raw) == len(rows)
            actual = {name: legacy_display(raw.get("capability:" + name)) for name in ("read", "subscribe", "download")}
            actual["send"] = legacy_display(raw.get("capability:send", raw.get("send_enabled")))
            assert actual == case["capabilities"]
        assert db.total_changes == before


def exact_metadata_sql(name, raw=False):
    source = SOURCE.read_text()
    if raw:
        pattern = rf'const {name}: &str\s*=\s*r#"([\s\S]+?)"#;'
    else:
        pattern = rf'const {name}: &str\s*=\s*"([^"]+)";'
    match = re.search(pattern, source)
    assert match, name
    return match.group(1)


GOOD = "CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));"


@pytest.mark.parametrize("create,expected", [
    (GOOD, True),
    ("", False),
    ("CREATE VIEW user_preferences AS SELECT '' AS user_id,'' AS key,'' AS value;", False),
    (GOOD + "CREATE TEMP TABLE user_preferences(user_id TEXT,key TEXT,value TEXT);", False),
    ("CREATE TABLE user_preferences(user_id INTEGER NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));", False),
    ("CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));", False),
    ("CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT,PRIMARY KEY(user_id,key));", False),
    ("CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,other TEXT NOT NULL,PRIMARY KEY(user_id,key,other));", False),
])
def test_exact_schema_metadata_cannot_masquerade_as_absent_preferences(create, expected):
    # Execute exact native metadata SQL over only a disposable fictional
    # table. The Rust fixture separately exercises real receipt observation.
    with sqlite3.connect(":memory:") as db:
        db.executescript(create)
        actual = db.execute(exact_metadata_sql("CONFIGURED_CAPABILITY_TABLE_SQL")).fetchone() == (1, 0)
        if actual:
            actual = db.execute(exact_metadata_sql("CONFIGURED_CAPABILITY_SCHEMA_SQL")).fetchone() == (2, 0)
        if actual:
            for column, pk in (("user_id", 1), ("key", 2), ("value", 0)):
                actual &= db.execute(exact_metadata_sql("CONFIGURED_CAPABILITY_COLUMN_SQL", raw=True), (column,)).fetchone() == ("TEXT", 1, pk, 0)
        assert actual == expected


def test_observation_is_not_authority_constructor():
    source = SOURCE.read_text()
    assert "pub(crate) fn observe_configured_capabilities" in source
    assert "pub(crate) fn current_values" in source
    assert "receipt.current_identity(store)" in source
    assert "AdmittedOwner::from_admission" not in source
    assert "VerifiedCapabilityMask" not in source
    assert "NativeVerifiedReadRequest" not in source
