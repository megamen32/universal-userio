"""Existing per-chat policy mutation contract and returned chat, synthetic DB."""
import ast
import pathlib
import sqlite3
import threading
from types import SimpleNamespace
import pytest

ROOT=pathlib.Path(__file__).resolve().parents[1]
SQL=ROOT/"rust/userio-read-store/src"
FIX=ROOT/"rust/userio-read-store/fixtures/workspace_chat_setting_effect.sql"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIX.read_text())
    return db

def snapshot(db):
    return {t:[tuple(r) for r in db.execute("SELECT * FROM "+t+" ORDER BY 1,2,3")]
        for t in ("workspace_chat_rules","workspace_exclusions","workspace_events","user_preferences")}

def legacy(db,chat,action,reason="new"):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    names={"resolve_conversation_id","_workspace_conversation_id","workspace_policy","user_preference",
           "_bump_workspace_policy","_invalidate_workspace_events_for_chat","account_ai_disabled",
           "set_workspace_chat_rule","workspace_chat_rules","evaluate_workspace_chat"}
    methods=[x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name in names]
    obj=ast.ClassDef(name="Legacy", bases=[],keywords=[],body=methods,decorator_list=[])
    ns={"time":SimpleNamespace(time=lambda:10.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[obj],type_ignores=[])),"legacy","exec"),ns)
    instance=ns["Legacy"]()
    instance._user=lambda owner:owner
    instance._lock=threading.RLock()
    instance._connection=db
    return instance.set_workspace_chat_rule(conversation_id=chat,action=action,reason=reason,user_id="a")

def candidate(db,chat,action,reason="new",revision=0,send=True):
    if action not in ("ignore","inherit","allow"): raise ValueError("action")
    reason=reason.strip()
    def q(name,*args):
        return db.execute((SQL/(name+".sql")).read_text(),args)
    with db:
        db.execute("BEGIN IMMEDIATE")
        stored=q("owner_send_preference_value","a").fetchone()
        if not send or stored[0]!="1": raise ValueError("send")
        raw=chat
        alias=q("conversation_delete_local_alias","a",raw).fetchone()
        chat=alias[0] if alias else raw
        if q("conversation_delete_local_alias","a",chat).fetchone(): raise ValueError("chain")
        scope=q("workspace_chat_setting_effect_scope","a",chat).fetchone()
        if scope is None: raise KeyError("conversation")
        source,account,peer,name,kind=tuple(scope)
        default=q("workspace_chat_setting_effect_default","a",kind).fetchone()
        default=bool(default[0]) if default else kind=="direct"
        old_rev=q("workspace_exclusion_effect_revision","a").fetchone()
        if (int(old_rev[0]) if old_rev else 0)!=revision: raise ValueError("stale")
        prior=q("workspace_exclusion_effect_rule","a",chat).fetchone()
        excluded=q("workspace_exclusion_effect_target","a",chat).fetchone()
        if action=="inherit":
            q("workspace_chat_setting_delete_rule","a",chat)
            q("workspace_chat_setting_delete_exclusion","a",chat)
            expected_rule=None
        else:
            q("workspace_chat_setting_upsert_rule","a",chat,action,reason,10,10)
            expected_rule=(action,reason,prior[2] if prior else 10,10)
            if action=="allow": q("workspace_chat_setting_delete_exclusion","a",chat)
            else: q("workspace_chat_setting_upsert_exclusion","a",chat,source,reason,10,10)
        expected_exclusion=(excluded[0] if excluded else source,reason,excluded[2] if excluded else 10,10) if action=="ignore" else None
        retire=action=="ignore" or (action=="inherit" and not default)
        if retire: q("workspace_chat_setting_retire","a",chat)
        q("workspace_default_bump","a",10)
        r=q("workspace_exclusion_effect_rule","a",chat).fetchone()
        e=q("workspace_exclusion_effect_target","a",chat).fetchone()
        assert (tuple(r) if r else None)==expected_rule
        assert (tuple(e) if e else None)==expected_exclusion
        if retire: assert q("workspace_exclusion_effect_remaining_eligible","a",chat).fetchone() is None
        assert tuple(q("workspace_exclusion_effect_revision","a").fetchone())==(str(revision+1),10)
        pref=q("workspace_chat_setting_effect_account","a","ai_disabled_account:"+account).fetchone()
        disabled=bool(account and pref and pref[0]=="1")
        allowed=not disabled and (action=="allow" or (action=="inherit" and default))
        return {"conversation_id":chat,"source":source,"account_ref":account,"peer_id":peer,"chat_name":name,
                "conversation_kind":kind,"action":action,"reason":"" if action=="inherit" else reason,
                "allowed":allowed,"account_ai_disabled":disabled,"effective_action":"allow" if allowed else "ignore","policy_revision":revision+1}

@pytest.mark.parametrize("chat,action",[("alias","ignore"),("alias","allow"),("chat","inherit"),("direct","inherit"),("missing","allow"),("chat","bad")])
def test_existing_graph_and_exact_response(chat,action):
    a,b=fixture(),fixture()
    try: answer=legacy(a,chat,action)
    except (ValueError,KeyError) as e:
        with pytest.raises(type(e)): candidate(b,chat,action)
    else: assert candidate(b,chat,action)==answer
    assert snapshot(a)==snapshot(b)

def test_repeated_allow_does_not_reactivate_retired_events():
    a,b=fixture(),fixture()
    assert legacy(a,"chat","ignore")==candidate(b,"chat","ignore")
    assert legacy(a,"chat","allow")==candidate(b,"chat","allow",revision=1)
    assert snapshot(a)==snapshot(b)

def test_stale_disabled_and_ignored_retire_roll_back():
    db=fixture()
    before=snapshot(db)
    with pytest.raises(ValueError,match="stale"): candidate(db,"chat","ignore",revision=9)
    with pytest.raises(ValueError,match="send"): candidate(db,"chat","ignore",send=False)
    db.execute("CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END")
    with pytest.raises(AssertionError): candidate(db,"chat","ignore")
    assert snapshot(db)==before
