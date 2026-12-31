"""Existing triage settings transaction contract, synthetic SQLite only."""
import ast
import pathlib
import sqlite3
import threading
from types import SimpleNamespace
import pytest

ROOT=pathlib.Path(__file__).resolve().parents[1]
SQL=ROOT/"rust/userio-read-store/src"
FIX=ROOT/"rust/userio-read-store/fixtures/workspace_triage_setting_effect.sql"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIX.read_text())
    return db

def snapshot(db):
    return [tuple(r) for r in db.execute("SELECT * FROM workspace_triage_settings ORDER BY user_id")]

def legacy(db,patch):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    methods=[x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name in
             ("set_workspace_triage_settings","workspace_triage_settings")]
    obj=ast.ClassDef(name="Legacy", bases=[],keywords=[],body=methods,decorator_list=[])
    ns={"time":SimpleNamespace(time=lambda:10.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[obj],type_ignores=[])),"legacy","exec"),ns)
    instance=ns["Legacy"]()
    instance._user=lambda owner:owner
    instance._lock=threading.RLock()
    instance._connection=db
    return instance.set_workspace_triage_settings(user_id="a",**patch)

def observe(db):
    r=db.execute((SQL/"workspace_triage_settings_read.sql").read_text(),("a",)).fetchone()
    if r is None: return None
    d=dict(r)
    d["enabled"]=bool(d["enabled"])
    d["policy_version"]="workspace-triage-v1:r"+str(d["revision"])
    return d

def candidate(db,patch,observed=None,send=True):
    keys=("enabled","threshold","min_confidence")
    values={k:v for k,v in patch.items() if k in keys and v is not None}
    if not values: raise ValueError("settings")
    if "enabled" in values and type(values["enabled"]) is not bool: raise ValueError("enabled")
    for k in keys[1:]:
        if k in values and (type(values[k]) not in (int,float) or not 0<=values[k]<=1): raise ValueError(k)
    with db:
        db.execute("BEGIN IMMEDIATE")
        stored=db.execute((SQL/"owner_send_preference_value.sql").read_text(),("a",)).fetchone()
        if not send or stored[0]!="1": raise ValueError("send")
        if observe(db)!=observed: raise ValueError("stale")
        old=observed or {"enabled":True,"threshold":0.75,"min_confidence":0.65,"revision":1}
        new={k:values.get(k,old[k]) for k in keys}
        new["revision"]=old["revision"]+1
        new["updated_at"]=10
        new["policy_version"]="workspace-triage-v1:r"+str(new["revision"])
        db.execute((SQL/"workspace_triage_setting_proposal.sql").read_text(),
            ("a",int(new["enabled"]),new["threshold"],new["min_confidence"],new["revision"],10))
        actual=db.execute((SQL/"workspace_triage_setting_effect_exact.sql").read_text(),("a",)).fetchone()
        assert tuple(actual)==("a",int(new["enabled"]),new["threshold"],new["min_confidence"],new["revision"],10)
        assert observe(db)==new
        return new

@pytest.mark.parametrize("patch",[{"enabled":False},{"threshold":0},{"min_confidence":1},{"enabled":True,"threshold":0.45,"min_confidence":0.7},{"enabled":None},{"enabled":1},{"threshold":True},{"min_confidence":2}])
def test_existing_settings_graph(patch):
    a,b=fixture(),fixture()
    try: answer=legacy(a,patch)
    except ValueError:
        with pytest.raises(ValueError): candidate(b,patch)
    else: assert candidate(b,patch)==answer
    assert snapshot(a)==snapshot(b)

def test_partial_patch_preserves_and_equal_bumps():
    a,b=fixture(),fixture()
    for patch in ({"enabled":False,"threshold":0.4},{"min_confidence":0.1},{"enabled":False}):
        assert legacy(a,patch)==candidate(b,patch,observed=observe(b))
    assert snapshot(a)==snapshot(b)

def test_stale_disabled_and_trigger_refusal():
    db=fixture()
    before=snapshot(db)
    with pytest.raises(ValueError,match="stale"): candidate(db,{"enabled":False},observed={"revision":1})
    with pytest.raises(ValueError,match="send"): candidate(db,{"enabled":False},send=False)
    db.execute("CREATE TRIGGER sabotage AFTER INSERT ON workspace_triage_settings WHEN NEW.user_id='a' BEGIN UPDATE workspace_triage_settings SET threshold=0.1 WHERE user_id='a'; END")
    with pytest.raises(AssertionError): candidate(db,{"enabled":False})
    assert snapshot(db)==before
