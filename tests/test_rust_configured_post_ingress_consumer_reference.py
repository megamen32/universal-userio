from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_consumer_scope_terminal_cas_preserves_delivery_and_event():
    db=sqlite3.connect(":memory:")
    db.executescript((RUST/"inbound_listener_queue_schema.sql").read_text())
    db.executescript("CREATE TABLE auto_reply_deliveries(user_id TEXT,state TEXT);INSERT INTO auto_reply_deliveries VALUES('owner','unknown');")
    db.executemany("INSERT INTO post_ingress_listener_queue(user_id,source,account_ref,message_id,conversation_id,created_at) VALUES(?,?,?,?,?,?)",[("owner","max","max:10","id","conv",1),("foreign","max","max:10","id","conv",1),("owner","max","max:11","id","conv",1)])
    db.commit()
    sql=(RUST/"inbound_listener_queue_terminal.sql").read_text()
    db.execute("BEGIN")
    assert db.execute(sql,(10,"owner","max","max:10","id","wrong",1)).rowcount==0
    assert db.execute(sql,(10,"owner","max","max:10","id","conv",2)).rowcount==0
    assert db.execute(sql,(10,"owner","max","max:10","id","conv",1)).rowcount==1
    assert db.execute(sql,(11,"owner","max","max:10","id","conv",1)).rowcount==0
    assert db.execute("SELECT user_id,account_ref,auto_reply_done_at FROM post_ingress_listener_queue ORDER BY user_id,account_ref").fetchall()==[("foreign","max:10",None),("owner","max:10",10),("owner","max:11",None)]
    assert db.execute("SELECT * FROM auto_reply_deliveries").fetchall()==[("owner","unknown")]
    db.rollback()
    assert db.execute("SELECT auto_reply_done_at FROM post_ingress_listener_queue").fetchall()==[(None,),(None,),(None,)]

def test_consumer_exact_retained_scope_and_commit_readback():
    source=(RUST/"configured_post_ingress_consumer.rs").read_text()
    assert "owner.selected_poll_account()" in source and "observe_current_writer_identity" in source
    assert source.index("transaction_with_behavior(")<source.index("stage_terminal(")<source.index("tx.commit()")<source.index("verify_terminal(&store.connection")
    assert "INSERT INTO main.auto_reply_deliveries" not in source
