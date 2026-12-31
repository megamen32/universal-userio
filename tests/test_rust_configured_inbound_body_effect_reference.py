from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_complete_page_uses_ordinary_body_rule_and_touch():
    page=(RUST/"configured_inbound_page.rs").read_text()
    assert "BodyPolicy::LegacyOrdinary(now)" in page
    assert "inserted || outcome.body_changed" in page
    effect=(RUST/"configured_inbound_body.rs").read_text()
    assert "old_placeholder" in effect and "new_is_text" in effect

def test_actual_body_edit_cas_preserves_foreign_row_and_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,edited_at REAL,PRIMARY KEY(user_id,source,message_id));INSERT INTO messages VALUES('owner','max','m','c','old',NULL),('other','max','m','c','foreign',NULL);")
    db.execute("BEGIN")
    sql=(RUST/"inbound_body_edit.sql").read_text()
    assert db.execute(sql,("new",10,"owner","max","m","c","wrong",None)).rowcount==0
    assert db.execute(sql,("new",10,"owner","max","m","c","old",None)).rowcount==1
    assert db.execute("SELECT body,edited_at FROM messages WHERE user_id='owner'").fetchone()==("new",10)
    db.rollback()
    assert db.execute("SELECT user_id,body,edited_at FROM messages ORDER BY user_id").fetchall()==[("other","foreign",None),("owner","old",None)]
