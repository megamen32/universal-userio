"""Existing owner-local workspace exclusion behavior against fixed native SQL."""
import ast
import pathlib
import sqlite3
import threading
from types import SimpleNamespace
import pytest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src"
FIX = ROOT / "rust/userio-read-store/fixtures/workspace_exclusion_effect.sql"
TABLES = ("workspace_exclusions", "workspace_chat_rules", "workspace_events", "user_preferences")

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIX.read_text())
    return db

def snapshot(db):
    return {t:[tuple(r) for r in db.execute("SELECT * FROM "+t+" ORDER BY 1,2,3")] for t in TABLES}

def legacy(db, op, chat, reason="new"):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    names={"resolve_conversation_id","_workspace_conversation_id","workspace_exclusions","user_preference",
           "_bump_workspace_policy","_invalidate_workspace_events_for_chat","add_workspace_exclusion","remove_workspace_exclusion"}
    methods=[x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name in names]
    obj=ast.ClassDef(name="Legacy",bases=[],keywords=[],body=methods,decorator_list=[])
    ns={"time":SimpleNamespace(time=lambda:10.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[obj],type_ignores=[])),"legacy","exec"),ns)
    instance=ns["Legacy"]()
    instance._user=lambda owner:owner
    instance._lock=threading.RLock()
    instance._connection=db
    return (instance.add_workspace_exclusion(conversation_id=chat,reason=reason,user_id="a")
        if op=="add" else instance.remove_workspace_exclusion(conversation_id=chat,user_id="a"))

def candidate(db,op,chat,reason="new",observed_revision=0,send=True):
    def q(name,*args):
        return db.execute((SQL/(name+".sql")).read_text(),args)
    with db:
        db.execute("BEGIN IMMEDIATE")
        actual=q("owner_send_preference_value","a").fetchone()
        if not send or actual is None or actual[0]!="1": raise ValueError("send")
        alias=q("conversation_delete_local_alias","a",chat).fetchone()
        chat=alias[0] if alias else chat
        current=q("workspace_exclusion_effect_revision","a").fetchone()
        rev=int(current[0]) if current else 0
        if rev!=observed_revision: raise ValueError("stale")
        prior=q("workspace_exclusion_effect_target","a",chat).fetchone()
        rule=q("workspace_exclusion_effect_rule","a",chat).fetchone()
        if op=="add":
            source=q("workspace_exclusion_effect_conversation","a",chat).fetchone()
            if source is None: raise KeyError("conversation")
            q("workspace_exclusion_add_upsert","a",chat,source[0],reason,10,10)
            q("workspace_exclusion_add_ignore_rule","a",chat,reason,10,10)
            q("workspace_chat_setting_retire","a",chat)
            q("workspace_default_bump","a",10)
            got=q("workspace_exclusion_effect_target","a",chat).fetchone()
            got_rule=q("workspace_exclusion_effect_rule","a",chat).fetchone()
            assert tuple(got)==(source[0],reason,prior[2] if prior else 10,10)
            assert tuple(got_rule)==("ignore",reason,rule[2] if rule else 10,10)
            assert q("workspace_exclusion_effect_remaining_eligible","a",chat).fetchone() is None
            expected=rev+1
            response=next(dict(r) for r in q("workspace_exclusions_read","a") if r["conversation_id"]==chat)
        else:
            removed=q("workspace_chat_setting_delete_exclusion","a",chat).rowcount
            q("workspace_exclusion_remove_ignore_rule","a",chat)
            if removed: q("workspace_default_bump","a",10)
            assert q("workspace_exclusion_effect_target","a",chat).fetchone() is None
            got_rule=q("workspace_exclusion_effect_rule","a",chat).fetchone()
            assert (None if got_rule is None else tuple(got_rule))==(tuple(rule) if rule and rule[0]!="ignore" else None)
            expected=rev+int(bool(removed))
            response=bool(removed)
        final=q("workspace_exclusion_effect_revision","a").fetchone()
        assert (int(final[0]) if final else 0)==expected
        return response

@pytest.mark.parametrize("op,chat",[("add","alias"),("remove","orphan"),("remove","absent"),("remove","chat"),("add","missing")])
def test_existing_graph(op,chat):
    a,b=fixture(),fixture()
    try: answer=legacy(a,op,chat)
    except KeyError:
        with pytest.raises(KeyError): candidate(b,op,chat)
    else: assert candidate(b,op,chat)==answer
    assert snapshot(a)==snapshot(b)

def test_repeated_add_preserves_created_and_bumps():
    a,b=fixture(),fixture()
    assert legacy(a,"add","chat")==candidate(b,"add","chat")
    assert legacy(a,"add","chat","again")==candidate(b,"add","chat","again",observed_revision=1)
    assert snapshot(a)==snapshot(b)

def test_trigger_and_stale_refuse_atomically():
    db=fixture()
    before=snapshot(db)
    with pytest.raises(ValueError,match="stale"): candidate(db,"add","chat",observed_revision=9)
    with pytest.raises(ValueError,match="send"): candidate(db,"add","chat",send=False)
    db.execute("CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END")
    with pytest.raises(AssertionError): candidate(db,"add","chat")
    assert snapshot(db)==before

def test_bump_trigger_cannot_invalidate_graph_and_commit():
    db=fixture()
    before=snapshot(db)
    db.execute("""CREATE TRIGGER sabotage AFTER INSERT ON user_preferences
        WHEN NEW.key='workspace_policy_revision'
        BEGIN UPDATE workspace_chat_rules SET action='allow' WHERE user_id='a' AND conversation_id='chat'; END""")
    with pytest.raises(AssertionError):
        candidate(db,"add","chat")
    assert snapshot(db)==before
