"""Actual old list GET branch with synthetic SQLite, no listener or credentials.

This captures complete old public body after the existing owner is admitted.
Owner/session/grant authentication is deliberately not simulated. The staged
native internal adapter's legacy refusal and identity binding are separate
requirements, not claimed parity with legacy personal read-only authorization.
"""
import ast
import json
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from urllib.parse import parse_qs, urlparse

from universal_userio.store import SQLiteUserIOStore
from universal_userio.token_permissions import read_only_http_allowed, meeting_recorder_http_allowed

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
ROUTE = "/v1/conversations"


def compile_existing_list_branch():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    # Select only the owner branch directly in do_GET, not a nested scoped
    # messenger-grant route with the same path and different authority.
    handlers = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef) and node.name == "do_GET"]
    assert len(handlers) == 1
    branches = [node for node in handlers[0].body if isinstance(node, ast.If) and ast.dump(node.test) == ast.dump(ast.parse('path == "/v1/conversations"', mode="eval").body)]
    assert len(branches) == 1
    route = ast.parse("def admitted_list(self, service, user_id, query):\n    pass\n").body[0]
    route.body = branches[0].body
    helper = next(node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                  and node.name == "_conversation_list_http")
    namespace = {"parse_qs": parse_qs, "urlparse": urlparse}
    module = ast.Module(body=[helper, route], type_ignores=[])
    exec(compile(ast.fix_missing_locations(module), "<existing admitted list GET>", "exec"), namespace)
    return namespace["admitted_list"], namespace["_conversation_list_http"], namespace


def reference(owner, raw_query):
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript((FIXTURES / "private_read_http_list.sql").read_text())
        target = ROUTE + ("?" + raw_query if raw_query else "")
        replies = []
        route, helper, namespace = compile_existing_list_branch()
        namespace["service"] = service = SimpleNamespace(_store=store)
        request = SimpleNamespace(path=target, _reply=lambda status, body, headers=None: replies.append((status, body)))
        request._conversation_list_http = helper.__get__(request)
        route(request, service, owner, parse_qs(urlparse(target).query))
        assert len(replies) == 1
        return {"status": replies[0][0], "body": replies[0][1]}
    finally:
        store._connection.close()


def test_private_read_http_list_exact_python_reference():
    fixture = json.loads((FIXTURES / "private_read_http_list.json").read_text())
    for case in fixture["cases"]:
        actual = reference(case["owner"], case["raw_query"])
        assert json.dumps(actual, sort_keys=True, ensure_ascii=False) == json.dumps(case["python_response"], sort_keys=True, ensure_ascii=False), case["name"]
    cases = {case["name"]: case["python_response"] for case in fixture["cases"]}
    row, = cases["same-account"]["body"]["conversations"]
    assert row["account_ref"] == "telegram:10" and row["sender"] == "local"
    assert row["preview"] == "actual fixture text 😀" and row["unread_count"] == 2
    assert row["analysis_policy"]["policy_revision"] == 7
    # Legacy freshness is owner-wide within a source, not a delegated account
    # grant. Other local account's 97 is retained; foreign owner's 900+ is not.
    assert row["account_last_at"] == 97.0
    assert cases["foreign-account-empty"] == cases["foreign-conversation-empty"] == {"status":200,"body":{"conversations":[]}}
    assert cases["read-disabled-before-bad-query"] == {"status":403,"body":{"error":"read_capability_disabled"}}
    assert cases["invalid-folder-after-admission"] == {"status":400,"body":{"error":"invalid conversation_ids"}}
    # The legacy public reader can read this route, while meeting-recorder-only
    # cannot. Staged native owner-only admission must refuse legacy adapters.
    assert read_only_http_allowed("GET", ROUTE) is fixture["legacy_policy"]["personal_read_only_python_allowed"]
    assert meeting_recorder_http_allowed("GET", ROUTE) is fixture["legacy_policy"]["meeting_recorder_python_allowed"]
