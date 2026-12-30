"""Actual legacy source/account cursor GET for fictional isolated rows."""
import ast
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import unquote, urlparse

from universal_userio import http_api
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURES / "source_cursor_metadata.json"


def legacy_branch():
    # Select the actual do_GET branch, not the similarly named mutating POST.
    tree = ast.parse(Path(http_api.__file__).read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    branch = next(n for n in ast.walk(method) if isinstance(n, ast.If)
                  and ast.unparse(n.test) == "path.startswith('/v1/source-cursors/')")
    fn = ast.parse("def invoke(self, path, service, user_id):\n    pass\n")
    fn.body[0].body = [branch]
    namespace = {"unquote": unquote}
    exec(compile(ast.fix_missing_locations(fn), "<actual legacy cursor GET>", "exec"), namespace)
    return namespace["invoke"]


def reference():
    invoke = legacy_branch()
    specs = [
        ("owner-a", "mail"), ("owner-a", "gmail"), ("owner-a", "email"),
        ("owner-a", "gmail%3Afixture"), ("owner-a", "GMAIL"),
        ("owner-a", "matrix"), ("owner-a", "matrix%3Afixture"),
        ("owner-a", "%20%1csource+plus%20?ignored=1"),
        ("owner-a", "source%2Fwith%2Fslash"), ("owner-a", "source/with/slash"),
        ("owner-a", "%D0%B8%D1%81%D1%82%D0%BE%D1%87%D0%BD%D0%B8%D0%BA"),
        ("owner-a", "literal%253A"), ("owner-a", "odd%ZZ"),
        ("owner-a", "%FF"), ("owner-a", "unknown"),
        ("owner-b", "mail"), ("owner-b", "matrix"),
        ("owner-a", ""), ("owner-a", "%20%1C"),
    ]
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                store._connection.executescript((FIXTURES / "source_cursor_metadata.sql").read_text())
            store._connection.execute("PRAGMA query_only=ON")
            before = store._connection.total_changes
            cases = []
            for owner, suffix in specs + [("owner-a", "bulk")]:
                target = "/v1/source-cursors/" + suffix
                path = urlparse(target).path
                source = unquote(path.removeprefix("/v1/source-cursors/")).strip()
                output = []
                invoke(SimpleNamespace(_reply=lambda status, body: output.append((status, body))),
                       path, SimpleNamespace(_store=store), owner)
                assert len(output) == 1
                status, body = output[0]
                if suffix == "bulk":
                    assert status == 200 and body == {
                        "source": "bulk", "cursor": None,
                        "recent_message_ids": [f"bulk-{i}" for i in range(505, 5, -1)],
                    }
                else:
                    cases.append({"owner": owner, "target": target, "source": source, "status": status, "body": body})
            assert store._connection.total_changes == before
            return cases
        finally:
            store.close()


def test_exact_legacy_cursor_and_recent_ids():
    cases = reference()
    assert cases == json.loads(CASES.read_text())
    mail = cases[0]["body"]
    assert mail["recent_message_ids"] == ["case-like", "deleted", "conversation-source", "same-id", "same-id"]
    assert cases[1]["body"]["cursor"] == ""
    assert cases[2]["body"]["cursor"] is None
    assert cases[-2]["status"] == cases[-1]["status"] == 400


if __name__ == "__main__":
    CASES.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
