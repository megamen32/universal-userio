"""Actual legacy secretary store vs exact Rust SQL, fictional rows only."""
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
import sqlite3
import json

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1] / "rust/userio-read-store"
REFERENCE = json.loads((ROOT / "tests/fixtures/secretary_store_read_reference.json").read_text())
OWNER = "fictional-owner"


def query(name):
    return (ROOT / "src" / name).read_text()


@pytest.fixture
def store():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript((ROOT / "tests/fixtures/secretary_store_read.sql").read_text())
    stub = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user,
                           _secretary_job_record=SQLiteUserIOStore._secretary_job_record)
    yield db, stub
    db.close()


@pytest.mark.parametrize("status,limit", [("accepted", 1), ("accepted", 100), ("completed", 20),
                                           ("running", 20), ("failed", 20)])
def test_exact_list_scope_order_and_optional_projection(store, status, limit):
    db, stub = store
    before = db.total_changes
    expected = SQLiteUserIOStore.conversation_secretary_jobs(stub, status=status, limit=limit, user_id=OWNER)
    rows = db.execute(query("secretary_store_list.sql"), (OWNER, status, limit)).fetchall()
    assert [stub._secretary_job_record(row) for row in rows] == expected == REFERENCE[f"{status}:{limit}"]
    assert all(row["job_id"] != "secretary-" + "d"*32 for row in rows)
    assert db.total_changes == before
    if status == "accepted":
        assert rows[0]["job_id"] == "secretary-" + "b"*32
    if status == "completed":
        assert expected[0]["result"] == "Итог из вымышленных данных"
        assert "error" not in expected[0]


def test_exact_get_same_id_isolated_and_empty_fields_omitted(store):
    db, stub = store
    job_id = "secretary-" + "a"*32
    selected = db.execute(query("secretary_store_get.sql"), (OWNER, job_id)).fetchone()
    expected = SQLiteUserIOStore.conversation_secretary_job(stub, job_id, user_id=OWNER)
    assert stub._secretary_job_record(selected) == expected == REFERENCE["get"]
    assert selected["conversation_id"] == "chat-one"
    assert not ({"session_id", "session_url", "worker_id", "error", "result", "parent_job_id"} & expected.keys())
    foreign = db.execute(query("secretary_store_get.sql"), (OWNER, "secretary-" + "d"*32)).fetchone()
    assert foreign is None
    with pytest.raises(KeyError, match="secretary job not found"):
        SQLiteUserIOStore.conversation_secretary_job(stub, "secretary-" + "d"*32, user_id=OWNER)


@pytest.mark.parametrize("status,limit", [("unknown", 20), ("accepted", 0), ("accepted", 101), ("accepted", True)])
def test_legacy_rejects_bad_query(store, status, limit):
    _, stub = store
    with pytest.raises(ValueError):
        SQLiteUserIOStore.conversation_secretary_jobs(stub, status=status, limit=limit, user_id=OWNER)


def test_configured_service_secretary_job_actual_read_caller():
    source=(ROOT / "src/read_configured_metadata.rs").read_text()
    target=(ROOT / "src/read_configured_metadata_target.rs").read_text()
    completion=(ROOT / "src/read_configured_metadata_completion.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    assert '"/v1/workspace/secretary/deep-jobs/"' in target
    gate=target.split("fn supported",1)[1].split("fn is_source_upload_status_path",1)[0]
    assert "ConfiguredMetadataTarget::SecretaryJob" in gate
    branch=completion.split("if bound.target == ConfiguredMetadataTarget::SecretaryJob",1)[1]
    assert branch.index("!capabilities.read") < branch.index("store.secretary_job(")
    assert "bound.parsed" in branch
    assert "configured_receipt(&bound.inner)" in completion
    assert 'inner_facts.role() != "owner"' in completion
    assert "std::ptr::eq(self, bound.runtime)" in completion


def test_legacy_secretary_job_detail_actual_service_gate_and_path_query():
    import ast
    from urllib.parse import parse_qs, unquote, urlparse
    tree=ast.parse((ROOT.parents[1] / "src/universal_userio/http_api.py").read_text())
    handler,=[node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef) and node.name=="do_GET"]
    condition=ast.parse('path.startswith("/v1/workspace/secretary/deep-jobs/")',mode="eval").body
    branch,=[node for node in handler.body if isinstance(node,ast.If) and ast.dump(node.test)==ast.dump(condition)]
    wrapper=ast.parse("def admitted(self, service, principal, user_id, path, query):\n    pass\n").body[0]
    wrapper.body=branch.body
    scope={"unquote":unquote}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])),"<legacy admitted secretary job detail>","exec"),scope)
    fixture=store.__wrapped__()
    db,stub=next(fixture)
    try:
        stub.conversation_secretary_job=lambda job_id,*,user_id: SQLiteUserIOStore.conversation_secretary_job(stub,job_id,user_id=user_id)
        base="/v1/workspace/secretary/deep-jobs/"
        own=base+"secretary-"+"a"*32
        foreign=base+"secretary-"+"d"*32
        def request(target,service_account=True,read=True):
            stub.capability_enabled=lambda name,*,user_id: read
            replies=[]
            parsed=urlparse(target)
            scope["admitted"](SimpleNamespace(_reply=lambda status,body:replies.append((status,body))),SimpleNamespace(_store=stub),SimpleNamespace(service_account=service_account),OWNER,parsed.path,parse_qs(parsed.query))
            assert len(replies)==1
            return replies[0]
        assert request(own,False)==(403,{"error":"service account required"})
        assert request(foreign+"?owner=foreign",read=False)==(403,{"error":"read_capability_disabled"})
        for target in (own,own+"?unused=",base+"%73ecretary-"+"a"*32):
            assert request(target)==(200,{"job":REFERENCE["get"]})
        assert request(foreign)==(404,{"error":"secretary job not found"})
        assert request(own+"?owner=foreign")== (400,{"error":"invalid secretary job query"})
        assert request(base+"%2573ecretary-"+"a"*32)==(400,{"error":"invalid secretary job id"})
    finally:
        fixture.close()


