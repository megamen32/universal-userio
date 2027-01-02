"""Actual primary legacy MCP evaluate branch, with synthetic existing policy store."""
import ast,sqlite3,threading,runpy
from pathlib import Path
from test_rust_workspace_chat_policy_reference import legacy_fixture_type,reference,FIXTURE
ROOT=Path(__file__).resolve().parents[1]
P=ROOT/"rust/userio-read-store/src"

def legacy_dispatch(db,args,read=True):
    store=legacy_fixture_type()()
    store._connection=db
    store._lock=threading.RLock()
    tree=ast.parse((ROOT/"src/universal_userio/mcp_surface.py").read_text())
    required=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="_required")
    branch=next(n for n in ast.walk(tree) if isinstance(n,ast.If) and isinstance(n.test,ast.Compare) and
                isinstance(n.test.left,ast.Name) and n.test.left.id=="name" and
                any(isinstance(v,ast.Constant) and v.value=="userio.workspace.policy.evaluate" for v in n.test.comparators))
    helper=ast.parse("class Call:\n def route(self,arguments,user_id):\n  pass").body[0]
    helper.body[0].body=branch.body
    helper.body.append(required)
    ns={"Any":object}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[helper],type_ignores=[])),"<actual legacy policy.evaluate>","exec"),ns)
    call=ns["Call"]();call._store=store
    if not read:return {"ok":False,"error":"read_capability_disabled"}
    try:return call.route(args,"fixture-owner")
    except (ValueError,TypeError,KeyError) as error:
        formatter=runpy.run_path(str(ROOT/"src/universal_userio/error_formatting.py"))["format_tool_error"]
        return {"ok":False,"error":formatter(error,args)}

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIXTURE.with_suffix(".sql").read_text())
    db.executemany("INSERT INTO conversations VALUES (?,?,?,?,?,?,?,?)",[
      ("fixture-owner","fixture-chat","telegram","account","peer","Toy","direct",12),
      ("foreign-owner","fixture-chat","telegram","account","other-peer","Other","direct",99),
      ("foreign-owner","foreign-only","telegram","account","other-peer","Other","direct",99)])
    db.execute("INSERT INTO phone_conversation_aliases VALUES ('fixture-owner','old','fixture-chat')")
    db.execute("INSERT INTO workspace_chat_rules VALUES ('foreign-owner','fixture-chat','ignore','foreign')")
    db.commit()
    return db

def test_actual_legacy_mcp_trim_alias_owner_and_success_wrapper():
    db=fixture()
    body=legacy_dispatch(db,{"conversation_id":"  old\x1c "})
    assert body["ok"] is True
    assert body["chat"]["conversation_id"]=="fixture-chat"
    assert body["chat"]["chat_name"]=="Toy"
    assert body["chat"]["allowed"] is True
    assert legacy_dispatch(db,{"conversation_id":"fixture-chat"})==body

def test_actual_legacy_mcp_missing_required_foreign_and_read_refusal():
    db=fixture()
    for args in ({},{"conversation_id":"  "},{"conversation_id":None}):
        assert legacy_dispatch(db,args)=={"ok":False,"error":"field conversation_id: expected a required value"}
    assert legacy_dispatch(db,{"conversation_id":"foreign-only"})=={"ok":False,"error":"conversation not found"}
    assert legacy_dispatch(db,{"conversation_id":"fixture-chat"},False)=={"ok":False,"error":"read_capability_disabled"}

def test_native_consumer_reuses_actual_verified_query_no_new_sql_or_owner():
    source=(P/"workspace_policy_evaluate_mcp.rs").read_text()
    assert "workspace_policy_for_conversation_id(owner, conversation_id, read)" in source
    assert "require_verified_read(read)" in source
    assert "AdmittedOwner::from_admission" not in source
    assert "SELECT " not in source and "INSERT " not in source and "UPDATE " not in source
    assert 'json!({"ok":true,"chat":chat})' in "".join(source.split())

def test_primary_raw_dispatch_reaches_exact_policy_evaluation_and_terminal_gate():
    surface=(ROOT/"src/universal_userio/mcp_surface.py").read_text()
    assert '"userio.workspace.policy.evaluate": "read"' in surface
    source=(P/"primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.policy.evaluate")' in source
    assert 'Self::WorkspacePolicyEvaluate => "userio.workspace.policy.evaluate"' in source
    assert "owner_workspace_policy_evaluate_mcp_in_snapshot(" in (P/"primary_mcp_read_body.rs").read_text()
    post=source.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::WorkspacePolicyEvaluate" in post and 'contains_key("conversation_id")' in post
