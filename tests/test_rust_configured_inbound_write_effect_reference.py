from pathlib import Path
import sqlite3,re

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_selected_max_scope_calls_shared_held_transaction_effect():
    parent=(RUST/"configured_max_vault_source.rs").read_text()
    assert "stage_personal_rows" in parent and "stage_message_ingress_checked(" in parent
    assert "ObservedSelectedMax" in parent and "verify_personal_scope" in parent
    effect=(RUST/"configured_inbound_write.rs").read_text()
    assert "observe_current_writer_identity" in effect and "current_identity" in effect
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

def test_modern_gmail_exact_email_label_and_selected_recheck_inside_savepoint():
    source=(RUST/"configured_inbound_write.rs").read_text()
    scope=(RUST/"configured_inbound_account_scope.rs").read_text()
    assert re.search(r'Self::Gmail\s*\{\s*\.\.\s*\}\s*=>\s*"email"', scope)
    body=source.split("fn stage_message_ingress_checked",1)[1]
    assert body.index("savepoint()")<body.index("after(&phase)")<body.index("phase.commit()")

def test_modern_gmail_conversation_uses_account_sender_key():
    source=(RUST/"configured_inbound_conversation.rs").read_text()
    assert "conversation_key=?2" in source and "canonical_sender_address" in source
