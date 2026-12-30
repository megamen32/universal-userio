"""Actual Python owner analysis-policy GET after admission, fictional SQLite.

No principal creation, listener, policy mutation, AI or provider effects.
"""
import ast
import json
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace
from urllib.parse import parse_qsl, unquote, urlparse

from test_rust_workspace_chat_policy_reference import legacy_fixture_type

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def existing_route():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    wanted = ast.parse(
        "path.startswith('/v1/conversations/') and path.endswith('/analysis-policy')",
        mode="eval",
    ).body
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.dump(node.test) == ast.dump(wanted)]
    wrapper = ast.parse("def admitted_get(self, service, user_id, path):\n    pass\n").body[0]
    wrapper.body = branch.body
    scope = {"unquote": unquote}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<existing admitted analysis policy GET>", "exec"), scope)
    return scope["admitted_get"]


def reference(case):
    store = legacy_fixture_type()()
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "workspace_chat_policy.sql").read_text())
        db.executescript((FIXTURES / "owner_analysis_policy_rows.sql").read_text())
        db.execute("INSERT INTO user_preferences VALUES (?,?,?,?)",
                   ("fixture-owner", "capability:read", "1" if case["read"] else "0", 0))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        path = urlparse(case["raw"]).path
        replies = []
        existing_route()(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                         SimpleNamespace(_store=store), "fixture-owner", path)
        assert len(replies) == 1
        decoded = unquote(path.removeprefix("/v1/conversations/")
                          .removesuffix("/analysis-policy").strip("/"))
        return {
            "path": path,
            "decoded": decoded,
            "pairs": [list(pair) for pair in parse_qsl(urlparse(case["raw"]).query, keep_blank_values=True)],
            "python_response": {"status": replies[0][0], "body": replies[0][1]},
        }
    finally:
        db.close()


def test_owner_analysis_policy_exact_python_reference():
    cases = json.loads((FIXTURES / "owner_analysis_policy_route.json").read_text())
    for case in cases:
        assert reference(case) == {key: case[key] for key in
            ("path", "decoded", "pairs", "python_response")}, case["name"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "owner_analysis_policy_route.json"
        cases = json.loads(path.read_text())
        for case in cases:
            case.update(reference(case))
        path.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_owner_analysis_policy_exact_python_reference()
        print("Owner analysis policy reference PASS")
