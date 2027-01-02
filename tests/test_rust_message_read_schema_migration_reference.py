"""Exact ordinary message DDL on disposable fictional SQLite only."""
from pathlib import Path
import re
import sqlite3

import pytest

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store"
FIXTURE = NATIVE / "tests/fixtures/message_read_schema_legacy.sql"


def native_statements():
    source = (NATIVE / "src/message_read_schema_migration.rs").read_text()
    columns = re.findall(r'"(ALTER TABLE main.messages ADD COLUMN [^"]+)"', source)
    index, = re.findall(r'"(CREATE INDEX IF NOT EXISTS main.messages_unread_conversation_idx [^"]+)"', source)
    assert len(columns) == 4
    return columns, index


def test_exact_native_statements_match_legacy_ordinary_column_and_index_ddl():
    columns, index = native_statements()
    legacy = (ROOT / "src/universal_userio/store.py").read_text()
    expected = [
        "ALTER TABLE messages ADD COLUMN direction TEXT NOT NULL DEFAULT 'incoming'",
        "ALTER TABLE messages ADD COLUMN sender_is_bot INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE messages ADD COLUMN provider_read INTEGER",
        "ALTER TABLE messages ADD COLUMN deleted_at REAL",
    ]
    assert [ddl.replace("main.messages", "messages") for ddl in columns] == expected
    assert expected[0] in legacy and expected[1] in legacy
    assert '("provider_read", "INTEGER")' in legacy and '("deleted_at", "REAL")' in legacy
    assert index.replace("main.messages_unread_conversation_idx", "messages_unread_conversation_idx") == "CREATE INDEX IF NOT EXISTS messages_unread_conversation_idx ON messages(user_id,conversation_id,deleted_at,seen_at)"
    assert "CREATE INDEX IF NOT EXISTS messages_unread_conversation_idx " in legacy
    assert "ON messages(user_id,conversation_id,deleted_at,seen_at)" in legacy
    assert all("outbox_receipt" not in ddl for ddl in columns)


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def exact_metadata_sql(prefix):
    source = (NATIVE / "src/message_read_schema_migration.rs").read_text()
    match = re.search(r'r#"(' + re.escape(prefix) + r'[\s\S]+?)"#', source)
    assert match, prefix
    return match.group(1)


def apply_fixed_sql(db):
    # Exercise exact production DDL and selected metadata SQL. Actual
    # validation/transactional native helper is separately tested by Rust
    # fictional fixtures, not claimed executed here.
    columns, index = native_statements()
    shapes = {
        "direction": ("TEXT", 1, "'incoming'", 0, 0),
        "sender_is_bot": ("INTEGER", 1, "0", 0, 0),
        "provider_read": ("INTEGER", 0, None, 0, 0),
        "deleted_at": ("REAL", 0, None, 0, 0),
    }
    column_sql = exact_metadata_sql('SELECT type,"notnull",dflt_value,pk,hidden')
    index_list_sql = exact_metadata_sql('SELECT "unique",origin,partial')
    index_xinfo_sql = exact_metadata_sql('SELECT name,"desc",coll')
    with db:
        db.execute("BEGIN IMMEDIATE")
        for ddl in columns:
            name = ddl.split(" ADD COLUMN ", 1)[1].split()[0]
            if db.execute(column_sql, (name,)).fetchone() is None:
                db.execute(ddl)
            if db.execute(column_sql, (name,)).fetchone() != shapes[name]:
                raise ValueError("incompatible column")
        db.execute(index)
        if db.execute(index_list_sql, ("messages_unread_conversation_idx",)).fetchone() != (0, "c", 0):
            raise ValueError("incompatible unread index")
        expected = [(name, 0, "BINARY") for name in ("user_id", "conversation_id", "deleted_at", "seen_at")]
        if db.execute(index_xinfo_sql, ("messages_unread_conversation_idx",)).fetchall() != expected:
            raise ValueError("incompatible unread index")


def test_exact_sql_adds_defaults_and_index_and_repeats_without_schema_change():
    db = fixture()
    before = db.execute("SELECT user_id,message_id,body,seen_at FROM messages ORDER BY user_id").fetchall()
    changes = db.total_changes
    apply_fixed_sql(db)
    assert db.total_changes == changes
    after = db.execute("SELECT user_id,message_id,body,seen_at FROM messages ORDER BY user_id").fetchall()
    assert after == before
    assert db.execute("SELECT direction,sender_is_bot,provider_read,deleted_at FROM messages ORDER BY user_id").fetchall() == [
        ("incoming", 0, None, None), ("incoming", 0, None, None)
    ]
    version = db.execute("PRAGMA main.schema_version").fetchone()[0]
    apply_fixed_sql(db)
    assert db.execute("PRAGMA main.schema_version").fetchone()[0] == version
    assert db.execute("SELECT user_id,message_id,body,seen_at FROM messages ORDER BY user_id").fetchall() == before
    db.close()


def test_exact_sql_rolls_back_ordinary_column_ddl_on_conflicting_index():
    db = fixture()
    db.executescript("CREATE TABLE fixture_other(value TEXT); CREATE INDEX messages_unread_conversation_idx ON fixture_other(value);")
    before = db.execute("PRAGMA main.table_info(messages)").fetchall()
    version = db.execute("PRAGMA main.schema_version").fetchone()[0]
    with pytest.raises(ValueError, match="incompatible unread index"):
        apply_fixed_sql(db)
    assert db.execute("PRAGMA main.table_info(messages)").fetchall() == before
    assert db.execute("PRAGMA main.schema_version").fetchone()[0] == version
    db.close()



@pytest.mark.parametrize("change,error", [
    ("ALTER TABLE messages ADD COLUMN sender_is_bot TEXT NOT NULL DEFAULT '0';", "incompatible column"),
    ("CREATE INDEX messages_unread_conversation_idx ON messages(user_id,conversation_id,seen_at DESC);", "incompatible unread index"),
])
def test_exact_metadata_sql_refuses_wrong_existing_shape_and_rolls_back(change, error):
    db = fixture()
    db.executescript(change)
    before = db.execute("PRAGMA main.table_info(messages)").fetchall()
    version = db.execute("PRAGMA main.schema_version").fetchone()[0]
    with pytest.raises(ValueError, match=error):
        apply_fixed_sql(db)
    assert db.execute("PRAGMA main.table_info(messages)").fetchall() == before
    assert db.execute("PRAGMA main.schema_version").fetchone()[0] == version
    db.close()
