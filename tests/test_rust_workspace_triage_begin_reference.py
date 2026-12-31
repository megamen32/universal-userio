"""Actual legacy begin/reuse and the native fixed triage mutations on fictional SQLite.
The native Rust acceptance tests additionally check full projection and rollback.
"""
import ast
import json
from pathlib import Path
import re
import sqlite3
from threading import RLock
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/workspace_triage_begin.sql"

def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db

def actual_legacy(db, owner, event, req, now, retry=False):
    cls = next(node for node in ast.parse((ROOT / "src/universal_userio/store.py").read_text()).body
               if isinstance(node, ast.ClassDef) and node.name == "SQLiteUserIOStore")
    names = {"workspace_event", "_triage_request_id", "_workspace_triage_record", "begin_workspace_triage", "draft"}
    funcs = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in names]
    assert len(funcs) == len(names)
    scope = {
        "re": re, "json": json, "sqlite3": sqlite3, "time": SimpleNamespace(time=lambda: now),
        "ReplyDraft": lambda id, conversation_id, body, status, receipt:
            SimpleNamespace(id=id, conversation_id=conversation_id, body=body, status=status, receipt=receipt),
    }
    exec(compile(ast.Module(body=funcs, type_ignores=[]), "<actual legacy>", "exec"), scope)
    store = SimpleNamespace(_user=lambda value: value, _lock=RLock(), _connection=db)
    for name in names:
        fn = scope[name]
        setattr(store, name, fn.__func__ if isinstance(fn, staticmethod) else
                (lambda *a, name=name, **kw: scope[name](store, *a, **kw)))
    return store.begin_workspace_triage(event_seq=event, request_id=req, user_id=owner, retry_failed=retry)

def contents(db):
    return [tuple(r) for r in db.execute("SELECT * FROM workspace_triage ORDER BY user_id,event_seq")]

def test_native_insert_and_retry_match_legacy():
    legacy, native = fixture(), fixture()
    try:
        # Owner a's in-flight call must not suppress a separate owner.
        for owner, now in [("a",10.),("b",11.)]:
            response, run = actual_legacy(legacy, owner, 1, "r", now)
            assert run and response["attempts"] == 1
            with native:
                assert native.execute((SQL / "workspace_triage_begin_insert.sql").read_text(),
                                      (owner,1,"r",now)).rowcount == 1
        assert contents(native) == contents(legacy)
        response, run = actual_legacy(legacy,"a",1,"r",129.0)
        assert not run and response["attempts"] == 1
        assert contents(native) == contents(legacy)
        response, run = actual_legacy(legacy,"a",1,"r",130.0)
        assert run and response["attempts"] == 2
        with native:
            assert native.execute((SQL / "workspace_triage_begin_retry.sql").read_text(),
                                  (130.0,"a",1,"r")).rowcount == 1
        assert contents(native) == contents(legacy)
    finally:
        native.close()
        legacy.close()

def test_terminal_reuse_request_conflict_and_foreign_draft():
    db = fixture()
    try:
        actual_legacy(db,"a",1,"r",10.0)
        with db:
            db.execute("UPDATE workspace_triage SET status='completed',result_json='{}',draft_ids_json='[\"d\"]' WHERE user_id='a'")
        before = contents(db)
        record, run = actual_legacy(db,"a",1,"r",200.0,True)
        assert not run and record["drafts"] == [{"id":"d","body":"fixture answer","status":"proposed"}]
        for event, req in [(2,"r"),(1,"different")]:
            with pytest.raises(ValueError,match="triage_request_conflict"):
                actual_legacy(db,"a",event,req,200.0)
        with pytest.raises(KeyError):
            actual_legacy(db,"missing",1,"r",200.0)
        assert contents(db) == before
    finally:
        db.close()
