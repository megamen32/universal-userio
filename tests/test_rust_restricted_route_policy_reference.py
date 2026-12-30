"""Pure legacy restriction witnesses without authentication or live routing.

The extracted statements are only existing restriction gates. Synthetic
principal-shaped inputs exercise conditions, never the verifier or dispatcher.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlparse

from universal_userio.token_permissions import (
    MEETING_RECORDING_TOOLS, READ_ONLY_TOOLS,
    meeting_recorder_http_allowed, read_only_http_allowed,
)

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/restricted_route_policy.json"
SOURCE = ROOT / "src/universal_userio"
PATHS = [
    "/mcp", "/v1/accounts", "/v1/conversations", "/v1/search", "/v1/runtime",
    "/v1/workspace/events", "/v1/inbox", "/v1/drafts/pending", "/v1/exports/e",
    "/v1/calls/matrix/c", "/v1/calls/telegram/c", "/v1/meetings/telemost",
    "/v1/meetings/telemost/m", "/v1/meetings/telemost/m/stop",
    "/v1/meetings/telemost/m/audio/t", "/v1/conversations/c",
    "/v1/conversations/c/call-audio/m/caller",
    "/v1/conversations/c/call-audio/m/assistant",
    "/v1/conversations/c/phone-history", "/v1/conversations/c/secretary",
    "/v1/conversations/c/analysis-policy", "/v1/conversations/c/media/m",
    "/v1/conversations/c/media/m/raw", "/v1/conversations/c/messages",
    "/v1/messages/send", "/v1/unknown", "/",
]
STAGES = {
    "GetOuter": "GET", "GetAuthenticated": "GET", "PostOuter": "POST",
    "PatchOuter": "PATCH", "DeleteOuter": "DELETE",
}
MASKS = [None, *range(8)]


def _principal(mask):
    if mask is None:
        return None
    return SimpleNamespace(
        meeting_recorder=bool(mask & 1), messenger_accounts=[] if mask & 2 else None,
        read_only=bool(mask & 4),
    )


def _function(file, name):
    return next(node for node in ast.walk(ast.parse((SOURCE / file).read_text()))
                if isinstance(node, ast.FunctionDef) and node.name == name)


def _compile_gate(nodes, parameters, defaults):
    # Execute only a contiguous, identified restriction block. No handler,
    # credential processing, grant or route dispatch statements are included.
    fn = ast.parse("def gate(" + parameters + "):\n    pass").body[0]
    fn.body = nodes
    module = ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[]))
    scope = dict(defaults)
    exec(compile(module, "<legacy restriction block>", "exec"), scope)
    return scope["gate"]


def _http_gate(stage):
    method = STAGES[stage]
    body = _function("http_api.py", "do_" + method).body
    if stage == "GetAuthenticated":
        start = next(i for i, node in enumerate(body) if isinstance(node, ast.If)
                     and ast.unparse(node.test) == "principal is None")
        nodes = [body[start], body[start + 2]]
        assert isinstance(body[start + 1], ast.Assign)
        assert ast.unparse(nodes[1].test).startswith("principal.read_only and")
    else:
        start = next(i for i, node in enumerate(body) if isinstance(node, ast.If)
                     and "restricted.meeting_recorder" in ast.unparse(node.test))
        nodes = body[start:start + (2 if stage == "GetOuter" else 3)]
        assert "restricted.messenger_accounts" in ast.unparse(nodes[1].test)
        if stage != "GetOuter":
            assert "restricted.read_only" in ast.unparse(nodes[2].test)
    assert all(isinstance(node, ast.If) for node in nodes)
    return _compile_gate(nodes, "self, path, requested_path, restricted, principal", {
        "urlparse": urlparse,
        "meeting_recorder_http_allowed": meeting_recorder_http_allowed,
        "read_only_http_allowed": read_only_http_allowed,
    })


def _mcp_gate():
    body = _function("mcp_dispatch.py", "dispatch").body
    start = next(i for i, node in enumerate(body) if isinstance(node, ast.If)
                 and ast.unparse(node.test).startswith("principal.meeting_recorder and"))
    nodes = body[start:start + 3]
    assert "principal.messenger_accounts" in ast.unparse(nodes[1].test)
    assert "principal.read_only" in ast.unparse(nodes[2].test)
    return _compile_gate(nodes, "principal, name", {
        "READ_ONLY_TOOLS": READ_ONLY_TOOLS,
        "MEETING_RECORDING_TOOLS": MEETING_RECORDING_TOOLS,
    })


def _http_result(gate, method, path, mask):
    replies = []
    principal = _principal(mask)
    req = SimpleNamespace(command=method, path=path,
                          _reply=lambda status, body: replies.append([status, body["error"]]))
    gate(req, path, path, principal, principal)
    assert len(replies) <= 1
    return replies[0] if replies else None


def reference():
    http = {}
    for stage, method in STAGES.items():
        gate = _http_gate(stage)
        http[stage] = [[path, [_http_result(gate, method, path, mask) for mask in MASKS]]
                       for path in PATHS]
    names = sorted(READ_ONLY_TOOLS | MEETING_RECORDING_TOOLS | {
        "userio.messenger.send", "userio.calls.telegram.create",
        "userio.calls.dion.create", "userio.messages.send", "unknown",
    })
    mcp_gate = _mcp_gate()
    mcp = []
    for name in names:
        results = [mcp_gate(_principal(mask), name) for mask in range(8)]
        mcp.append([name, [r["error"] if r else None for r in results]])
    return {
        "masks": MASKS, "read_only_tools": sorted(READ_ONLY_TOOLS),
        "meeting_recording_tools": sorted(MEETING_RECORDING_TOOLS), "http": http, "mcp": mcp,
    }


def render(data):
    # Compact rows keep the fixture reviewable and within the repo file limit.
    lines = ["{", '"masks": ' + json.dumps(data["masks"]) + ",",
             '"read_only_tools": ' + json.dumps(data["read_only_tools"]) + ",",
             '"meeting_recording_tools": ' + json.dumps(data["meeting_recording_tools"]) + ",",
             '"http": {']
    for index, (stage, rows) in enumerate(data["http"].items()):
        if index:
            lines[-1] += ","
        lines += [json.dumps(stage) + ": ["]
        lines += [json.dumps(row, separators=(",", ":")) + ("," if i + 1 < len(rows) else "")
                  for i, row in enumerate(rows)]
        lines += ["]"]
    lines += ["},", '"mcp": [']
    lines += [json.dumps(row, separators=(",", ":")) + ("," if i + 1 < len(data["mcp"]) else "")
              for i, row in enumerate(data["mcp"])]
    return "\n".join(lines + ["]", "}", ""])


def test_legacy_restriction_fixture():
    assert json.loads(FIXTURE.read_text()) == reference()


if __name__ == "__main__":
    FIXTURE.write_text(render(reference()))
