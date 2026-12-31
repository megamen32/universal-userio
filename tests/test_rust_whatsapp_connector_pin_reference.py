"""Actual legacy WA identity pin, selected SQLite statements, fictional rows."""
import ast
import json
import sqlite3
import threading
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,status TEXT,body TEXT,delivery_attempt_generation INTEGER,delivery_evidence_json TEXT,PRIMARY KEY(user_id,id));
      INSERT INTO conversations VALUES('a','chat','whatsapp','account','peer'),('b','chat','whatsapp','account','peer');
      INSERT INTO drafts VALUES('a','draft','chat','sending','hello',2,'{"other":1}'),('b','draft','chat','sending','hello',2,'{"foreign":true}');
    """)
    return db
class Legacy:
    def __init__(self,db):
        self._connection=db
        self._lock=threading.RLock()
    def _user(self,uid): return uid
def legacy_pin():
    src=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(x for x in ast.walk(src) if isinstance(x,ast.FunctionDef) and x.name=="pin_whatsapp_connector_attempt")
    env={"json":json}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy-pin-wa>","exec"),env)
    return env[fn.name]
def test_actual_legacy_original_attempt_and_changed_scope():
    db=fixture()
    f=legacy_pin()
    own=Legacy(db)
    args=dict(user_id="a",account_ref="account",peer_id="peer",generation=2,body="hello")
    f(own,"draft",**args)
    f(own,"draft",**args)
    for change in ({"user_id":"absent"},{"account_ref":"other"},{"peer_id":"other"},{"generation":3},{"body":"changed"}):
        with pytest.raises(ValueError,match="original claim changed"):
            f(own,"draft",**dict(args,**change))
    rows={r[0]:json.loads(r[1]) for r in db.execute("SELECT user_id,delivery_evidence_json FROM drafts")}
    assert rows["a"]=={"other":1,"whatsapp_connector_claim":{"version":1,"attempt_id":"draft:2","account_ref":"account","peer_id":"peer","body_sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824","generation":2}}
    assert rows["b"]=={"foreign":True}
def test_native_selected_sql_isolated_owner_join_and_compare():
    db=fixture()
    select=(RUST/"draft_whatsapp_connector_pin_select.sql").read_text()
    update=(RUST/"draft_whatsapp_connector_pin_update.sql").read_text()
    assert tuple(db.execute(select,("a","draft")).fetchone())==("sending","hello",2,'{"other":1}',"whatsapp","account","peer")
    assert db.execute(select,("absent","draft")).fetchone() is None
    assert tuple(db.execute(select,("b","draft")).fetchone())==("sending","hello",2,'{"foreign":true}',"whatsapp","account","peer")
    value='{"other":1,"whatsapp_connector_claim":{"version":1}}'
    assert db.execute(update,(value,"a","draft",2,"hello")).rowcount==1
    assert db.execute("SELECT delivery_evidence_json FROM drafts WHERE user_id='b'").fetchone()[0]=='{"foreign":true}'
    for generation,body in [(3,"hello"),(2,"other")]:
        assert db.execute(update,("other","a","draft",generation,body)).rowcount==0
    db.execute("UPDATE drafts SET status='approved' WHERE user_id='a'")
    assert db.execute(update,("other","a","draft",2,"hello")).rowcount==0
    assert db.execute("SELECT delivery_evidence_json FROM drafts WHERE user_id='a'").fetchone()[0]==value
