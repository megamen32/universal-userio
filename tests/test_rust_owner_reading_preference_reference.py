"""Execute the existing owner GET branch and preference lookup on fictional rows.

This is after the unchanged principal boundary; it is not an auth simulation.
The Rust fixture separately requires an exact verified owner target.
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


def test_owner_reading_preference_python_reference():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    getter = next(node for node in cls.body if isinstance(node, ast.FunctionDef)
                  and node.name == "user_preference")
    scope = {}
    exec(compile(ast.Module(body=[getter], type_ignores=[]),
                 "<existing store preference>", "exec"), scope)

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/reading'"]
    wrapper = ast.parse("def admitted_get(self, service, user_id, query):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<existing admitted reading preference GET>", "exec"), scope)

    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "owner_reading_preference.sql").read_text())
        store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda owner: owner)
        store.user_preference = lambda *a, **kw: scope["user_preference"](store, *a, **kw)
        for case in json.loads((FIXTURES / "owner_reading_preference.json").read_text()):
            replies = []
            scope["admitted_get"](
                SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                SimpleNamespace(_store=store), case["owner"], parse_qs(case["query"]),
            )
            assert replies == [(200, {"auto_read": case["auto_read"]})], case
    finally:
        db.close()


if __name__ == "__main__":
    test_owner_reading_preference_python_reference()
    print("reading preference reference PASS")
