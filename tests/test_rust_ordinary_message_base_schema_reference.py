from pathlib import Path
import re
import sqlite3

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store/src/ordinary_message_base_schema.rs"
LEGACY = ROOT / "src/universal_userio/store.py"
NAMES = ("conversations", "messages", "message_attachments",
         "messages_conversation_idx", "messages_source_freshness_idx")


def legacy_ddl():
    source = LEGACY.read_text()
    return [re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS " + name + r"\b.*?;", source, re.S).group()
            for name in NAMES]


def native_ddl():
    source = NATIVE.read_text()
    return [re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS main\." + name + r"\b.*?;", source, re.S).group()
            for name in NAMES]


def test_exact_fixed_legacy_ddl():
    assert [s.replace("main.", "") for s in native_ddl()] == legacy_ddl()


def schema(db):
    return db.execute("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY name").fetchall()


def test_reference_schema_rollback_idempotence():
    with sqlite3.connect(":memory:") as native, sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in native_ddl():
            native.execute(ddl)
        first = schema(native)
        for ddl in native_ddl():
            native.execute(ddl)
        assert schema(native) == first
        for ddl in legacy_ddl():
            legacy.execute(ddl)
        assert first == schema(legacy)
        native.rollback()
        assert schema(native) == []



def test_native_index_and_column_queries_match_legacy():
    source = NATIVE.read_text()
    key_query = re.search(r'r#"(SELECT name,desc,coll,cid.*?)"#', source, re.S).group(1)
    column_query = re.search(r'r#"(SELECT name,type,"notnull".*?)"#', source, re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        for ddl in native_ddl():
            db.execute(ddl)
        assert [row[:3] for row in db.execute(key_query, (NAMES[3],))] == [
            ("user_id", 0, "BINARY"), ("conversation_id", 0, "BINARY"),
            ("received_at", 0, "BINARY"),
        ]
        assert [row[:3] for row in db.execute(key_query, (NAMES[4],))] == [
            ("user_id", 0, "BINARY"), ("source", 0, "BINARY"),
            ("received_at", 1, "BINARY"), ("conversation_id", 0, "BINARY"),
        ]
        assert db.execute(column_query, ("messages", "direction")).fetchone() == (
            "direction", "TEXT", 1, "'incoming'", 0, 0)
        assert db.execute(column_query, ("message_attachments", "transcript")).fetchone() == (
            "transcript", "TEXT", 0, None, 0, 0)
        assert db.execute(column_query, ("conversations", "identity_id")).fetchone() == (
            "identity_id", "TEXT", 0, None, 0, 0)
        for table, expected in {
            "conversations": [("user_id", "id"), ("user_id", "conversation_key")],
            "messages": [("user_id", "source", "message_id")],
            "message_attachments": [("user_id", "source", "message_id", "idx")],
        }.items():
            names = [row[1] for row in db.execute("SELECT * FROM pragma_index_list(?)", (table,))
                     if row[2]]
            assert {tuple(row[0] for row in db.execute(key_query, (name,)))
                    for name in names} == set(expected)


def test_legacy_create_does_not_extend_an_older_compatible_table():
    with sqlite3.connect(":memory:") as db:
        db.execute("""CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,
            message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,sender TEXT NOT NULL,
            body TEXT NOT NULL,received_at REAL NOT NULL,seen_at REAL,
            PRIMARY KEY(user_id,source,message_id))""")
        before = db.execute("PRAGMA table_xinfo(messages)").fetchall()
        db.execute("BEGIN")
        for ddl in native_ddl():
            db.execute(ddl)
        assert db.execute("PRAGMA table_xinfo(messages)").fetchall() == before
        db.rollback()
        assert db.execute("PRAGMA table_xinfo(messages)").fetchall() == before
        assert db.execute("SELECT name FROM sqlite_schema WHERE name='conversations'").fetchone() is None
