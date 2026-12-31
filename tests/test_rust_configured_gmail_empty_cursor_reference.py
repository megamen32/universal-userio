from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"
ROOT=RUST.parents[2]

def test_actual_empty_initial_cursor_has_separate_sealed_branch():
    source=(RUST/"configured_inbound_cursor.rs").read_text()
    assert "GmailEmptyInitial" in source and "gmail_position" in source
    assert "rows.is_empty()" in source and "last_uid != 0" in source
    legacy=(ROOT/"src/universal_userio/account_connections.py").read_text()
    assert "if not pending and initial:" in legacy and "str(max(ids) if ids else 0)" in legacy

def test_actual_cursor_cas_persists_zero_then_next_positive():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key))")
    db.execute("INSERT INTO user_preferences VALUES('owner','source_cursor:email:fixture','41:8',1)")
    db.commit();db.execute("BEGIN")
    sql=(RUST/"inbound_cursor_update.sql").read_text()
    assert db.execute(sql,("42:0",2,"owner","source_cursor:email:fixture","41:8",1)).rowcount==1
    assert db.execute(sql,("42:1",3,"owner","source_cursor:email:fixture","42:0",2)).rowcount==1
    db.rollback()
    assert db.execute("SELECT value FROM user_preferences").fetchone()==("41:8",)
