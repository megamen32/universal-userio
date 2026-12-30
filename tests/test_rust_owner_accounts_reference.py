"""Exact existing GET accounts projection on shared fictional store rows."""
import ast
import json
import re
import sqlite3
import threading
from pathlib import Path
from types import SimpleNamespace
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def reference(caps, read_only=False):
    """Run unchanged Python route body and store methods, no runtime or credentials."""
    store_source = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in store_source.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"accounts", "latest_message_at"}]
    env = {}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<synthetic store methods>", "exec"), env)
    store = SimpleNamespace(_connection=sqlite3.connect(":memory:"), _lock=threading.RLock())
    store._connection.row_factory = sqlite3.Row
    store._user = lambda owner: owner
    store.accounts = lambda **kwargs: env["accounts"](store, **kwargs)
    store.latest_message_at = lambda *args, **kwargs: env["latest_message_at"](store, *args, **kwargs)
    store.user_capabilities = lambda *, user_id: caps
    store._connection.executescript((FIXTURES / "owner_accounts.sql").read_text())
    try:
        tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
        helpers = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                   and node.name in {"_public_account_source", "_account_disconnect_reason"}]
        blocks = [node for node in ast.walk(tree) if isinstance(node, ast.If)
                  and ast.unparse(node.test) == "path == '/v1/accounts'"
                  and any(isinstance(n, ast.Attribute) and n.attr == "latest_message_at"
                          for stmt in node.body for n in ast.walk(stmt))]
        assert len(blocks) == 1
        route = ast.parse("def version(self, service, user_id, principal):\n    pass\n").body[0]
        route.body = blocks[0].body
        http = {"Mapping": Mapping, "re": re}
        exec(compile(ast.fix_missing_locations(ast.Module(body=[*helpers, route], type_ignores=[])),
                     "<synthetic account handler>", "exec"), http)
        replies = []
        http["version"](SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                        SimpleNamespace(_store=store), "fixture-a", SimpleNamespace(read_only=read_only))
        assert len(replies) == 1 and replies[0][0] == 200
        return replies[0][1]
    finally:
        store._connection.close()


def test_native_owner_accounts_reference():
    cases = json.loads((FIXTURES / "owner_accounts.json").read_text())
    for case in cases:
        assert reference(case["caps"], case["read_only"]) == case["body"]


if __name__ == "__main__":
    test_native_owner_accounts_reference()
    print("account reference PASS")
