"""Existing default setting transaction contract on synthetic SQLite only."""
import ast
import pathlib
import sqlite3
import threading
from types import SimpleNamespace
import pytest

ROOT=pathlib.Path(__file__).resolve().parents[1]
SQL=ROOT/"rust/userio-read-store/src"
FIX=ROOT/"rust/userio-read-store/fixtures/workspace_default_effect.sql"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIX.read_text())
    return db

def snapshot(db):
    return {t:[tuple(r) for r in db.execute("SELECT * FROM "+t+" ORDER BY 1,2,3")]
        for t in ("workspace_policy_defaults","workspace_events","user_preferences")}

def legacy(db,kind,enabled):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    names={"set_workspace_default","workspace_policy","_bump_workspace_policy","user_preference"}
    methods=[x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name in names]
    obj=ast.ClassDef(name="Legacy", bases=[],keywords=[],body=methods,decorator_list=[])
    ns={"time":SimpleNamespace(time=lambda:10.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[obj],type_ignores=[])),"legacy","exec"),ns)
    instance=ns["Legacy"]()
    instance._user=lambda owner:owner
    instance._lock=threading.RLock()
    instance._connection=db
    return instance.set_workspace_default(conversation_kind=kind,enabled=enabled,user_id="a")

def candidate(db,kind,enabled,observe=0,send=True):
    if kind not in {"direct","group","channel","unknown","telegram_bot"} or type(enabled) is not bool:
        raise ValueError("invalid input")
    def q(name,*args):
        return db.execute((SQL/(name+".sql")).read_text(),args)
    with db:
        db.execute("BEGIN IMMEDIATE")
        stored=q("owner_send_preference_value","a").fetchone()
        if not send or stored[0]!="1": raise ValueError("send")
        rev=q("workspace_exclusion_effect_revision","a").fetchone()
        if (int(rev[0]) if rev else 0)!=observe: raise ValueError("stale")
        expected={"direct":True,"group":False,"channel":False,"unknown":False,"telegram_bot":False}
        expected.update({r[0]:bool(r[1]) for r in q("workspace_policy_defaults_read","a")})
        expected[kind]=enabled
        q("workspace_default_upsert","a",kind,int(enabled),10)
        q("workspace_default_retire","a","a",kind,int(enabled))
        if kind=="telegram_bot" and not enabled:
            q("workspace_default_retire_bot","a")
        q("workspace_default_bump","a",10)
        assert tuple(q("workspace_default_effect_selected","a",kind).fetchone())==(int(enabled),10)
        assert q("workspace_default_effect_denied_remaining","a","a",kind,int(enabled)).fetchone() is None
        if kind=="telegram_bot" and not enabled:
            assert q("workspace_default_effect_bot_remaining","a").fetchone() is None
        defaults={"direct":True,"group":False,"channel":False,"unknown":False,"telegram_bot":False}
        defaults.update({r[0]:bool(r[1]) for r in q("workspace_policy_defaults_read","a")})
        assert defaults==expected
        final=q("workspace_exclusion_effect_revision","a").fetchone()
        assert tuple(final)==(str(observe+1),10)
        return {"defaults":defaults,"revision":int(final[0])}

@pytest.mark.parametrize("kind,enabled",[("direct",False),("direct",True),("group",True),("telegram_bot",False),("bad",True),("direct",1)])
def test_existing_policy_matches_fixed_sql(kind,enabled):
    a,b=fixture(),fixture()
    try: answer=legacy(a,kind,enabled)
    except ValueError:
        with pytest.raises(ValueError): candidate(b,kind,enabled)
    else: assert candidate(b,kind,enabled)==answer
    assert snapshot(a)==snapshot(b)

def test_enable_does_not_reactivate_old_event():
    a,b=fixture(),fixture()
    assert legacy(a,"direct",False)==candidate(b,"direct",False)
    assert legacy(a,"direct",True)==candidate(b,"direct",True,observe=1)
    assert snapshot(a)==snapshot(b)

def test_stale_disabled_and_ignored_retirement_refuse():
    db=fixture()
    before=snapshot(db)
    with pytest.raises(ValueError,match="stale"): candidate(db,"direct",False,observe=9)
    with pytest.raises(ValueError,match="send"): candidate(db,"direct",False,send=False)
    db.execute("CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END")
    with pytest.raises(AssertionError): candidate(db,"direct",False)
    assert snapshot(db)==before


def test_revision_trigger_cannot_change_unrelated_default():
    db=fixture()
    before=snapshot(db)
    db.execute("""CREATE TRIGGER sabotage AFTER INSERT ON user_preferences
        WHEN NEW.key='workspace_policy_revision'
        BEGIN INSERT INTO workspace_policy_defaults VALUES('a','group',1,10); END""")
    with pytest.raises(AssertionError):
        candidate(db,"direct",False)
    assert snapshot(db)==before