def test_configured_service_secretary_list_actual_read_caller():
    source=(ROOT / "src/read_configured_metadata.rs").read_text()
    target=(ROOT / "src/read_configured_metadata_target.rs").read_text()
    completion=(ROOT / "src/read_configured_metadata_completion.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    assert '"/v1/workspace/secretary/deep-jobs" => Some(Self::SecretaryJobs)' in target
    gate=target.split("fn supported",1)[1].split("fn is_source_upload_status_path",1)[0]
    assert "ConfiguredMetadataTarget::SecretaryJobs" in gate
    branch=completion.split("if bound.target == ConfiguredMetadataTarget::SecretaryJobs",1)[1]
    assert branch.index("!capabilities.read") < branch.index("store.secretary_jobs(")
    assert "bound.parsed" in branch and "configured_receipt(&bound.inner)" in completion


def test_legacy_secretary_list_service_gate_query_and_error_precedence():
    import ast
    from urllib.parse import parse_qs
    tree=ast.parse((ROOT.parents[1] / "src/universal_userio/http_api.py").read_text())
    handler,=[node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef) and node.name=="do_GET"]
    condition=ast.parse('path == "/v1/workspace/secretary/deep-jobs"',mode="eval").body
    branch,=[node for node in handler.body if isinstance(node,ast.If) and ast.dump(node.test)==ast.dump(condition)]
    wrapper=ast.parse("def admitted(self, service, principal, user_id, query):\n    pass\n").body[0]
    wrapper.body=branch.body
    scope={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])),"<legacy admitted secretary job list>","exec"),scope)
    fixture=store.__wrapped__()
    db,stub=next(fixture)
    try:
        stub.conversation_secretary_jobs=lambda *,status,limit,user_id: SQLiteUserIOStore.conversation_secretary_jobs(stub,status=status,limit=limit,user_id=user_id)
        def request(query,service_account=True,read=True):
            stub.capability_enabled=lambda name,*,user_id:read
            replies=[]
            scope["admitted"](SimpleNamespace(_reply=lambda status,body:replies.append((status,body))),SimpleNamespace(_store=stub),SimpleNamespace(service_account=service_account),OWNER,parse_qs(query))
            assert len(replies)==1
            return replies[0]
        assert request("",False)==(403,{"error":"service account required"})
        assert request("owner=foreign",read=False)==(403,{"error":"read_capability_disabled"})
        for query,key in [("","accepted:100"),("status=accepted&limit=1","accepted:1"),("status=accepted&status=&limit=%2B01&owner=","accepted:1"),("status=completed&limit=2_0","completed:20"),("status=running","running:20"),("status=failed","failed:20")]:
            assert request(query)==(200,{"jobs":REFERENCE[key]})
        for query,error in [("owner=foreign","invalid secretary job query"),("limit=1&limit=2","invalid secretary job query"),("status=bad&limit=101","unsupported secretary job status"),("status=bad&limit=oops","invalid literal for int() with base 10: 'oops'"),("limit=-1","secretary job limit must be between 1 and 100")]:
            assert request(query)==(400,{"error":error})
    finally:
        fixture.close()
