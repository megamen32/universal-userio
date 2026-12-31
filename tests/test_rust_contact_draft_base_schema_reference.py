"""Fixed base DDL parity, exercised on fictional in-memory SQLite only."""
import re
import sqlite3
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/contact_draft_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";', RUST).group(1).replace("main.", "")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_two_fixed_base_definitions():
    for name in ("CREATE_CONTACTS", "CREATE_DRAFTS"):
        assert normalized(fixed_sql(name)) in normalized(LEGACY)
    assert "CREATE TABLE IF NOT EXISTS main.draft_delivery_" not in RUST


def test_fresh_defaults_and_repeat():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_CONTACTS"))
    db.execute(fixed_sql("CREATE_DRAFTS"))
    cols = db.execute("PRAGMA table_info(contact_names)").fetchall()
    assert cols[-1][1:] == ("is_explicit", "INTEGER", 1, "1", 0)
    assert [r[5] for r in cols] == [1,2,3,0,0,0]
    draft = db.execute("PRAGMA table_info(drafts)").fetchall()
    assert len(draft) == 17
    assert [r[5] for r in draft[:2]] == [1,2]
    version = db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql("CREATE_CONTACTS"))
    db.execute(fixed_sql("CREATE_DRAFTS"))
    assert db.execute("PRAGMA schema_version").fetchone() == version


@pytest.mark.parametrize("partial", [False, True])
def test_old_partial_tables_unchanged(partial):
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,PRIMARY KEY(user_id,source,sender))")
    db.execute("CREATE TABLE drafts(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,approved_at REAL,outbox_receipt TEXT,PRIMARY KEY(user_id,id))")
    db.execute("INSERT INTO contact_names VALUES ('fictional-a','local','peer','name',1)")
    db.execute("INSERT INTO drafts VALUES ('fictional-a','draft','conversation','body','fixture',2,NULL,NULL)")
    if partial:
        db.execute("ALTER TABLE contact_names ADD COLUMN is_explicit INTEGER NOT NULL DEFAULT 0")
        db.execute("ALTER TABLE drafts ADD COLUMN schedule_date INTEGER")
    before = [db.execute(f"SELECT * FROM {table}").fetchall() for table in ["contact_names","drafts"]]
    v = db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql("CREATE_CONTACTS"))
    db.execute(fixed_sql("CREATE_DRAFTS"))
    assert db.execute("PRAGMA schema_version").fetchone() == v
    assert [db.execute(f"SELECT * FROM {table}").fetchall() for table in ["contact_names","drafts"]] == before


def test_sqlite_savepoint_rolls_back_first_create():
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE drafts(user_id TEXT,id TEXT)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_CONTACTS"))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(contact_names)").fetchall()
    assert db.execute("PRAGMA table_info(drafts)").fetchall()


def test_exact_separate_legacy_drafts_index_and_key_metadata():
    sql=fixed_sql("CREATE_DRAFTS_INDEX")
    assert normalized(sql) in normalized(LEGACY)
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_DRAFTS"))
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='drafts_conversation_idx'").fetchone()
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(sql)
    keys=[(r[2],r[3],r[4]) for r in db.execute("PRAGMA index_xinfo(drafts_conversation_idx)") if r[5]]
    assert keys==[("user_id",0,"BINARY"),("conversation_id",0,"BINARY"),("created_at",0,"BINARY")]
    v=db.execute("PRAGMA schema_version").fetchone()
    db.execute(sql)
    assert db.execute("PRAGMA schema_version").fetchone()==v
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='drafts_conversation_idx'").fetchone()
