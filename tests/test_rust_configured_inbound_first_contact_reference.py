from pathlib import Path
import hashlib,sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_first_contact_is_bound_before_message_and_cursor():
    page=(RUST/"configured_inbound_page.rs").read_text()
    assert "ensure_first_contact(" in page
    assert page.index("ensure_first_contact(")<page.index("apply_row(")
    effect=(RUST/"configured_inbound_conversation.rs").read_text()
    # First contact now shares the same pure, owner-bound ID function with
    # local creation rather than repeating the digest inline.
    assert "crate::create_conversation_key_candidate::deterministic_local_id(owner,key)" in effect
    first=effect.split("fn ensure_first_contact(",1)[1]
    assert first.index("canonical_key(account, row.peer_id)?") < first.index("deterministic_id(owner, &key)")
    assert first.index("deterministic_id(owner, &key)") < first.index('include_str!("inbound_conversation_insert.sql")')
    helper=(RUST/"create_conversation_key_candidate.rs").read_text().split("fn deterministic_local_id",1)[1].split("#[path",1)[0]
    assert "Sha256" in helper and r'Sha256::digest(format!("{owner}\0{key}").as_bytes())' in helper
    assert 'format!("conv_{}",&digest[..24])' in helper
    assert "email-read-only" in effect
    assert "reply_rules" in effect and "contact_address_aliases" in effect

def test_actual_insert_sql_replay_scope_and_nullable_identity():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,conversation_kind TEXT,peer_id TEXT,account_ref TEXT,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key))")
    owner="owner";key="email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:alice@example.test"
    cid="conv_"+hashlib.sha256((owner+"\0"+key).encode()).hexdigest()[:24]
    sql=(RUST/"inbound_conversation_insert.sql").read_text()
    row=(owner,cid,key,"email-read-only","email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa","Alice@example.test",None,"approve",10,"direct","","email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    db.execute("BEGIN")
    assert db.execute(sql,row).rowcount==1
    assert db.execute(sql,row).rowcount==0
    assert db.execute("SELECT id,identity_id,peer_id FROM conversations WHERE user_id=?",(owner,)).fetchone()==(cid,None,"")
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM conversations").fetchone()==(0,)
