"""Legacy MAX pre-send pin, actual selected SQLite statements, fictional rows."""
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
      CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,status TEXT,delivery_evidence_json TEXT,PRIMARY KEY(user_id,id));
      INSERT INTO conversations VALUES('a','chat','max','account','42'),('b','chat','max','account','42');
      INSERT INTO drafts VALUES('a','draft','chat','sending','{"existing":1}'),('b','draft','chat','sending','{"foreign":true}');
    """)
    return db
class Legacy:
    def __init__(self,db):
        self._connection=db
        self._lock=threading.RLock()
    def _user(self,uid): return uid
def legacy_pin():
    src=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(x for x in ast.walk(src) if isinstance(x,ast.FunctionDef) and x.name=="pin_native_delivery_request")
    env={"json":json}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy-pin>","exec"),env)
    return env[fn.name]
def test_legacy_actual_first_pin_conflict_and_owner():
    db=fixture()
    f=legacy_pin()
    own=Legacy(db)
    f(own,"draft",user_id="a",source="max",account_ref="account",peer_id="42",native_id="0123")
    f(own,"draft",user_id="a",source="max",account_ref="account",peer_id="42",native_id="0123")
    with pytest.raises(ValueError,match="already bound"):
        f(own,"draft",user_id="a",source="max",account_ref="account",peer_id="42",native_id="123")
    with pytest.raises(ValueError,match="claim or account changed"):
        f(own,"draft",user_id="absent",source="max",account_ref="account",peer_id="42",native_id="123")
    rows={r[0]:json.loads(r[1]) for r in db.execute("SELECT user_id,delivery_evidence_json FROM drafts")}
    assert rows["a"]=={"existing":1,"native_claim":{"version":1,"source":"max","account_ref":"account","peer_id":"42","native_id":"0123"}}
    assert rows["b"]=={"foreign":True}
def test_native_selected_sql_isolated_owner_join_and_compare():
    db=fixture()
    select=(RUST/"draft_max_nonce_pin_select.sql").read_text()
    update=(RUST/"draft_max_nonce_pin_update.sql").read_text()
    row=db.execute(select,("a","draft")).fetchone()
    assert tuple(row)==("sending",'{"existing":1}',"max","account","42")
    assert db.execute(select,("absent","draft")).fetchone() is None
    assert tuple(db.execute(select,("b","draft")).fetchone())==("sending",'{"foreign":true}',"max","account","42")
    value='{"existing":1,"native_claim":{"version":1}}'
    assert db.execute(update,(value,"a","draft")).rowcount==1
    assert db.execute("SELECT delivery_evidence_json FROM drafts WHERE user_id='b'").fetchone()[0]=='{"foreign":true}'
    db.execute("UPDATE drafts SET status='approved' WHERE user_id='a'")
    assert db.execute(update,("other","a","draft")).rowcount==0
    assert db.execute("SELECT delivery_evidence_json FROM drafts WHERE user_id='a'").fetchone()[0]==value
