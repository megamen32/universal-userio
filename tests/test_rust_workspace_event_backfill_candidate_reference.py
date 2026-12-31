"""Execute exact legacy constructor event backfill on fictional SQLite only."""
import ast
import sqlite3
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_candidate_source_retains_exact_predicates_without_effects():
    source=(RUST/"workspace_event_backfill_candidate.rs").read_text()
    assert "mod workspace_event_backfill_candidate;" in (RUST/"lib.rs").read_text()
    for fragment in ("&ExistingBootstrapObservation","owner.configured_facts().user_id()",
        "snapshot.marker_present", 'message.direction != "incoming"', "message.received_at.is_finite()",
        "existing.contains", "partial_cmp", "rowid.cmp(", "conversation.exclusion.is_some()",
        'action == Some("ignore")','action == Some("allow")',"default.enabled == 1",
        "MissingGlobalWriterCustody","MissingAllOwnerQueueSnapshot","MissingMarkerProof",
        "MissingPolicyEligibilityProof","MissingInsertAndSequenceProof"):
        assert fragment in source
    assert "rusqlite" not in source and "execute(" not in source and "INSERT " not in source
    assert "MissingPostBasePhase::WorkspaceEventBackfillAndQueueTime" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def legacy_method():
    tree=ast.parse(STORE.read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="_backfill_workspace_events")
    namespace={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy toy backfill>","exec"),namespace)
    return namespace[fn.name]

def fixture():
    db=sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
      CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,direction TEXT,received_at REAL,PRIMARY KEY(user_id,source,message_id));
      CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,
        UNIQUE(user_id,source,message_id));
    """)
    return db

@pytest.mark.parametrize("kind,action,excluded,default,expected",[
    ("direct",None,False,None,1),("group",None,False,None,0),
    ("group","allow",False,0,1),("direct","ignore",False,1,0),
    ("direct","allow",True,1,0),("group","inherit",False,1,1),
    ("direct",None,False,2,0),("direct","unsupported",False,None,1),
])
def test_actual_legacy_case_precedence_and_foreign_policy_refusal(kind,action,excluded,default,expected):
    db=fixture()
    try:
        db.execute("INSERT INTO conversations VALUES('fixture-owner','same-chat',?)",(kind,))
        db.execute("INSERT INTO conversations VALUES('foreign-owner','same-chat','direct')")
        db.execute("INSERT INTO workspace_exclusions VALUES('foreign-owner','same-chat')")
        db.execute("INSERT INTO workspace_chat_rules VALUES('foreign-owner','same-chat','ignore')")
        db.execute("INSERT INTO workspace_policy_defaults VALUES('foreign-owner',?,0)",(kind,))
        if excluded: db.execute("INSERT INTO workspace_exclusions VALUES('fixture-owner','same-chat')")
        if action is not None: db.execute("INSERT INTO workspace_chat_rules VALUES('fixture-owner','same-chat',?)",(action,))
        if default is not None: db.execute("INSERT INTO workspace_policy_defaults VALUES('fixture-owner',?,?)",(kind,default))
        db.execute("INSERT INTO messages VALUES('fixture-owner','fixture','m1','same-chat','incoming',1)")
        legacy_method()(SimpleNamespace(_connection=db))
        assert db.execute("SELECT user_id,message_id,eligible FROM workspace_events").fetchall()==[("fixture-owner","m1",expected)]
    finally: db.close()

def test_actual_legacy_order_incoming_join_dedup_and_marker():
    db=fixture()
    try:
        db.execute("INSERT INTO conversations VALUES('fixture-owner','same-chat','direct')")
        db.execute("INSERT INTO conversations VALUES('foreign-owner','foreign-chat','direct')")
        for rowid,msg,chat,direction,time in [(30,"same-time-later","same-chat","incoming",1),
            (20,"early","same-chat","incoming",0),(10,"same-time-first","same-chat","incoming",1),
            (40,"out","same-chat","outgoing",-1),(50,"foreign-chat-missing","foreign-chat","incoming",-1),
            (60,"already","same-chat","incoming",-2)]:
            db.execute("INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,direction,received_at) VALUES(?,'fixture-owner','fixture',?,?,?,?)",(rowid,msg,chat,direction,time))
        db.execute("INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible) VALUES('fixture-owner','fixture','already','old-chat',0)")
        legacy_method()(SimpleNamespace(_connection=db))
        assert db.execute("SELECT message_id,conversation_id,eligible FROM workspace_events ORDER BY seq").fetchall()==[
            ("already","old-chat",0),("early","same-chat",1),("same-time-first","same-chat",1),("same-time-later","same-chat",1)]
        db.execute("INSERT INTO messages VALUES('fixture-owner','fixture','after-marker','same-chat','incoming',2)")
        legacy_method()(SimpleNamespace(_connection=db))
        assert db.execute("SELECT COUNT(*) FROM workspace_events").fetchone()==(4,)
    finally: db.close()
