"""Execute the actual legacy diagnostic GET on synthetic SQLite rows."""
import ast
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qs, urlparse
from unittest.mock import patch

from universal_userio import http_api
from universal_userio.contracts import UserPrincipal
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/tests/fixtures/diagnostic_chat_read.sql"


def legacy_get_branch():
    tree = ast.parse(Path(http_api.__file__).read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    branch = next(n for n in ast.walk(method) if isinstance(n, ast.If)
                  and ast.unparse(n.test) == "path == '/v1/diagnostic/chat'")
    fn = ast.parse("def invoke(self, path, service, principal, query):\n    pass\n")
    fn.body[0].body = [branch]
    namespace = {"__package__": "universal_userio"}
    exec(compile(ast.fix_missing_locations(fn), "<actual legacy diagnostic GET>", "exec"), namespace)
    return namespace["invoke"]


def test_actual_legacy_diagnostic_virtual_read_only_projection():
    invoke = legacy_get_branch()
    store = SQLiteUserIOStore(":memory:")
    try:
        # The schema is deliberately prepared first. The GET must not alter rows.
        store._connection.executescript(SQL.read_text())
        principal = UserPrincipal("fictional-other-owner", "fixture-owner", "user")
        service = SimpleNamespace(_store=store)
        def get(target, subject=principal):
            outputs = []
            parsed = urlparse(target)
            handler = SimpleNamespace(_reply=lambda status, body, *headers: outputs.append((status, body)))
            invoke(handler, parsed.path, service, subject, parse_qs(parsed.query))
            assert len(outputs) == 1
            return outputs[0]
        before = store._connection.total_changes
        status, body = get("/v1/diagnostic/chat?conversation_id=fixture-virtual&user_id=fictional-configured-owner")
        assert status == 200 and body["ok"] and body["diagnostic"]
        assert body["title"] == "Virtual fixture title" and body["actor_ref"] == "opaque-fixture-actor"
        assert body["actor_ref_is_authority"] is False and body["external_actions"] == 0
        assert body["conversation"] == {
            "id": "fixture-virtual", "route_id": "diagnostic", "response_mode": "approve",
            "identity_id": None, "source": "diagnostic", "sender": "fixture-sender",
            "account_ref": "diagnostic", "peer_id": "fixture-virtual", "conversation_kind": "unknown",
            "display_name": "Virtual display", "drafts": [],
        }
        assert body["truncated"] and len(body["messages"]) == 200
        assert body["messages"][0] == {
            "user_id": "fictional-other-owner", "source": "diagnostic",
            "message_id": "fixture-message-997", "conversation_id": "fixture-virtual",
            "sender": "fixture-sender", "body": "Fixture virtual body 2", "direction": "incoming",
            "received_at": 1.0, "seen_at": None, "sender_is_bot": 0, "edited_at": None,
            "provider_reply_to": "", "provider_thread_id": "", "provider_read": None,
            "deleted_at": None, "outbox_receipt": "",
        }
        assert body["messages"][-1]["body"] == "Fixture virtual body 201"
        assert all(m["user_id"] == principal.user_id for m in body["messages"])
        assert get("/v1/diagnostic/chat?conversation_id=fixture-ordinary") == (404, {"error": "'diagnostic_chat_not_found'"})
        assert get("/v1/diagnostic/chat?conversation_id=fixture-foreign-only") == (404, {"error": "'diagnostic_chat_not_found'"})
        assert get("/v1/diagnostic/chat") == (404, {"error": "'diagnostic_chat_not_found'"})
        assert get("/v1/diagnostic/chat?conversation_id=fixture-virtual", replace(principal, read_only=True)) == (
            403, {"error": "diagnostic_requires_full_user_scope"})
        assert store._connection.total_changes == before
    finally:
        store.close()
