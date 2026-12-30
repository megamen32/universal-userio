"""Exact legacy public account classifier on typed, wholly fictional facts."""
import ast
import json
import re
from functools import lru_cache
from pathlib import Path
from types import SimpleNamespace
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_account_classifier.json"


@lru_cache(maxsize=1)
def legacy_route():
    source = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    helpers = [node for node in source.body if isinstance(node, ast.FunctionDef)
               and node.name in {"_public_account_source", "_account_disconnect_reason"}]
    blocks = [node for node in ast.walk(source) if isinstance(node, ast.If)
              and ast.unparse(node.test) == "path == '/v1/accounts'"
              and any(isinstance(n, ast.Attribute) and n.attr == "latest_message_at"
                      for stmt in node.body for n in ast.walk(stmt))]
    assert len(helpers) == 2 and len(blocks) == 1
    route = ast.parse("def version(self, service, user_id, principal):\n    pass\n").body[0]
    route.body = blocks[0].body
    env = {"Mapping": Mapping, "re": re}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[*helpers, route], type_ignores=[])),
                 "<synthetic account handler>", "exec"), env)
    return env["version"]

def reference(case):
    # These are generated test strings, never credential or account storage.
    # Prefix classes model already-verified facts; no real reference is read.
    prefix = {
        "telegram_qr_account": "telegram-qr:account-fixture",
        "chatgpt_session": "chatgpt-session:fixture",
        "himalaya": "himalaya:" + case.get("alias", ""),
        "connector": "connector:fixture",
        "sms_agent": "sms-agent:fixture",
        "sms_native_default": "sms-native:default",
        "sms_native_other": "sms-native:fixture",
        "environment": "env:fixture",
        "telemost": "telemost:fixture",
        "other": "fixture",
    }[case["binding"]]
    row = {
        "id": case["account_id"], "provider": case["provider"],
        "display_name": "synthetic", "enabled": True,
        "capabilities": [cap for cap, enabled in (("read", case["can_read"]), ("reply", case["can_reply"])) if enabled],
        "credential_ref": prefix,
    }
    route = legacy_route()
    store = SimpleNamespace(
        accounts=lambda *, user_id: [row.copy()],
        user_capabilities=lambda *, user_id: case["caps"],
        latest_message_at=lambda *args, **kwargs: None,
    )
    replies = []
    route(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                   SimpleNamespace(_store=store), "fixture-owner",
                   SimpleNamespace(read_only=case["read_only"]))
    assert len(replies) == 1 and replies[0][0] == 200
    output = replies[0][1]["accounts"][0]
    assert "credential_ref" not in output
    return {key: output[key] for key in ("source", "can_disconnect", "disconnect_reason", "capabilities", "transport") if key in output}


def test_native_owner_account_classifier_reference():
    cases = json.loads(FIXTURE.read_text())
    for case in cases:
        assert reference(case) == case["expected"], case["id"]


if __name__ == "__main__":
    test_native_owner_account_classifier_reference()
    print("account classifier reference PASS")
