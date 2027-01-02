"""Execute the actual native scoped defaults SQL against fictional SQLite."""
import ast,sqlite3
from pathlib import Path
from contextlib import nullcontext
ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"
DEFAULTS={"direct":True,"group":False,"channel":False,"unknown":False,"telegram_bot":False}

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind)); CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,PRIMARY KEY(user_id,key));
      INSERT INTO workspace_policy_defaults VALUES('a','direct',0),('a','group',1),('b','direct',1),('b','channel',1);
      INSERT INTO user_preferences VALUES('a','workspace_policy_revision','7'),('b','workspace_policy_revision','99');""")
    return db

def native_sql_projection(db,owner):
    rows=db.execute((P/"workspace_policy_defaults_read.sql").read_text(),(owner,)).fetchall()
    result=DEFAULTS.copy()
    for row in rows:
        key,value=row
        if key not in result or type(value) is not int:
            return None
        result[key]=bool(value)
    row=db.execute("SELECT value FROM user_preferences WHERE user_id=?1 AND key=?2",(owner,"workspace_policy_revision")).fetchone()
    raw=row[0] if row else ""
    if not isinstance(raw,str):return None
    try:rev=int(raw or "0")
    except ValueError:return None
    if not 0<=rev<2**63:return None
    return {"defaults":result,"revision":rev}

def actual_legacy(db,owner):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="workspace_policy")
    ns={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<actual legacy workspace_policy>","exec"),ns)
    class Store:
        _connection=db
        _lock=nullcontext()
        def _user(self,u):return u
        def user_preference(self,key,*,user_id,default):
            row=db.execute("SELECT value FROM user_preferences WHERE user_id=? AND key=?",(user_id,key)).fetchone()
            return row[0] if row else default
    return ns["workspace_policy"](Store(),user_id=owner)

def test_defaults_overrides_and_independent_owner_match_actual_legacy():
    db=fixture()
    assert native_sql_projection(db,"a")==actual_legacy(db,"a")=={"defaults":{**DEFAULTS,"direct":False,"group":True},"revision":7}
    assert native_sql_projection(db,"b")==actual_legacy(db,"b")=={"defaults":{**DEFAULTS,"channel":True},"revision":99}
    assert native_sql_projection(db,"missing")==actual_legacy(db,"missing")=={"defaults":DEFAULTS,"revision":0}

def test_known_empty_revision_and_malformed_refusal():
    db=fixture()
    db.execute("UPDATE user_preferences SET value='' WHERE user_id='a'")
    assert native_sql_projection(db,"a")["revision"]==0
    for value in ("not-a-number","-1","9223372036854775808"):
        db.execute("UPDATE user_preferences SET value=? WHERE user_id='a'",(value,))
        assert native_sql_projection(db,"a") is None
        assert native_sql_projection(db,"b")["revision"]==99

def test_unrecognized_or_noninteger_default_refuses_without_foreign_leak():
    db=fixture()
    db.execute("INSERT INTO workspace_policy_defaults VALUES('a','unexpected',1)")
    assert native_sql_projection(db,"a") is None
    assert native_sql_projection(db,"b")["defaults"]=={**DEFAULTS,"channel":True}
    db.execute("DELETE FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='unexpected'")
    db.execute("UPDATE workspace_policy_defaults SET enabled='invalid' WHERE user_id='a'")
    assert native_sql_projection(db,"a") is None

def test_primary_mcp_exact_policy_get_dispatch_through_terminal_gate():
    surface=(ROOT/"src/universal_userio/mcp_surface.py").read_text()
    assert '"userio.workspace.policy.get": "read"' in surface
    assert '{"ok": True, **self._store.workspace_policy(user_id=user_id)}' in surface
    src=(P/"primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.policy.get")' in src
    assert 'Self::WorkspacePolicyGet => "userio.workspace.policy.get"' in src
    assert "owner_workspace_policy_defaults_in_snapshot(" in (P/"primary_mcp_read_body.rs").read_text()
    post=src.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::WorkspacePolicyGet" in post
