"""Actual legacy exclusion add/remove statements, fictional SQLite only."""
import ast
from contextlib import nullcontext
from types import SimpleNamespace
import pytest
from test_rust_workspace_chat_setting_proposal_reference import fixture, visible, ROOT, P

def legacy(db):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    names={"add_workspace_exclusion","remove_workspace_exclusion","workspace_exclusions",
           "_invalidate_workspace_events_for_chat","_workspace_conversation_id",
           "resolve_conversation_id","_bump_workspace_policy","user_preference"}
    functions=[n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name in names]
    ns={"time":SimpleNamespace(time=lambda:123.5)}
    exec(compile(ast.Module(body=functions,type_ignores=[]),"<actual legacy>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
    for name in names:setattr(Store,name,ns[name])
    return Store()

def prepared():
    db=fixture()
    db.executescript("""
      INSERT INTO workspace_chat_rules VALUES ('a','direct','allow','keep',1,2),('a','stray','ignore','no exclusion',1,2);
      INSERT INTO workspace_exclusions VALUES ('a','orphan','toy','orphan',1,2);
      """)
    return db

def test_add_refreshes_source_remove_only_ignore_and_bumps_on_deleted_exclusion():
    expected,actual=prepared(),prepared()
    before=visible(actual)
    source=lambda name:(P/f"{name}.sql").read_text()
    for _ in range(2):
        result=legacy(expected).add_workspace_exclusion(user_id="a",conversation_id="old",reason=" fictional ")
        actual.execute(source("workspace_exclusion_add_upsert"),("a","group","toy","fictional",123.5,123.5))
        actual.execute(source("workspace_exclusion_add_ignore_rule"),("a","group","fictional",123.5,123.5))
        actual.execute(source("workspace_chat_setting_retire"),("a","group"))
        actual.execute(source("workspace_default_bump"),("a",123.5))
        assert visible(actual)==visible(expected)
        observed=next(x for x in legacy(actual).workspace_exclusions(user_id="a") if x["conversation_id"]=="group")
        assert observed==result and observed["source"]=="toy"
    for raw,canonical in [("old","group"),("old","group"),("direct","direct"),("stray","stray"),("orphan","orphan"),("missing","missing")]:
        result=legacy(expected).remove_workspace_exclusion(user_id="a",conversation_id=raw)
        cursor=actual.execute(source("workspace_chat_setting_delete_exclusion"),("a",canonical))
        actual.execute(source("workspace_exclusion_remove_ignore_rule"),("a",canonical))
        if cursor.rowcount:
            actual.execute(source("workspace_default_bump"),("a",123.5))
        assert not any(x["conversation_id"]==canonical for x in legacy(actual).workspace_exclusions(user_id="a"))
        assert result==(cursor.rowcount>0)
        assert visible(actual)==visible(expected)
    assert actual.execute("SELECT value FROM user_preferences WHERE user_id='a' AND key='workspace_policy_revision'").fetchone()[0]=="4"
    assert actual.execute("SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='direct'").fetchone()[0]=="allow"
    assert actual.execute("SELECT eligible FROM workspace_events WHERE user_id='a' AND conversation_id='group' LIMIT 1").fetchone()[0]==0
    actual.rollback()
    assert visible(actual)==before

def test_actual_legacy_add_missing_invalid_reason_refuses():
    db=prepared()
    before=visible(db)
    for kwargs,error in [
        ({"conversation_id":"unknown"},KeyError),
        ({"conversation_id":"old","reason":1},ValueError),
        ({"conversation_id":"old","reason":"x"*501},ValueError),
    ]:
        with pytest.raises(error):
            legacy(db).add_workspace_exclusion(user_id="a",**kwargs)
    assert visible(db)==before
