"""Actual legacy incoming profile-share display on a fictional store.

No provider, live folder, credentials, grant creation/revocation/use, audit,
or real profile data. The existing list only is executed.
"""
import ast
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import urlparse

from universal_userio import http_api
from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.profile_sharing import ProfileSharing
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURES / "profile_share_metadata.json"


def legacy_branch():
    tree = ast.parse(Path(http_api.__file__).read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    branch = next(n for n in ast.walk(method) if isinstance(n, ast.If)
                  and ast.unparse(n.test) == "path == '/v1/profile-shares'")
    fn = ast.parse("def invoke(self, path, surface, principal, user_id):\n    pass\n")
    fn.body[0].body = [branch]
    namespace = {}
    exec(compile(ast.fix_missing_locations(fn), "<actual legacy profile-shares GET>", "exec"), namespace)
    return namespace["invoke"]


def reference():
    invoke = legacy_branch()
    specs = [
        ("fixture-a", "owner", {}, ""),
        ("fixture-a", "member", {}, "?ignored=1"),
        ("fixture-b", "member", {}, ""),
        ("fixture-c", "member", {}, ""),
        ("fixture-absent", "member", {}, ""),
        # These reach the inner full-profile check. Read-only and explicitly
        # messenger-account/meeting-scoped outer refusals are not re-granted.
        ("fixture-a", "member", {"service_account": True}, ""),
        ("fixture-a", "member", {"messenger_grants": ()}, ""),
    ]
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            # The actual legacy class initializes schema. Do this once during
            # isolated fixture setup, before the read-only verification.
            ProfileSharing(store, object())
            with store._connection:
                store._connection.executescript((FIXTURES / "profile_share_metadata.sql").read_text())
            store._connection.execute("PRAGMA query_only=ON")
            before = store._connection.total_changes
            schema_before = store._connection.execute("PRAGMA schema_version").fetchone()[0]
            result = []
            for owner, role, flags, query in specs:
                principal = UserPrincipal(owner, "fictional-profile", role, **flags)
                surface = UserIOMcpSurface(store, object(), principal=principal)
                target = "/v1/profile-shares" + query
                outputs = []
                invoke(SimpleNamespace(_reply=lambda status, body, headers: outputs.append((status, body, headers))),
                       urlparse(target).path, surface, principal, owner)
                assert len(outputs) == 1
                status, body, headers = outputs[0]
                result.append({"owner": owner, "target": target, "full": not flags,
                               "status": status, "body": body, "headers": headers})
            assert store._connection.total_changes == before
            assert store._connection.execute("PRAGMA schema_version").fetchone()[0] == schema_before
            return result
        finally:
            store.close()


def test_actual_legacy_incoming_profile_share_metadata():
    cases = reference()
    assert cases == json.loads(CASES.read_text())
    assert [r["id"] for r in cases[0]["body"]["shares"]] == ["fixture-old", "fixture-new"]
    assert cases[0]["body"] == cases[1]["body"]
    assert [r["id"] for r in cases[2]["body"]["shares"]] == ["fixture-outgoing", "fixture-second-b"]
    assert cases[4]["body"] == {"ok": True, "shares": []}
    assert all(c["headers"] == {"Cache-Control": "no-store"} for c in cases)
    assert all(c["status"] == 403 and c["body"] == {"ok": False, "error": "full_profile_required"} for c in cases[-2:])


if __name__ == "__main__":
    CASES.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
