"""Execute the existing route blocks with only a fictional store/response recorder."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store"
FIXTURE = json.loads((NATIVE / "tests/fixtures/workspace_draft_requests.json").read_text())


def legacy_block(method, path):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handlers = [node for node in ast.walk(tree)
                if isinstance(node, ast.ClassDef) and node.name == "UserIOHandler"]
    assert len(handlers) == 1
    methods = [node for node in handlers[0].body
               if isinstance(node, ast.FunctionDef) and node.name == method]
    assert len(methods) == 1
    # The direct HTTP handler is the reference contract. Scoped connections
    # have a separate dispatcher and must not substitute for the owner route.
    matches = [node for node in ast.walk(methods[0]) if isinstance(node, ast.If)
               and isinstance(node.test, ast.Compare)
               and isinstance(node.test.left, ast.Name) and node.test.left.id == "path"
               and len(node.test.comparators) == 1
               and isinstance(node.test.ops[0], ast.Eq)
               and isinstance(node.test.comparators[0], ast.Constant)
               and node.test.comparators[0].value == path]
    assert len(matches) == 1
    call = ast.parse("def route(self, service, user_id, query):\n    pass\n")
    call.body[0].body = matches[0].body
    namespace = {}
    exec(compile(ast.fix_missing_locations(call), "<legacy route fixture>", "exec"), namespace)
    return namespace["route"]


def test_actual_legacy_workspace_requests():
    route = legacy_block("do_GET", "/v1/workspace/events")
    for item in FIXTURE["workspace"]:
        replies = []
        calls = []
        def page(*, after, limit, user_id):
            if not 0 <= after < 2**63 or not 1 <= limit <= 100:
                raise ValueError("fixture range")
            calls.append((after, limit, user_id))
            return {"events": [], "cursor": after, "head": 0}
        service = SimpleNamespace(_store=SimpleNamespace(
            capability_enabled=lambda *_a, **_kw: True, workspace_events=page))
        route(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
              service, "fictional-owner", parse_qs(urlparse(item["target"]).query))
        assert replies[0][0] == item["status"]
        if item["status"] == 200:
            assert calls == [(item["after"], item["limit"], "fictional-owner")]
            assert replies[0][1]["schema"] == "universal.workspace-events.v1"
        else:
            assert replies[0][1] == {"error":item["error"]}
            assert calls == []
    # Disabled read capability refuses the same owner without touching events.
    replies = []
    capability_checks = []
    calls = []
    def read_disabled(capability, *, user_id):
        capability_checks.append((capability, user_id))
        return False
    service = SimpleNamespace(_store=SimpleNamespace(
        capability_enabled=read_disabled,
        workspace_events=lambda **kwargs: calls.append(kwargs)))
    route(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
          service, "fictional-owner", {})
    assert capability_checks == [("read", "fictional-owner")]
    assert replies == [(403, {"error": "read_capability_disabled"})]
    assert calls == []
    assert (NATIVE / "src/workspace_draft_request.rs").is_file()


def test_actual_legacy_draft_payloads():
    route = legacy_block("do_POST", "/v1/drafts/browser-notified")
    for item in FIXTURE["draft"]:
        replies = []
        calls = []
        service = SimpleNamespace(_store=SimpleNamespace(
            mark_drafts_browser_notified=lambda ids, *, user_id: calls.append((ids,user_id)) or 1))
        recorder = SimpleNamespace(_json=lambda: item["payload"],
                                   _reply=lambda status, body: replies.append((status, body)))
        try:
            route(recorder, service, "fictional-owner", {})
        except ValueError as error:
            assert str(error) == item["error"]
            assert calls == []
        else:
            if "ids" in item:
                assert calls == [(item["ids"],"fictional-owner")]
            else:
                assert item.get("legacy_unsupported") and len(calls) == 1
            assert replies == [(200, {"ok":True,"marked":1})]
    assert (NATIVE / "src/workspace_draft_request.rs").is_file()
