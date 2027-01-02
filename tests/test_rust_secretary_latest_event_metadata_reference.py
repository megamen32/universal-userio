"""Black-box SQLite contract for the exact native private metadata queries."""
from pathlib import Path
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"

def fixture():
    db=sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,received_at REAL,direction TEXT,deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
      CREATE TABLE workspace_events(user_id TEXT,seq INTEGER,source TEXT,message_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,seq));
      INSERT INTO conversations VALUES('a','chat','local','','','direct'),('a','old','local','','','unknown'),('b','chat','local','','','direct');
      INSERT INTO phone_conversation_aliases VALUES('a','old','chat'),('a','chain','old'),('b','foreign','chat');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,received_at,direction,deleted_at) VALUES
        (1,'a','local','first','chat',10,'incoming',NULL),
        (2,'a','local','tie','chat',10,'incoming',NULL),
        (3,'a','local','out','chat',20,'outgoing',NULL),
        (4,'a','local','deleted','chat',30,'incoming',1),
        (5,'b','local','first','chat',99,'incoming',NULL),
        (6,'a','other','first','old',50,'incoming',NULL);
      INSERT INTO workspace_events VALUES('a',1,'local','first','chat'),('a',2,'local','tie','chat'),
        ('a',3,'local','out','chat'),('a',4,'local','deleted','chat'),('b',1,'local','first','chat');
    """)
    return db

def select(db, owner, raw_chat):
    chat=db.execute("SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",(owner,raw_chat)).fetchone()
    chat=chat[0] if chat else raw_chat
    conversation=db.execute((P/"secretary_conversation_metadata.sql").read_text(),(owner,chat)).fetchone()
    if conversation is None:
        return "missing",None
    row=db.execute((P/"secretary_latest_event_metadata.sql").read_text(),(owner,chat)).fetchone()
    if row is not None and row[-1]!=conversation[0]:
        return "inconsistent",None
    return "observed",(conversation,row[:-1] if row else None)

def test_latest_incoming_tie_deleted_outgoing_and_one_hop():
    db=fixture()
    assert select(db,"a","old")==("observed",(("chat","local","","","direct"),(2,"tie","local",10.0)))
    assert select(db,"a","chain")==("observed",(("old","local","","","unknown"),None))

def test_cross_owner_missing_and_inconsistent_join_refusal():
    db=fixture()
    assert select(db,"b","chat")==("observed",(("chat","local","","","direct"),(1,"first","local",99.0)))
    assert select(db,"a","foreign")==("missing",None)
    db.execute("INSERT INTO workspace_events VALUES('a',5,'other','first','chat')")
    assert select(db,"a","chat")==("inconsistent",None)

def test_deleted_or_outgoing_only_yields_observed_empty():
    db=fixture()
    db.execute("DELETE FROM workspace_events WHERE user_id='a' AND seq IN (1,2)")
    assert select(db,"a","chat")==("observed",(("chat","local","","","direct"),None))

def test_actual_legacy_latest_event_sql_matches_ordinary_projection():
    import ast
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="conversation_secretary")
    sql=next(n.value for n in ast.walk(fn) if isinstance(n,ast.Constant) and isinstance(n.value,str) and "SELECT e.seq,e.message_id,e.source,m.received_at" in n.value)
    db=fixture()
    assert db.execute(sql,("a","chat")).fetchone()==select(db,"a","chat")[1][1]
    assert db.execute(sql,("a","old")).fetchone() is None
