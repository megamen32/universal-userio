"""Actual selected workspace SQL on fictional SQLite; no live data."""
import sqlite3
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_selected_ordered_candidate_sql_and_marker_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,direction TEXT,received_at REAL,PRIMARY KEY(user_id,source,message_id));
      CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER DEFAULT 0,UNIQUE(user_id,source,message_id));
      INSERT INTO conversations VALUES('a','direct','direct'),('a','group','group'),('b','direct','direct');
      INSERT INTO workspace_chat_rules VALUES('b','direct','ignore');
      INSERT INTO messages VALUES('a','fixture','old','direct','incoming',1),('a','fixture','group','group','incoming',2),('b','fixture','new','direct','incoming',3),('a','fixture','out','direct','outgoing',4);
      INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible,reconciled) VALUES('a','fixture','old','direct',0,1);
    """)
    select=(RUST/"workspace_event_backfill_effect_candidates.sql").read_text()
    assert db.execute(select).fetchall()==[("a","fixture","old","direct",1),("a","fixture","group","group",0),("b","fixture","new","direct",0)]
    db.execute("BEGIN")
    db.execute("INSERT OR IGNORE INTO workspace_events(user_id,source,message_id,conversation_id,eligible) "+select)
    db.execute("INSERT INTO settings VALUES('workspace_events_backfilled_v1','1')")
    assert db.execute("SELECT user_id,message_id,eligible,reconciled FROM workspace_events ORDER BY seq").fetchall()==[("a","old",0,1),("a","group",0,0),("b","new",0,0)]
    db.rollback()
    assert db.execute("SELECT user_id,message_id FROM workspace_events").fetchall()==[("a","old")]
    assert not db.execute("SELECT 1 FROM settings").fetchone()

def test_actual_postbase_writes_only_after_policy_marker_and_before_queue_assignment():
    scope=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert scope.index("stage_telegram_state_schema(tx)")<scope.index("stage_isolated_workspace_event_backfill(tx)")<scope.index("stage_workspace_queued_at_metadata(tx)")<scope.index("stage_isolated_workspace_queue_time(")
    assert "MissingPostBasePhase::WorkspaceEventBackfillAndQueueTime" not in scope
    assert "MissingPostBasePhase::WritableCustody" in scope
    effect=(RUST/"workspace_event_backfill_effect.rs").read_text()
    assert "workspace_conversation_kind_backfilled_v1" in effect
    assert "workspace_events_backfilled_v1" in effect
    assert "require_isolated_transaction" in effect
    assert "tx.commit(" not in effect and "Connection::open" not in effect
