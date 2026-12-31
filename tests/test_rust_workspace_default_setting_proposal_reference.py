"""Actual legacy set_default statement parity, isolated fictional rows only."""
import ast
import sqlite3
from pathlib import Path
from contextlib import nullcontext
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
P = ROOT / "rust/userio-read-store/src"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
    CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,updated_at REAL,PRIMARY KEY(user_id,conversation_kind));
    CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
    CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
    CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
    CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
    CREATE TABLE workspace_events(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,eligible INTEGER);
    CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,sender_is_bot INTEGER);
    INSERT INTO conversations VALUES ('a','inherit','group'),('a','allow','group'),('a','ignore','group'),('a','excluded','group'),('a','direct','direct'),('a','bot','telegram_bot'),('b','inherit','group'),('b','bot','telegram_bot');
    INSERT INTO workspace_chat_rules VALUES ('a','allow','allow'),('a','ignore','ignore'),('a','excluded','allow');
    INSERT INTO workspace_exclusions VALUES ('a','excluded');
    INSERT INTO workspace_events VALUES ('a','inherit','other','1',1),('a','allow','other','2',1),('a','ignore','other','3',1),('a','excluded','other','4',1),('a','direct','tg','5',1),('a','bot','tg','6',1),('b','inherit','other','1',1),('b','bot','tg','6',1),('a','direct','other','5',1);
    INSERT INTO messages VALUES ('a','tg','5',1),('a','tg','6',1),('b','tg','6',1),('a','other','5',0);
    INSERT INTO user_preferences VALUES ('b','workspace_policy_revision','50',0);
    """)
    return db

def legacy(db):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    names={"set_workspace_default","workspace_policy","_bump_workspace_policy","user_preference"}
    fns=[n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name in names]
    ns={"time":SimpleNamespace(time=lambda:123.5)}
    exec(compile(ast.Module(body=fns,type_ignores=[]),"<actual legacy>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
    for name in names:setattr(Store,name,ns[name])
    return Store()

def visible(db):
    result=[]
    for table in ("workspace_policy_defaults","workspace_events","user_preferences"):
        result.append([tuple(r) for r in db.execute(f"SELECT * FROM {table} ORDER BY rowid")])
    return result

def test_fixed_statements_match_legacy_order_and_never_resurrect():
    expected,actual=fixture(),fixture()
    before=visible(actual)
    source=lambda name:(P/f"workspace_default_{name}.sql").read_text()
    for kind,enabled in (("group",False),("group",True),("telegram_bot",False),("telegram_bot",True),("group",True)):
        legacy(expected).set_workspace_default(conversation_kind=kind,enabled=enabled,user_id="a")
        actual.execute(source("upsert"),("a",kind,int(enabled),123.5))
        actual.execute(source("retire"),("a","a",kind,int(enabled)))
        if kind=="telegram_bot" and not enabled:
            actual.execute(source("retire_bot"),("a",))
        actual.execute(source("bump"),("a",123.5))
        assert visible(actual)==visible(expected)
        assert legacy(actual).workspace_policy(user_id="b")["revision"]==50
    assert [r[0] for r in actual.execute("SELECT eligible FROM workspace_events ORDER BY rowid")]==[0,1,0,0,0,0,1,1,1]
    assert legacy(actual).workspace_policy(user_id="a")["revision"]==5
    actual.rollback()
    assert visible(actual)==before

def test_actual_legacy_invalid_refuses_before_mutation():
    db=fixture()
    before=visible(db)
    for k,e,msg in (("bad",True,"unsupported conversation_kind"),("group",1,"enabled must be a boolean")):
        with pytest.raises(ValueError,match=msg):
            legacy(db).set_workspace_default(conversation_kind=k,enabled=e,user_id="a")
    assert visible(db)==before
