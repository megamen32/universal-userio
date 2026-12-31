from pathlib import Path
import sqlite3,re

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_selected_max_scope_calls_shared_held_transaction_effect():
    parent=(RUST/"configured_max_poll_source.rs").read_text()
    assert "stage_selected_message_rows" in parent and "stage_message_ingress(" in parent
    effect=(RUST/"configured_inbound_write.rs").read_text()
    assert "lookup_owner_rows" in effect and "current_identity" in effect
    assert "savepoint()" in effect and "INSERT_MESSAGE" in effect
    assert "source_cursor" not in effect and "max-personal:" not in effect

def test_exact_existing_insert_sql_distinguishes_foreign_scope_and_duplicate():
    source=(RUST/"inbound_message_mutation_source.rs").read_text()
    sql=re.search(r'const INSERT_MESSAGE: &str = "(.*?)";',source,re.S).group(1)
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,PRIMARY KEY(user_id,source,message_id))")
    db.execute("BEGIN")
    row=("owner","max","max:10|20:30","c","sender","fictional","incoming",1,0,None,None,"","","")
    assert db.execute(sql,row).rowcount==1
    assert db.execute(sql,row).rowcount==0
    assert db.execute(sql,("foreign",*row[1:])).rowcount==1
    assert db.execute("SELECT conversation_id,body FROM messages WHERE user_id='owner' AND source='max' AND message_id=?",(row[2],)).fetchone()==("c","fictional")
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM messages").fetchone()==(0,)
