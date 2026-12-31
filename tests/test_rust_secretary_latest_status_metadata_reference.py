"""Black-box exact latest status-only metadata, no content columns."""
from pathlib import Path
import ast
from test_rust_secretary_latest_event_metadata_reference import fixture,select,P

ROOT=Path(__file__).resolve().parents[1]

def add_status(db):
    db.executescript("""
      CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,status TEXT,attempts INTEGER,PRIMARY KEY(user_id,event_seq));
      CREATE TABLE conversation_secretary_jobs(user_id TEXT,conversation_id TEXT,event_seq INTEGER,status TEXT,attempt INTEGER,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id,event_seq,attempt));
      INSERT INTO workspace_triage VALUES('a',1,'completed',2),('a',2,'pending',1),('b',1,'foreign',1);
      INSERT INTO conversation_secretary_jobs VALUES
       ('a','chat',3,'older',1,20,20),
       ('a','chat',1,'tie-lower-seq',1,30,30),
       ('a','chat',2,'tie-lower-attempt',1,30,30),
       ('a','chat',2,'accepted',2,30,40),
       ('a','old',9,'wrong-chat',1,99,99),
       ('b','chat',1,'foreign',1,99,99);
    """)
    return db

def status(db,owner,raw):
    state,info=select(db,owner,raw)
    if state!="observed": return state,None
    chat,event=info
    if event is None:return "observed",(None,None)
    triage=db.execute((P/"secretary_latest_triage_status.sql").read_text(),(owner,chat[0])).fetchone()
    job=db.execute((P/"secretary_latest_job_status.sql").read_text(),(owner,chat[0])).fetchone()
    return "observed",(triage,job)

def test_latest_triage_and_job_order_only_exact_chat_owner():
    db=add_status(fixture())
    assert status(db,"a","old")==("observed",((2,"pending",1),(2,"accepted",2,30.0,40.0)))
    assert status(db,"b","chat")==("observed",((1,"foreign",1),(1,"foreign",1,99.0,99.0)))

def test_no_event_has_no_status_query_even_without_status_schema():
    db=fixture()
    assert status(db,"a","chain")==("observed",(None,None))
    assert status(db,"a","foreign")==("missing",None)

def test_ordinary_event_without_status_is_observed_empty():
    db=add_status(fixture())
    db.execute("DELETE FROM workspace_triage WHERE user_id='a'")
    db.execute("DELETE FROM conversation_secretary_jobs WHERE user_id='a'")
    assert status(db,"a","chat")==("observed",(None,None))

def test_actual_legacy_winning_rows_match_status_projection():
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="conversation_secretary")
    texts=[n.value for n in ast.walk(fn) if isinstance(n,ast.Constant) and isinstance(n.value,str)]
    triage=next(t for t in texts if "SELECT wt.* FROM workspace_triage" in t)
    job=next(t for t in texts if "SELECT * FROM conversation_secretary_jobs" in t)
    db=add_status(fixture())
    tr=db.execute(triage,("a","chat")).fetchone()
    jb=db.execute(job,("a","chat")).fetchone()
    assert status(db,"a","chat")[1]==(tr[1:],jb[2:])
