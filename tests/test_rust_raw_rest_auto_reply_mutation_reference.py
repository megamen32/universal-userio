from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from universal_userio.auto_replies import AutoReplyRules

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_legacy_keyword_mutations_exact_scoped_cas_and_ledger():
    legacy=sqlite3.connect(":memory:");legacy.row_factory=sqlite3.Row
    legacy.executescript("CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,route_id TEXT);INSERT INTO conversations VALUES('owner','c','max','max:10','route');")
    store=SimpleNamespace(_lock=RLock(),_connection=legacy,accounts=lambda user_id:[{"id":"max:10","enabled":True,"capabilities":["reply"]}] if user_id=="owner" else [])
    rules=AutoReplyRules(SimpleNamespace(_store=store))
    native=sqlite3.connect(":memory:");native.row_factory=sqlite3.Row
    native.executescript((RUST/"auto_reply_schema.sql").read_text())
    for db in (legacy,native):
        db.execute("INSERT INTO auto_reply_rules VALUES('foreign','same','c','keyword','foreign','','private',1,0,9,1,1)")
        db.execute("INSERT INTO auto_reply_deliveries VALUES('owner','max','max:10','m','c','same','request','','unknown',1,1)")
        db.commit()
    insert=(RUST/"auto_reply_rule_insert.sql").read_text()
    update=(RUST/"auto_reply_rule_update.sql").read_text()
    delete=(RUST/"auto_reply_rule_delete.sql").read_text()
    fields={"conversation_id":"c","match_type":"keyword","pattern":"hello","flags":"i","reply_text":" reply ","enabled":True,"chatgpt_opt_in":False}
    ids=[rules.create("owner",fields)["id"],rules.create("owner",fields|{"pattern":"second"})["id"]]
    for id in ids:
        row=legacy.execute("SELECT * FROM auto_reply_rules WHERE user_id='owner' AND id=?",(id,)).fetchone()
        native.execute(insert,tuple(row))
    def contents(db):return [tuple(r) for r in db.execute("SELECT * FROM auto_reply_rules ORDER BY user_id,position,id")]
    assert contents(native)==contents(legacy)
    def apply_update(id):
        old=native.execute("SELECT * FROM auto_reply_rules WHERE user_id='owner' AND id=?",(id,)).fetchone()
        new=legacy.execute("SELECT * FROM auto_reply_rules WHERE user_id='owner' AND id=?",(id,)).fetchone()
        args=tuple(new[k] for k in ("conversation_id","match_type","pattern","flags","reply_text","enabled","chatgpt_opt_in","position","updated_at"))
        old_fields=tuple(old[k] for k in ("conversation_id","match_type","pattern","flags","reply_text","enabled","chatgpt_opt_in","position","created_at","updated_at"))
        assert native.execute(update,args+("foreign",id)+old_fields).rowcount==0
        assert native.execute(update,args+("owner",id)+old_fields[:-1]+(old_fields[-1]+1,)).rowcount==0
        assert native.execute(update,args+("owner",id)+old_fields).rowcount==1
    rules.update("owner",ids[0],fields|{"pattern":"updated","enabled":False});apply_update(ids[0])
    rules.toggle("owner",ids[0],True);apply_update(ids[0])
    rules.move("owner",ids[0],"down")
    for id in ids:apply_update(id)
    assert contents(native)==contents(legacy)
    old=native.execute("SELECT * FROM auto_reply_rules WHERE user_id='owner' AND id=?",(ids[0],)).fetchone()
    rules.delete("owner",ids[0])
    assert native.execute(delete,tuple(old)).rowcount==1
    apply_update(ids[1])
    assert contents(native)==contents(legacy)
    assert native.execute("SELECT state FROM auto_reply_deliveries").fetchone()[0]=="unknown"

def test_actual_personal_rule_route_no_claim_or_fake_matcher():
    source=(RUST/"native_raw_auto_reply_rules.rs").read_text()
    engine=(RUST/"auto_reply_rule_mutation.rs").read_text()
    assert "read_credential(" in source and "same_writer_credential(" in source and "personal_login_required" in source
    assert "stage_auto_reply_mutation(" in source and "verify_committed(" in source
    assert "safe_regex_backend_unavailable" in engine and "chatgpt_verified_ingress_unavailable" in engine
    assert "can_reply" in engine and "auto_reply_deliveries" not in engine.split("#[cfg(test)]",1)[0]
    assert "send_enabled" not in engine
