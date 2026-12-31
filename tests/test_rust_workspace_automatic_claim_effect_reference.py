from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_automatic_pending_oldest_scope_and_lease_occupancy():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE workspace_events(user_id TEXT,seq INTEGER,source TEXT,conversation_id TEXT,queued_at REAL,eligible INTEGER);CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT);CREATE TABLE workspace_claims(user_id TEXT,event_seq INTEGER,status TEXT,lease_expires_at REAL);INSERT INTO conversations VALUES('owner','a','direct'),('owner','b','group'),('other','a','direct');INSERT INTO workspace_events VALUES('owner',1,'telegram','a',1,1),('owner',2,'telegram','a',2,1),('owner',3,'telegram','a',3,1),('owner',4,'telegram','a',4,0),('owner',5,'telegram','b',5,1),('owner',6,'max','b',6,1),('other',7,'telegram','a',7,1);INSERT INTO workspace_claims VALUES('owner',1,'claimed',99),('owner',2,'claimed',1000),('owner',3,'failed',1000);")
    sql=(RUST/"workspace_automatic_pending.sql").read_text()
    assert [r[0] for r in db.execute(sql,("owner",0,True,100))]==[1,3,6]
    assert [r[0] for r in db.execute(sql,("owner",1,False,100))]==[3,5,6]
    assert [r[0] for r in db.execute(sql,("other",0,True,100))]==[7]

def test_actual_batch_and_claim_writes_are_scoped_and_rollbackable():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE workspace_batches(user_id TEXT,leader_seq INTEGER,event_seq INTEGER,PRIMARY KEY(user_id,event_seq));CREATE TABLE workspace_claims(user_id TEXT,event_seq INTEGER,worker_id TEXT,lease_token_hash TEXT,status TEXT,lease_expires_at REAL,attempts INTEGER,claimed_at REAL,updated_at REAL,completed_at REAL,last_error TEXT,PRIMARY KEY(user_id,event_seq));")
    db.execute("BEGIN")
    member=(RUST/"workspace_automatic_member.sql").read_text()
    coalesce=(RUST/"workspace_automatic_coalesce.sql").read_text()
    claim=(RUST/"workspace_claim_acquire.sql").read_text()
    assert db.execute(member,("owner",3,1)).rowcount==1
    assert db.execute(member,("owner",3,3)).rowcount==1
    assert db.execute(coalesce,("owner",1,100,"coalesced into event 3")).rowcount==1
    assert db.execute(claim,("owner",3,"worker","digest",700,1,100,None,None)).rowcount==1
    assert db.execute(claim,("owner",3,"other","different",800,2,110,"failed",700)).rowcount==0
    assert db.execute(claim,("other",3,"worker","digest",700,1,100,None,None)).rowcount==1
    assert db.execute("SELECT user_id,event_seq,status,attempts FROM workspace_claims ORDER BY user_id,event_seq").fetchall()==[("other",3,"claimed",1),("owner",1,"completed",0),("owner",3,"claimed",1)]
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM workspace_claims").fetchone()==(0,)
    assert db.execute("SELECT COUNT(*) FROM workspace_batches").fetchone()==(0,)
