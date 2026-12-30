"""Execute existing owner GET AI preference and store methods on fictional rows.

This runs after the real principal boundary; it is not an auth simulation.
"""
import ast
import json
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from urllib.parse import parse_qs

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def test_owner_ai_preference_python_reference():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"user_preference", "automatic_ai_paused"}]
    assert len(functions) == 2
    scope = {}
    exec(compile(ast.Module(body=functions, type_ignores=[]),
                 "<existing store AI preference>", "exec"), scope)

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/ai'"]
    wrapper = ast.parse("def admitted_get(self, service, user_id, query):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<existing admitted AI preference GET>", "exec"), scope)

    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "owner_ai_preference.sql").read_text())
        store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda owner: owner)
        store.user_preference = lambda *a, **kw: scope["user_preference"](store, *a, **kw)
        store.automatic_ai_paused = lambda **kw: scope["automatic_ai_paused"](store, **kw)
        for case in json.loads((FIXTURES / "owner_ai_preference.json").read_text()):
            replies = []
            scope["admitted_get"](
                SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                SimpleNamespace(_store=store), case["owner"], parse_qs(case["query"]),
            )
            assert replies == [(200, {"paused": case["paused"]})], case
    finally:
        db.close()


if __name__ == "__main__":
    test_owner_ai_preference_python_reference()
    print("AI preference reference PASS")
