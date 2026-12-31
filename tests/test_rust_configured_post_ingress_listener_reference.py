from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_listener_queue_exact_legacy_gate_and_atomic_replay():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,PRIMARY KEY(user_id,key));CREATE TABLE auto_reply_deliveries(user_id TEXT,state TEXT);INSERT INTO auto_reply_deliveries VALUES('owner','unknown');INSERT INTO user_preferences VALUES('other','ai_disabled_account:max:10','1');")
    db.executescript((RUST/"inbound_listener_queue_schema.sql").read_text())
    sql=(RUST/"inbound_listener_queue_insert.sql").read_text()
    def stage(id, accepted=True, direction="incoming", reconciliation=False):
        return db.execute(sql,("owner","max","max:10",id,"conv",12.5,accepted,direction,reconciliation)).rowcount
    db.execute("BEGIN")
    assert stage("incoming")==1
    assert stage("incoming",False)==0
    assert stage("outgoing",True,"outgoing")==0
    assert stage("reconciliation",True,"incoming",True)==0
    db.execute("INSERT INTO user_preferences VALUES('owner','ai_disabled_account:max:10','1')")
    assert stage("disabled")==0
    assert db.execute("SELECT user_id,source,account_ref,message_id,conversation_id,created_at FROM post_ingress_listener_queue").fetchall()==[("owner","max","max:10","incoming","conv",12.5)]
    assert db.execute("SELECT * FROM auto_reply_deliveries").fetchall()==[("owner","unknown")]
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM post_ingress_listener_queue").fetchone()==(0,)

def test_actual_page_enqueue_and_readback_before_cursor():
    page=(RUST/"configured_inbound_page.rs").read_text()
    body=page.split("fn stage_complete_text_rows(",1)[1]
    assert body.index("let inserted =")<body.index("stage_listener_event(")<body.index("evidence.recheck(")
    assert "verify_listener_event(" in page.split("impl PageEvidence",1)[1]
    assert "result.recheck(&phase" in page
