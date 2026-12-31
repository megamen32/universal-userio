"""Actual legacy per-chat policy mutation parity, fictional database only."""
import ast
import sqlite3
from pathlib import Path
from contextlib import nullcontext
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,sender TEXT,conversation_kind TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
      CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_events(user_id TEXT,conversation_id TEXT,eligible INTEGER);
      CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
      INSERT INTO conversations VALUES ('a','group','toy','acc','peer','fake','group',1),('a','direct','toy','acc','peer2','fake2','direct',2),('b','group','other','acc','peer','fake','group',1);
      INSERT INTO phone_conversation_aliases VALUES ('a','old','group'),('b','old','group');
      INSERT INTO workspace_chat_rules VALUES ('a','group','allow','old',1,2),('b','group','allow','foreign',1,2);
      INSERT INTO workspace_exclusions VALUES ('a','group','old-source','old',1,2),('b','group','other','foreign',1,2);
      INSERT INTO workspace_events VALUES ('a','group',1),('a','direct',1),('b','group',1),('a','group',0);
      INSERT INTO user_preferences VALUES ('b','workspace_policy_revision','99',0);
      """)
    return db

def legacy(db):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    names={"set_workspace_chat_rule","_invalidate_workspace_events_for_chat","_workspace_conversation_id",
           "resolve_conversation_id","_bump_workspace_policy","workspace_policy","user_preference",
           "workspace_chat_rules","evaluate_workspace_chat","account_ai_disabled"}
    functions=[n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name in names]
    ns={"time":SimpleNamespace(time=lambda:123.5)}
    exec(compile(ast.Module(body=functions,type_ignores=[]),"<actual legacy>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
    for name in names:setattr(Store,name,ns[name])
    return Store()

def visible(db):
    return [[tuple(r) for r in db.execute(f"SELECT * FROM {table} ORDER BY rowid")] for table in
            ("workspace_chat_rules","workspace_exclusions","workspace_events","user_preferences")]

def test_fixed_statements_match_actual_chat_rule_branch_order():
    expected,actual=fixture(),fixture()
    before=visible(actual)
    source=lambda name:(P/f"workspace_chat_setting_{name}.sql").read_text()
    for raw,canonical,action,default in [
        ("direct","direct","inherit",True),
        ("old","group","ignore",False),
        ("old","group","allow",False),
        ("old","group","inherit",False),
        ("direct","direct","ignore",True),
        ("direct","direct","allow",True),
        ("direct","direct","inherit",True),
    ]:
        legacy(expected).set_workspace_chat_rule(user_id="a",conversation_id=raw,action=action,reason=" fictional ")
        if action=="inherit":
            actual.execute(source("delete_rule"),("a",canonical))
            actual.execute(source("delete_exclusion"),("a",canonical))
        else:
            actual.execute(source("upsert_rule"),("a",canonical,action,"fictional",123.5,123.5))
            if action=="allow":
                actual.execute(source("delete_exclusion"),("a",canonical))
            else:
                actual.execute(source("upsert_exclusion"),("a",canonical,"toy","fictional",123.5,123.5))
        if action=="ignore" or (action=="inherit" and not default):
            actual.execute(source("retire"),("a",canonical))
        actual.execute((P/"workspace_default_bump.sql").read_text(),("a",123.5))
        assert visible(actual)==visible(expected)
    assert [r[0] for r in actual.execute("SELECT eligible FROM workspace_events ORDER BY rowid")]==[0,0,1,0]
    assert legacy(actual).workspace_policy(user_id="a")["revision"]==7
    assert legacy(actual).workspace_policy(user_id="b")["revision"]==99
    actual.rollback()
    assert visible(actual)==before

def test_actual_legacy_missing_wrong_action_long_reason_refuse_before_write():
    db=fixture()
    before=visible(db)
    store=legacy(db)
    for kwargs,error in [
        ({"conversation_id":"unknown","action":"ignore"},KeyError),
        ({"conversation_id":"old","action":"wrong"},ValueError),
        ({"conversation_id":"old","action":"allow","reason":"x"*501},ValueError),
    ]:
        with pytest.raises(error):
            store.set_workspace_chat_rule(user_id="a",**kwargs)
    assert visible(db)==before
