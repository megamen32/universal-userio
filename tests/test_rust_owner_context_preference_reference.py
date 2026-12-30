"""Execute existing owner context GET and store projection on fictional rows.

The candidate seam has no initializer or live route and cannot inspect env;
the reference receives a fictional environment snapshot.
"""
import ast
import json
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def reference(cases):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"user_preference", "context_settings"}]
    constants = [
        node for node in tree.body if isinstance(node, ast.Assign)
        and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name)
        and node.targets[0].id.startswith(("CONTEXT_", "SUMMARY_"))
    ]
    assert len(functions) == 2 and len(constants) == 14
    scope = {"json": json}
    exec(compile(ast.Module(body=[*constants, *functions], type_ignores=[]),
                 "<existing store context projection>", "exec"), scope)

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    helper, = [node for node in tree.body if isinstance(node, ast.FunctionDef)
               and node.name == "_context_preferences"]
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/context'"]
    wrapper = ast.parse("def admitted_get(self, service, user_id):\n    pass\n").body[0]
    wrapper.body = branch.body
    scope["UserIOService"] = object
    exec(compile(ast.fix_missing_locations(ast.Module(body=[helper, wrapper], type_ignores=[])),
                 "<existing admitted context preference GET>", "exec"), scope)

    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    output = []
    try:
        db.executescript((FIXTURES / "owner_context_preference.sql").read_text())
        store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda owner: owner)
        store.user_preference = lambda *a, **kw: scope["user_preference"](store, *a, **kw)
        store.context_settings = lambda **kw: scope["context_settings"](store, **kw)
        for case in cases:
            env = {}
            if case["text_model"] is not None:
                env["USERIO_AI_MODEL"] = case["text_model"]
            if case["image_model"] is not None:
                env["USERIO_AI_IMAGE_MODEL"] = case["image_model"]
            scope["os"] = SimpleNamespace(environ=env)
            replies = []
            scope["admitted_get"](
                SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                SimpleNamespace(_store=store), case["owner"],
            )
            assert len(replies) == 1 and replies[0][0] == 200
            output.append(replies[0][1])
    finally:
        db.close()
    return output


def test_owner_context_preference_python_reference():
    cases = json.loads((FIXTURES / "owner_context_preference.json").read_text())
    assert reference(cases) == [case["python_body"] for case in cases]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "owner_context_preference.json"
        cases = json.loads(path.read_text())
        for case, body in zip(cases, reference(cases)):
            case["python_body"] = body
        path.write_text(json.dumps(cases, indent=2, ensure_ascii=False) + "\n")
    else:
        test_owner_context_preference_python_reference()
        print("Context preference reference PASS")
