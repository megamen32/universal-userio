from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_selected_unknown_kind_promoted_before_workspace():
    source=(RUST/"configured_inbound_conversation.rs").read_text()
    assert "promote_unknown_kind(" in source
    body=source.split("fn ensure_first_contact(",1)[1]
    assert 'existing.kind == "unknown"' in body and "promote_unknown_kind(" in body
    page=(RUST/"configured_inbound_page.rs").read_text()
    assert page.index("ensure_first_contact(")<page.index("apply_workspace(")

def test_actual_kind_cas_only_unknown_same_scope_and_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,updated_at REAL,PRIMARY KEY(user_id,id));INSERT INTO conversations VALUES('owner','c','max','max:10','20','unknown',1),('other','c','max','max:10','20','unknown',1);")
    sql=(RUST/"inbound_conversation_kind_promote.sql").read_text()
    db.execute("BEGIN")
    assert db.execute(sql,("direct","owner","c","max","wrong","20")).rowcount==0
    assert db.execute(sql,("direct","owner","c","max","max:10","20")).rowcount==1
    assert db.execute(sql,("group","owner","c","max","max:10","20")).rowcount==0
    assert db.execute("SELECT user_id,conversation_kind,updated_at FROM conversations ORDER BY user_id").fetchall()==[("other","unknown",1),("owner","direct",1)]
    db.rollback()
    assert db.execute("SELECT conversation_kind FROM conversations WHERE user_id='owner'").fetchone()==("unknown",)
