"""Selected effect SQL and actual legacy oracle on fictional in-memory rows."""
import sqlite3
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_selected_snapshot_and_owner_compare_update_then_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,PRIMARY KEY(user_id,id));
      INSERT INTO conversations VALUES('a','c','sms',''),('b','c','sms',''),('a','bound','sms','old');
      INSERT INTO provider_accounts VALUES('a','sms','sms',1),('b','other','sms',1),('a','matrix','matrix',1);
    """)
    conversations=(RUST/"legacy_account_ref_effect_conversations.sql").read_text()
    accounts=(RUST/"legacy_account_ref_effect_accounts.sql").read_text()
    update=(RUST/"legacy_account_ref_effect_update.sql").read_text()
    before=db.execute(conversations).fetchall()
    assert before==[("a","bound","sms","old"),("a","c","sms",""),("b","c","sms","")]
    assert db.execute(accounts).fetchall()==[("a","sms","sms",1),("b","other","sms",1)]
    db.execute("BEGIN")
    assert db.execute(update,("sms","a","c","sms")).rowcount==1
    assert db.execute(update,("other","a","bound","sms")).rowcount==0
    assert db.execute(update,("other","b","c","matrix")).rowcount==0
    assert db.execute(conversations).fetchall()==[("a","bound","sms","old"),("a","c","sms","sms"),("b","c","sms","")]
    db.rollback()
    assert db.execute(conversations).fetchall()==before

def test_actual_stage_order_before_kind_peer_and_no_writer_activation():
    source=(RUST/"ordinary_base_order_observation.rs").read_text()
    assert source.index("migrate_conversation_account_ref_schema(tx)")<source.index("stage_isolated_legacy_account_ref_backfill(tx)")<source.index("migrate_conversation_schema(tx)")
    assert "MissingOrdinaryAdditivePhase::LaterPolicyAndDerivedPhases" in source
    effect=(RUST/"legacy_account_ref_effect.rs").read_text()
    assert "require_isolated_transaction" in effect
    assert "propose_legacy_account_ref" in effect
    assert "tx.commit(" not in effect and "Connection::open" not in effect
