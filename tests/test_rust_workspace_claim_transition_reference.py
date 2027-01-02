"""Actual Python claim transitions versus native fixed owner-scoped SQLite effects.
No live database or token use. Rust tests check validation and atomic readback.
"""
import ast
import hashlib
import hmac
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/workspace_claim_transition.sql"
TOKEN = "ucl_fixture"
DIGEST = hashlib.sha256(TOKEN.encode()).hexdigest()

def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    for owner in ("fixture-owner", "fixture-other"):
        db.execute("INSERT INTO workspace_claims VALUES(?,7,'worker',?,'claimed',50,2,1,1,NULL,NULL)",
                   (owner, DIGEST))
    db.commit()
    return db

def actual_legacy(db, owner, action, now, worker="worker", token=TOKEN, **kwargs):
    cls = next(node for node in ast.parse((ROOT / "src/universal_userio/store.py").read_text()).body
               if isinstance(node, ast.ClassDef) and node.name == "SQLiteUserIOStore")
    names = {"_workspace_worker", "_workspace_lease_seconds", "_workspace_token_hash",
             "_workspace_claim_transition", "_verify_workspace_claim_log", "workspace_claim_log"}
    funcs = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in names]
    assert len(funcs) == len(names)
    scope = {"hashlib": hashlib, "hmac": hmac, "time": SimpleNamespace(time=lambda: now)}
    exec(compile(ast.Module(body=funcs, type_ignores=[]), "<actual legacy>", "exec"), scope)
    store = SimpleNamespace(_user=lambda value: value, _lock=RLock(), _connection=db)
    for name in names:
        fn = scope[name]
        if isinstance(fn, staticmethod):
            setattr(store, name, fn.__func__)
        else:
            setattr(store, name, lambda *a, name=name, **kw: scope[name](store, *a, **kw))
    return store._workspace_claim_transition(event_seq=7, worker_id=worker, lease_token=token,
                                              action=action, user_id=owner, **kwargs)

def contents(db):
    return [[tuple(r) for r in db.execute(q)] for q in (
        "SELECT * FROM workspace_claims ORDER BY user_id,event_seq",
        "SELECT * FROM workspace_claim_log ORDER BY id")]

@pytest.mark.parametrize("action,kwargs",[
    ("renewed", {"lease_seconds": 30}),
    ("completed", {"detail": " fixture finished "}),
    ("failed", {"detail": " fixture failed "}),
])
def test_native_fixed_transaction_matches_actual_legacy(action, kwargs):
    legacy, native = fixture(), fixture()
    try:
        receipt = actual_legacy(legacy, "fixture-owner", action, 10.0, **kwargs)
        with native:
            old=native.execute("SELECT * FROM workspace_claims WHERE user_id='fixture-owner' AND event_seq=7").fetchone()
            observed=tuple(old[k] for k in ("worker_id","lease_token_hash","status","lease_expires_at","attempts","claimed_at","updated_at","completed_at","last_error"))
            sql=(SQL / "workspace_claim_transition_update.sql").read_text()
            args=(receipt["status"], receipt["lease_expires_at"], 10.0, receipt["completed_at"],
                 receipt["detail"] if action == "failed" else None, "fixture-owner", 7)
            assert native.execute(sql,args+(observed[0],"wrong hash",*observed[2:])).rowcount==0
            assert native.execute(sql,args+(*observed[:3],observed[3]+1,*observed[4:])).rowcount==0
            row = native.execute(sql,args+observed)
            assert row.rowcount == 1
            row = native.execute((SQL / "workspace_claim_transition_log.sql").read_text(),
                ("fixture-owner", 7, "worker", action, 10.0, receipt["detail"]))
            assert row.rowcount == 1
        assert contents(native) == contents(legacy)
        assert contents(native)[0][0][4] == "claimed"  # foreign account first
    finally:
        native.close()
        legacy.close()

def test_actual_legacy_refusals_do_not_mutate():
    db = fixture()
    before = contents(db)
    try:
        for owner, now, worker, token, error in [
            ("fixture-owner", 10.0, "other", TOKEN, PermissionError),
            ("fixture-owner", 10.0, "worker", "ucl_wrong", PermissionError),
            ("fixture-owner", 50.0, "worker", TOKEN, ValueError),
            ("absent", 10.0, "worker", TOKEN, KeyError),
        ]:
            with pytest.raises(error):
                actual_legacy(db, owner, "completed", now, worker, token)
            assert contents(db) == before
    finally:
        db.close()
