"""Compare actual fixed Rust write SQL with the existing admitted POST.

Synthetic in-memory databases only; native tests exercise transaction/readback.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/owner_reading_preference_write.sql"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_reading_preference.sql"


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy_post(db, owner, payload, now):
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    store_class = next(node for node in store_tree.body
                       if isinstance(node, ast.ClassDef) and node.name == "SQLiteUserIOStore")
    setter = next(node for node in store_class.body if isinstance(node, ast.FunctionDef)
                  and node.name == "set_user_preference")
    scope = {"time": SimpleNamespace(time=lambda: now)}
    exec(compile(ast.Module(body=[setter], type_ignores=[]), "<legacy store>", "exec"), scope)
    store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    store.set_user_preference = lambda *a, **k: scope[setter.name](store, *a, **k)

    api_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    post, = [node for node in ast.walk(api_tree)
             if isinstance(node, ast.FunctionDef) and node.name == "do_POST"]
    branch, = [node for node in ast.walk(post) if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/reading'"]
    wrapper = ast.parse("def admitted_post(self, service, user_id):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<legacy admitted POST>", "exec"), scope)
    replies = []
    scope["admitted_post"](SimpleNamespace(_json=lambda: payload,
                           _reply=lambda code, body: replies.append((code, body))),
                           SimpleNamespace(_store=store), owner)
    return replies


def rows(db):
    return db.execute(
        "SELECT user_id,key,value,updated_at FROM user_preferences ORDER BY user_id,key"
    ).fetchall()


def test_write_sql_matches_actual_legacy_post_owner_scoped():
    legacy, native = fixture(), fixture()
    try:
        # Fixed native SQL has no argument for a generic preference name.
        sql = SQL.read_text()
        for owner, enabled, now in [
            ("fixture-a", True, 12.0),
            ("fixture-a", False, 13.0),
            ("fixture-c", False, 14.0),
            ("fixture-x", True, 15.0),
        ]:
            assert actual_legacy_post(legacy, owner, {"auto_read": enabled}, now) == [
                (200, {"auto_read": enabled})]
            with native:
                assert native.execute(sql, (owner, "true" if enabled else "false", now)).rowcount == 1
            assert rows(native) == rows(legacy)
        assert ("fixture-b", "auto_read", "true", 0.0) in rows(native)
        assert ("fixture-c", "unrelated", "false", 0.0) in rows(native)
    finally:
        legacy.close()
        native.close()


@pytest.mark.parametrize("payload", [{}, {"auto_read": "false"}, {"auto_read": 0}])
def test_legacy_post_rejects_nonboolean_without_mutating(payload):
    db = fixture()
    try:
        before = rows(db)
        with pytest.raises(ValueError, match="auto_read must be a boolean"):
            actual_legacy_post(db, "fixture-a", payload, 17.0)
        assert rows(db) == before
    finally:
        db.close()
