"""Reference the existing send status GET after principal admission only.

All rows are fictional and in-memory. No permission is granted; no send
operation is constructed or invoked.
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


def test_owner_send_preference_python_reference():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"user_preference", "capability_enabled", "send_enabled"}]
    constants = [node for node in cls.body if isinstance(node, ast.Assign)
                 and len(node.targets) == 1
                 and isinstance(node.targets[0], ast.Name)
                 and node.targets[0].id == "USER_CAPABILITIES"]
    assert len(functions) == 3 and len(constants) == 1
    scope = {}
    exec(compile(ast.Module(body=constants + functions, type_ignores=[]),
                 "<existing store send status>", "exec"), scope)

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/send'"]
    wrapper = ast.parse("def admitted_get(self, service, user_id, query):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<existing admitted send preference GET>", "exec"), scope)

    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "owner_send_preference.sql").read_text())
        store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda owner: owner,
                                USER_CAPABILITIES=scope["USER_CAPABILITIES"])
        store.user_preference = lambda *a, **kw: scope["user_preference"](store, *a, **kw)
        store.capability_enabled = lambda *a, **kw: scope["capability_enabled"](store, *a, **kw)
        store.send_enabled = lambda **kw: scope["send_enabled"](store, **kw)
        original = [tuple(row) for row in db.execute("SELECT * FROM user_preferences")]
        for case in json.loads((FIXTURES / "owner_send_preference.json").read_text()):
            replies = []
            scope["admitted_get"](
                SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                SimpleNamespace(_store=store), case["owner"], parse_qs(case["query"]),
            )
            assert replies == [(200, {"send_enabled": case["send_enabled"]})], case
        assert [tuple(row) for row in db.execute("SELECT * FROM user_preferences")] == original
    finally:
        db.close()


if __name__ == "__main__":
    test_owner_send_preference_python_reference()
    print("Send preference reference PASS")
