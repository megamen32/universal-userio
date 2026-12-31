from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from universal_userio.auto_replies import AutoReplyRules

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_legacy_auto_reply_schema_and_exact_owner_ordered_get():
    legacy=sqlite3.connect(":memory:");legacy.row_factory=sqlite3.Row
    rules=AutoReplyRules(SimpleNamespace(_store=SimpleNamespace(_lock=RLock(),_connection=legacy)))
    native=sqlite3.connect(":memory:");native.row_factory=sqlite3.Row
    ddl=(RUST/"auto_reply_schema.sql").read_text()
    native.executescript(ddl)
    normalize=lambda sql:"".join(sql.lower().split()) if sql else sql
    objects=lambda db:[(r[0],r[1],normalize(r[2])) for r in db.execute("SELECT type,name,sql FROM sqlite_schema ORDER BY name")]
    assert objects(native)==objects(legacy)
    rows=[("owner","b","c","keyword","hi","i","reply",1,0,2,1,1),("owner","a","c","regex","x","","reply2",0,1,1,1,1),("foreign","a","c","keyword","secret","","foreign reply",1,0,1,1,1)]
    for db in (legacy,native):
        db.executemany("INSERT INTO auto_reply_rules VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",rows)
        db.execute("INSERT INTO auto_reply_deliveries VALUES('owner','max','max:10','m','c','b','request','','unknown',1,1)")
        db.commit()
    native.executescript(ddl)
    got=[]
    for row in native.execute((RUST/"auto_reply_rules_read.sql").read_text(),("owner",)):
        item=dict(row);item["enabled"]=bool(item["enabled"]);item["chatgpt_opt_in"]=bool(item["chatgpt_opt_in"]);got.append(item)
    assert got==rules.list("owner")
    assert rules.capabilities()=={"chatgpt_live":False}
    assert native.execute("SELECT state FROM auto_reply_deliveries").fetchone()[0]=="unknown"

def test_personal_rest_rule_list_has_exact_service_denial_and_actual_native_capability():
    direct=(RUST/"read_staged_direct_metadata.rs").read_text().split("fn direct_target",1)[1]
    assert "ConfiguredMetadataTarget::AutoReplyRules" in direct
    completion=(RUST/"read_configured_metadata_completion.rs").read_text()
    dispatch=(RUST/"read_configured_metadata_owner_dispatch.rs").read_text()
    assert "bound.target==ConfiguredMetadataTarget::AutoReplyRules" in "".join(completion.split()) and "personal_login_required" in completion
    assert "selected_target==ConfiguredMetadataTarget::AutoReplyRules" in "".join(dispatch.split())
    assert "auto_reply_rules_in_snapshot(" in dispatch
    assert '"chatgpt_live":false' in (RUST/"auto_reply_schema.rs").read_text()
    assert "stage_auto_reply_schema(tx)" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
