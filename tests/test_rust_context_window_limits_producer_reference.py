"""Actual owner context preference query and legacy four-limit projection."""
import ast,sqlite3,json
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"
KEYS=("message_count","max_message_count","token_budget","max_token_budget")

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
      INSERT INTO user_preferences VALUES
      ('a','context_message_count','٢٥',0),('a','context_token_budget','8_500',0),
      ('a','context_max_message_count','1',0),('a','context_max_token_budget','2',0),
      ('a','summary_token_budget','200',0),('a','fixture_other','ignored',0),
      ('b','context_message_count','-1',0),('b','context_token_budget','bad',0),
      ('b','context_max_message_count','2000',0),('b','context_max_token_budget','0',0);""")
    return db

def functions():
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="SQLiteUserIOStore")
    functions=[n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name in {"context_settings","user_preference"}]
    constants=[n for n in tree.body if isinstance(n,ast.Assign) and len(n.targets)==1 and isinstance(n.targets[0],ast.Name) and n.targets[0].id.startswith(("CONTEXT_","SUMMARY_"))]
    ns={"json":json}
    exec(compile(ast.Module(body=[*constants,*functions],type_ignores=[]),"<actual legacy context_settings>","exec"),ns)
    return ns

def legacy(db,owner):
    ns=functions()
    store=SimpleNamespace(_connection=db,_lock=RLock(),_user=lambda x:x)
    store.user_preference=lambda *a,**kw:ns["user_preference"](store,*a,**kw)
    result=ns["context_settings"](store,user_id=owner)
    return {k:result[k] for k in KEYS}

def native_query_projection(db,owner):
    selected=db.execute((P/"context_window_limits_read.sql").read_text(),(owner,)).fetchall()
    assert all(r["key"] in {"context_"+key for key in KEYS} for r in selected)
    raw={r["key"]:r["value"] for r in selected}
    ns=functions()
    store=SimpleNamespace(_user=lambda x:x,user_preference=lambda key,**kwargs:raw.get(key,kwargs["default"]))
    result=ns["context_settings"](store,user_id=owner)
    return {k:result[k] for k in KEYS}

def test_fixed_owner_query_default_and_clamped_maximum_floor_match_actual_legacy():
    db=fixture()
    assert native_query_projection(db,"a")==legacy(db,"a")=={"message_count":20,"max_message_count":20,"token_budget":8000,"max_token_budget":8000}
    assert native_query_projection(db,"b")==legacy(db,"b")=={"message_count":0,"max_message_count":1000,"token_budget":1000,"max_token_budget":1000}
    assert native_query_projection(db,"missing")==legacy(db,"missing")=={"message_count":3,"max_message_count":150,"token_budget":1000,"max_token_budget":48000}
    db.execute("UPDATE user_preferences SET value='0' WHERE user_id='b' AND key='context_token_budget'")
    assert native_query_projection(db,"b")["max_token_budget"]==64

def test_same_existing_clamp_reused_and_no_body_query_added():
    preferences=(P/"owner_context_preference.rs").read_text()
    producer=(P/"bounded_context_descriptor_producer.rs").read_text()
    assert preferences.count("clamped_integer(field(\"context_message_count\")")==1
    assert "project_context_window_limits(raw)" in preferences
    assert "read_owner_context_window_limits(&snapshot, owner)" in producer
    assert "require_verified_read(read)" in producer
    assert "SELECT body" not in producer
