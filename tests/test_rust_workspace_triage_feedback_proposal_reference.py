"""Actual feedback UPDATE parity only; synthetic readback does not expire drafts."""
import ast
import re
import sqlite3
from pathlib import Path
from contextlib import nullcontext
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
SQL=ROOT/"rust/userio-read-store/src/workspace_triage_feedback_update.sql"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,
      feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,updated_at REAL,PRIMARY KEY(user_id,event_seq));
      INSERT INTO workspace_triage VALUES ('a',1,'req','completed',NULL,NULL,NULL,1),('a',2,'req2','review',NULL,NULL,NULL,2),('b',1,'req','completed',NULL,NULL,NULL,3);
      """)
    return db

def legacy(db):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    names={"record_workspace_triage_feedback","_triage_request_id","_triage_actor"}
    fns=[n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name in names]
    clock=iter((123.5,124.5)*12)
    ns={"re":re,"time":SimpleNamespace(time=lambda:next(clock))}
    exec(compile(ast.Module(body=fns,type_ignores=[]),"<actual legacy feedback update>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
        # The real legacy readback expires drafts and reads bodies. This toy
        # fixture observes only update metadata; it never exercises those effects.
        def workspace_triage(self,*,event_seq,request_id,user_id):
            row=db.execute("SELECT feedback_label,feedback_actor,feedback_at FROM workspace_triage WHERE user_id=? AND event_seq=? AND request_id=?",(user_id,event_seq,request_id)).fetchone()
            return {"feedback":dict(row)}
    for name in names:setattr(Store,name,ns[name])
    return Store()

def visible(db):
    return [tuple(r) for r in db.execute("SELECT * FROM workspace_triage ORDER BY user_id,event_seq")]

def test_feedback_update_matches_actual_legacy_completed_and_repeat():
    expected,actual=fixture(),fixture()
    before=visible(actual)
    sql=SQL.read_text()
    for label in ("important","important","not_important","ignore_chat"):
        legacy(expected).record_workspace_triage_feedback(event_seq=1,request_id=" req ",label=label,actor="mcp:fictional",user_id="a")
        changed=actual.execute(sql,(label,"mcp:fictional",123.5,124.5,"a",1,"req")).rowcount
        assert changed==1
        assert visible(actual)==visible(expected)
    for event,request in [(1,"wrong"),(2,"req2"),(3,"missing")]:
        with pytest.raises(ValueError,match="completed triage not found"):
            legacy(expected).record_workspace_triage_feedback(event_seq=event,request_id=request,label="important",actor="mcp:fictional",user_id="a")
        assert actual.execute(sql,("important","mcp:fictional",123.5,124.5,"a",event,request)).rowcount==0
        assert visible(actual)==visible(expected)
    actual.rollback()
    assert visible(actual)==before

def test_actual_legacy_invalid_label_request_actor_refuses_before_write():
    db=fixture()
    before=visible(db)
    store=legacy(db)
    for changes,error in [
        ({"label":"unknown"},"unsupported triage feedback"),
        ({"request_id":"unsafe text"},"request_id must be"),
        ({"actor":""},"actor must be"),
    ]:
        args={"event_seq":1,"request_id":"req","label":"important","actor":"mcp:fictional","user_id":"a"}
        args.update(changes)
        with pytest.raises(ValueError,match=error):
            store.record_workspace_triage_feedback(**args)
    assert visible(db)==before
