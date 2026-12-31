"""Actual admitted legacy AI pause POST and native fixed write SQL.

Synthetic principal labels and DB rows only, not a verifier or a Rust route.
The native Rust test separately exercises transactional readback and rollback.
"""
import ast
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/owner_ai_preference_write.sql"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_ai_preference.sql"


def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy_post(db, owner, payload, now, service_account=False):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"user_preference", "set_user_preference",
                                   "automatic_ai_paused", "set_automatic_ai_paused"}]
    assert len(functions) == 4
    scope = {"time": SimpleNamespace(time=lambda: now)}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<legacy store>", "exec"), scope)
    store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    for node in functions:
        setattr(store,node.name,lambda *a, name=node.name, **k:scope[name](store,*a,**k))

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_POST"]
    branch, = [node for node in ast.walk(handler) if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/ai'"]
    wrapper = ast.parse("def admitted_post(self,service,user_id,principal):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<legacy admitted POST>", "exec"),scope)
    replies = []
    scope["admitted_post"](SimpleNamespace(_json=lambda:payload,
                            _reply=lambda code,body:replies.append((code,body))),
                            SimpleNamespace(_store=store), owner,
                            SimpleNamespace(service_account=service_account))
    return replies


def contents(db):
    return [tuple(row) for row in db.execute(
        "SELECT user_id,key,value,updated_at FROM user_preferences ORDER BY user_id,key"
    )]


def test_fixed_ai_pause_sql_matches_legacy_and_is_owner_scoped():
    legacy,native=fixture(),fixture()
    try:
        update=SQL.read_text()
        for owner,pause,now in [
            ("fixture-a",False,12.0),("fixture-a",True,13.0),
            ("fixture-c",True,14.0),("fixture-x",False,15.0),
        ]:
            assert actual_legacy_post(legacy,owner,{"paused":pause},now) == [(200,{"paused":pause})]
            with native:
                assert native.execute(update,(owner,"1" if pause else "0",now)).rowcount==1
            assert contents(native)==contents(legacy)
        assert ("fixture-b","automatic_ai_paused","0",0.0) in contents(native)
        assert ("fixture-c","auto_read","1",0.0) in contents(native)
    finally:
        legacy.close()
        native.close()


@pytest.mark.parametrize("payload", [{}, {"paused":"false"}, {"paused":0}, {"paused":True,"extra":True}])
def test_legacy_rejects_nonboolean_or_nonexact_shape_before_write(payload):
    db=fixture()
    try:
        before=contents(db)
        with pytest.raises(ValueError,match=r"paused.*boolean"):
            actual_legacy_post(db,"fixture-a",payload,17.0)
        assert contents(db)==before
    finally:
        db.close()


def test_legacy_service_principal_is_refused_before_any_mutation():
    db=fixture()
    try:
        before=contents(db)
        with pytest.raises(PermissionError,match="personal login required"):
            actual_legacy_post(db,"fixture-a",{"paused":False},17.0,service_account=True)
        assert contents(db)==before
    finally:
        db.close()
