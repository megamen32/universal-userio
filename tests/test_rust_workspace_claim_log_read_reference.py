"""Exact legacy display-only claim read, fictional owner/log rows."""
import ast
import sqlite3
import threading
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript((RUST/"tests/fixtures/workspace_claim_log_read.sql").read_text())
    return db

def legacy(db,owner,event):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    fn=next(x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name=="workspace_claim_log")
    ns={};exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy claim log>","exec"),ns)
    class Toy:
        _connection=db
        _lock=threading.RLock()
        def _user(self,uid):return uid
    return ns["workspace_claim_log"](Toy(),event_seq=event,user_id=owner)

def test_legacy_visible_fields_owner_order_and_refusal():
    db=fixture()
    result=legacy(db,"fixture-owner",7)
    assert result["claim"]["worker_id"]=="toy-worker" and result["claim"]["last_error"] is None
    assert [r["id"] for r in result["log"]]==[1,5]
    assert result["log"][1]["detail"] is None and result["log"][0]["detail"]=="toy detail"
    assert "lease_token_hash" not in result["claim"]
    for owner,event in (("absent",7),("fixture-owner",999)):
        with pytest.raises(KeyError):legacy(db,owner,event)
    for event in (0,-1,True):
        with pytest.raises(ValueError):legacy(db,"fixture-owner",event)

def test_native_exact_fixed_sql_on_fictional_snapshot():
    db=fixture()
    claim=(RUST/"src/workspace_claim_log_claim_read.sql").read_text()
    log=(RUST/"src/workspace_claim_log_attempt_read.sql").read_text()
    for owner,event in (("fixture-owner",7),("fixture-owner",8),("foreign-owner",7)):
        native={"claim":dict(db.execute(claim,(owner,event)).fetchone()),"log":[dict(r) for r in db.execute(log,(owner,event))]}
        assert native==legacy(db,owner,event)
    assert db.execute(claim,("fixture-owner",999)).fetchone() is None

def test_read_boundary_does_not_select_hidden_fields_or_mutate():
    src=(RUST/"src/workspace_claim_log_read.rs").read_text()
    assert "require_verified_read(read)?" in src and "unchecked_transaction()" in src
    assert "owner.user_id()" in src and "ClaimNotFound" in src and "InvalidEvent" in src
    for p in (RUST/"src").glob("workspace_claim_log*read*"):
        if p.suffix==".sql" or p.name=="workspace_claim_log_read.rs":
            text=p.read_text()
            assert all(x not in text for x in ("lease_token_hash","hidden_fixture_value","SELECT *","execute(","execute_batch(","from_admission("))

def test_native_primary_transport_dispatches_exact_existing_claim_log():
    surface=(ROOT/"src/universal_userio/mcp_surface.py").read_text()
    assert '"userio.workspace.claim_log": "read"' in surface
    assert 'event_seq=arguments.get("event_seq"), user_id=user_id' in surface
    src=(RUST/"src/primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.claim_log")' in src
    assert "workspace_claim_log_read_in_snapshot(" in (RUST/"src/primary_mcp_read_body.rs").read_text()
    # The final post-normalizer gate is an independent production branch.
    post=src.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::WorkspaceClaimLog" in post
    assert "PrimaryReadTool::WorkspaceExclusionsList" in post
