"""Execute the existing Python GET preconditions on synthetic declared facts.

No credential, request-header authentication, or full server is exercised.
The existing inbound authenticator's outcome is supplied by the fixture.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qs, urlparse

from universal_userio.token_permissions import (
    meeting_recorder_http_allowed, read_only_http_allowed,
)

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/verified_read_admission.json"
ROUTES = {"accounts": "/v1/accounts", "conversations": "/v1/conversations",
          "phone": "/v1/conversations/fixture/phone-history", "runtime": "/v1/runtime"}


def _gate(route):
    source = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    fn = next(n for n in ast.walk(source) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    # Keep the existing precondition order; reject source drift rather than
    # select a different authority path or silently skip a newly inserted gate.
    prefix = fn.body[:7]
    assert [type(n).__name__ for n in prefix] == ["If", "Assign", "Assign", "Assign", "If", "If", "If"]
    assert ast.unparse(prefix[0].test).startswith("authenticate(inbound_connectors,")
    assert "restricted.hidden_chats" in ast.unparse(prefix[4].test)
    assert "meeting_recorder_http_allowed" in ast.unparse(prefix[5].test)
    assert "messenger_accounts" in ast.unparse(prefix[6].test)
    general_start = next(i for i, n in enumerate(fn.body) if ast.unparse(n) == "principal = self._principal(allow_proxy=True)")
    general = fn.body[general_start:general_start+5]
    assert ast.unparse(general[1].test) == "principal is None"
    assert "read_only_http_allowed" in ast.unparse(general[3].test)
    assert ast.unparse(general[-1]) == "user_id = principal.user_id"
    branch = next(n for n in fn.body if isinstance(n, ast.If) and (
        (route != "phone" and ast.unparse(n.test) == f"path == {ROUTES[route]!r}") or
        (route == "phone" and "'/phone-history'" in ast.unparse(n.test)
         and "path.startswith('/v1/conversations/')" in ast.unparse(n.test))))
    gate = []
    if route in {"conversations", "phone"}:
        first = branch.body[0]
        if route == "conversations":
            assert ast.unparse(first) == "self._conversation_list_http(query, user_id)"
            helper = next(n for n in ast.walk(source) if isinstance(n, ast.FunctionDef)
                          and n.name == "_conversation_list_http")
            first = helper.body[0]
        assert isinstance(first, ast.If)
        assert "capability_enabled" in ast.unparse(first.test)
        gate = [first]
    else:
        assert "capability_enabled" not in ast.unparse(branch.body[0])
    fn.body = prefix + general + gate
    fn.decorator_list = []
    fn.name = "gate"
    return compile(ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[])), "<existing get preconditions>", "exec")


def test_verified_read_admission_reference():
    cases = json.loads(FIXTURE.read_text())
    assert len(cases) == 11
    for case in cases:
        reply = []
        principal = SimpleNamespace(user_id="fixture-owner", meeting_recorder=case["meeting"],
                                    messenger_accounts=[] if case["messenger"] else None,
                                    read_only=case["read_only"], hidden_chats=()) if case["principal"] else None
        request = SimpleNamespace(command="GET", path=ROUTES[case["route"]],
                                  headers={}, _principal=lambda **_: principal,
                                  _reply=lambda status, body: reply.append((status, body)))
        store = SimpleNamespace(capability_enabled=lambda name, *, user_id: (
            case["read"] if name == "read" and user_id == "fixture-owner" else False))
        ns = {"parse_qs": parse_qs, "urlparse": urlparse,
              "authenticate": lambda *_: case["inbound"], "inbound_connectors": object(),
              "meeting_recorder_http_allowed": meeting_recorder_http_allowed,
              "read_only_http_allowed": read_only_http_allowed, "service": SimpleNamespace(_store=store)}
        exec(_gate(case["route"]), ns)
        ns["gate"](request)
        expected = [] if case["legacy_error"] is None else [(case["status"], {"error":case["legacy_error"]})]
        assert reply == expected, case["case"]
