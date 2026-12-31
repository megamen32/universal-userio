"""Selected legacy policy SQL on fictional rows; no live data."""
import sqlite3
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_selected_classification_then_eligibility_precedence_and_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,source TEXT,account_ref TEXT,peer_id TEXT,sender TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,received_at REAL);
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER);
      CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      INSERT INTO conversations VALUES('a','tg','old','telegram','acc','','sender','unknown'),('a','wa','wa','whatsapp','','','x@g.us','unknown'),('a','sms','sms','sms','','','sender','unknown'),('b','tg','other','telegram','acc','8','sender','unknown');
      INSERT INTO messages VALUES('a','tg','telegram','7:event',1);
      INSERT INTO workspace_events VALUES(1,'a','telegram','e1','tg',0,0),(2,'a','whatsapp','e2','wa',1,0),(3,'a','sms','e3','sms',0,0),(4,'b','telegram','e4','tg',0,0);
      INSERT INTO workspace_chat_rules VALUES('a','wa','allow'),('b','tg','ignore');
    """)
    classification=(RUST/"workspace_policy_effect_classification.sql").read_text()
    negative=(RUST/"workspace_policy_effect_eligibility_negative.sql").read_text()
    positive=(RUST/"workspace_policy_effect_eligibility_positive.sql").read_text()
    db.execute("BEGIN")
    for statement in classification.split(";"):
        if statement.strip(): db.execute(statement)
    assert db.execute("SELECT user_id,id,peer_id,conversation_kind FROM conversations ORDER BY user_id,id").fetchall()==[("a","sms","","direct"),("a","tg","7","direct"),("a","wa","","group"),("b","tg","8","direct")]
    db.execute(negative)
    db.execute(positive)
    assert db.execute("SELECT eligible FROM workspace_events ORDER BY seq").fetchall()==[(1,),(1,),(1,),(0,)]
    db.rollback()
    assert db.execute("SELECT peer_id FROM conversations WHERE user_id='a' AND id='tg'").fetchone()==("",)

def test_actual_policy_is_before_event_backfill_and_marker_only_after_rows():
    parent=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert parent.index("stage_workspace_event_flags(tx)")<parent.index("stage_isolated_workspace_policy(")<parent.index("stage_isolated_workspace_event_backfill(tx)")
    effect=(RUST/"workspace_policy_effect.rs").read_text()
    assert "workspace_conversation_kind_backfilled_v1" in effect
    assert "require_isolated_transaction" in effect
    assert "tx.commit(" not in effect and "Connection::open" not in effect
