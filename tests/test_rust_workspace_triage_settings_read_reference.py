"""Actual owner triage settings SQL and legacy metadata parity on fictional DB."""
import ast,sqlite3,math
from pathlib import Path
from contextlib import nullcontext
ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"
DEFAULT={"enabled":True,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"}

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""CREATE TABLE workspace_triage_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL);
      INSERT INTO workspace_triage_settings VALUES('a',0,0.2,0.9,7,11.25),('b',1,1.0,0.0,99,88.5);""")
    return db

def native_query(db,owner):
    row=db.execute((P/"workspace_triage_settings_read.sql").read_text(),(owner,)).fetchone()
    if row is None:return DEFAULT.copy()
    result=dict(row)
    if type(result["enabled"]) is not int or type(result["revision"]) is not int or result["revision"]<1:return None
    if any(type(result[k]) not in (int,float) or not math.isfinite(result[k]) for k in ("threshold","min_confidence","updated_at")):return None
    if not (0<=result["threshold"]<=1 and 0<=result["min_confidence"]<=1):return None
    result["enabled"]=bool(result["enabled"])
    result["policy_version"]=f"workspace-triage-v1:r{result['revision']}"
    return result

def actual_legacy(db,owner):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="workspace_triage_settings")
    ns={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<actual legacy workspace_triage_settings>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
    return ns["workspace_triage_settings"](Store(),user_id=owner)

def test_actual_legacy_owner_defaults_override_timestamp_and_bounds():
    db=fixture()
    assert native_query(db,"missing")==actual_legacy(db,"missing")==DEFAULT
    assert native_query(db,"a")==actual_legacy(db,"a")=={"enabled":False,"threshold":0.2,"min_confidence":0.9,"revision":7,"updated_at":11.25,"policy_version":"workspace-triage-v1:r7"}
    assert native_query(db,"b")==actual_legacy(db,"b")=={"enabled":True,"threshold":1.0,"min_confidence":0.0,"revision":99,"updated_at":88.5,"policy_version":"workspace-triage-v1:r99"}

def test_malformed_owner_only_row_refused_without_other_owner_leak():
    for field,value in (("threshold",1.01),("min_confidence",-0.1),("threshold","bad"),("revision",0),("revision","bad"),("enabled","bad"),("updated_at",float("inf"))):
        db=fixture()
        db.execute(f"UPDATE workspace_triage_settings SET {field}=? WHERE user_id='a'",(value,))
        assert native_query(db,"a") is None
        assert native_query(db,"b")["revision"]==99
        assert native_query(db,"unknown")==DEFAULT
