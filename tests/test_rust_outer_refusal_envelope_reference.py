"""Exact legacy ordinary GET refusal gates/application headers, fictional facts.

No authentication execution, credentials, data, provider or socket. The
existing gate branches and _reply serializer run on recorder inputs.
"""
import ast
import io
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlparse

from universal_userio.contracts import UserPrincipal
from universal_userio.token_permissions import meeting_recorder_http_allowed, read_only_http_allowed

ROOT = Path(__file__).resolve().parents[1]
PATH = "/v1/preferences/capabilities"


def evaluate(inbound, restricted, principal):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    get = next(node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "do_GET"
               and any(isinstance(branch, ast.If)
                       and ast.unparse(branch.test) == "path == '/v1/connection-principal'"
                       for branch in ast.walk(node)))
    def direct(predicate):
        return next(node for node in get.body if isinstance(node, ast.If)
                    and predicate(ast.unparse(node.test)))
    gates = [
        direct(lambda s: s.startswith("authenticate(inbound_connectors,")),
        direct(lambda s: s.startswith("restricted is not None and restricted.meeting_recorder")),
        direct(lambda s: s.startswith("restricted is not None and restricted.messenger_accounts is not None")),
        direct(lambda s: s == "principal is None"),
        direct(lambda s: s.startswith("principal.read_only and ") and "read_only_http_allowed" in s),
    ]
    reply_methods = [next(node for node in ast.walk(tree)
                          if isinstance(node, ast.FunctionDef) and node.name == name)
                     for name in ("_reply", "_send_auto_account_cookie")]
    wrapper = ast.parse(
        "def observe(self, restricted, principal):\n"
        "    requested_path = urlparse(self.path).path\n"
        "    path = requested_path\n"
    ).body[0]
    wrapper.body.extend(gates)
    namespace = {"authenticate": lambda *_: inbound, "inbound_connectors": [],
                 "meeting_recorder_http_allowed": meeting_recorder_http_allowed,
                 "read_only_http_allowed": read_only_http_allowed,
                 "urlparse": urlparse, "json": json}
    exec(compile(ast.fix_missing_locations(ast.Module(body=reply_methods + [wrapper], type_ignores=[])),
                 "<unchanged legacy gates and reply>", "exec"), namespace)
    statuses, headers = [], []
    body = io.BytesIO()
    request = SimpleNamespace(command="GET", path=PATH, headers={}, wfile=body,
                              send_response=statuses.append,
                              send_header=lambda key, value: headers.append((key, value)),
                              end_headers=lambda: None)
    for name in ("_reply", "_send_auto_account_cookie", "observe"):
        setattr(request, name, namespace[name].__get__(request))
    request.observe(restricted, principal)
    return statuses, headers, body.getvalue()


def test_ordered_refusal_application_envelopes():
    both = UserPrincipal("fictional", "fictional", "owner",
                         meeting_recorder=True, messenger_accounts=("fictional-account",))
    messenger = UserPrincipal("fictional", "fictional", "owner",
                              messenger_accounts=("fictional-account",))
    read_only = UserPrincipal("fictional", "fictional", "owner", read_only=True)
    for inbound, restricted, principal, status, reason in [
        (True, both, None, 403, "inbound_scope_denied"),
        (False, both, None, 403, "meeting_recording_scope_only"),
        (False, messenger, None, 403, "messenger_scope_only"),
        (False, None, None, 401, "unauthorized"),
        (False, None, read_only, 403, "read_only_token"),
    ]:
        statuses, headers, body = evaluate(inbound, restricted, principal)
        expected = json.dumps({"error": reason}, ensure_ascii=False).encode()
        assert statuses == [status]
        assert headers == [("Content-Type", "application/json; charset=utf-8"),
                           ("Content-Length", str(len(expected)))]
        assert body == expected


def test_nonrefusal_is_not_a_response_or_permission():
    principal = UserPrincipal("fictional", "fictional", "owner")
    assert evaluate(False, None, principal) == ([], [], b"")
    source = (ROOT / "rust/userio-read-store/src/outer_refusal_envelope.rs").read_text()
    assert "Projection::NoRefusalObserved" in source
    assert "CookieObservation::KnownAbsent" in source
    assert "reason.reply()" in source and "cache_control: None" in source
    # The internal verified-raw bridge is crate-only. The report's fields
    # remain private and there is no constructor or producer of authority.
    assert "pub " not in source
    assert [line.strip() for line in source.splitlines() if "pub(crate)" in line] == [
        "pub(crate) struct OrdinaryGetObservations<'r> {",
        "pub(crate) fn fictional_complete(raw_target: &'r str) -> Self {",
        "pub(crate) fn fictional_principal_refusal(raw_target: &'r str) -> Self {",
        "pub(crate) fn complete_without_refusal(&self, raw_target: &str) -> bool {",
        "pub(crate) struct RefusalEnvelope {",
        "pub(crate) fn into_application_parts(",
        "pub(crate) enum Projection {",
        "pub(crate) fn project_verified(",
    ]
    raw = (ROOT / "rust/userio-read-store/src/verified_raw_read.rs").read_text()
    assert 'method != "GET" || self.method != method || self.raw_target != raw_target' in raw
    assert "project_verified(raw_target, &self.decision, observations)" in raw
    assert "report.raw_target != raw_target" in source
    assert "expected.is_some_and(|expected| expected != reason)" in source
