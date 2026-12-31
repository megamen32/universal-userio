"""Run exact legacy HTTP/registry response shape methods with inert fictional replies."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_registry_response.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/connector_contract.py").read_text())
    cls = lambda name: next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == name)
    method = lambda cls_name, name: next(n for n in cls(cls_name).body
                                         if isinstance(n, ast.FunctionDef) and n.name == name)
    scope = {}
    exec(compile(ast.Module(body=[cls("ConnectorError"), method("HttpConnector", "capabilities"),
                                  method("ConnectorRegistry", "execute")],
                            type_ignores=[]), "<inert legacy registry>", "exec"), scope)
    source = ast.parse((ROOT / "src/universal_userio/connector_source.py").read_text())
    fn = next(n for n in source.body if isinstance(n, ast.FunctionDef) and n.name == "resolve_source")
    end = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
               and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "event")
    row_shape = compile(ast.Module(body=fn.body[1:end], type_ignores=[]),
                        "<legacy first row checks>", "exec")
    request_id = "fictional-request"
    row = {"peer_ref": "-1", "message_ref": "2", "outgoing": False, "text": "fictional"}
    good = {"version": 1, "request_id": request_id, "ok": True, "effect": "accepted",
            "result": {"messages": [row]}}
    cases = []

    for response in [None, [], {}, {"version": True, "capabilities": []},
                     {"version": 1.0, "capabilities": []}, {"version": 2, "capabilities": []},
                     {"version": 1, "capabilities": None}, {"version": 1, "capabilities": ["history_page", 1]},
                     {"version": 1, "capabilities": []},
                     {"version": 1, "capabilities": ["history_page", "history_page", "other"]},
                     {"version": 1, "capabilities": ["History_Page", "history_page "]}]:
        try:
            caps = scope["capabilities"](SimpleNamespace(_request=lambda _: response))
        except scope["ConnectorError"]:
            expected = {"error": "unavailable"}
        else:
            expected = {"history_page": "history_page" in caps}
        cases.append(dict(mode="capabilities", response=response, expected=expected))

    responses = [None, [], {}, good, {**good, "version": True}, {**good, "version": 1.0},
                 {**good, "request_id": "other"}, {**good, "ok": 1}, {**good, "effect": "none"},
                 {**good, "effect": None}, {**good, "result": []}, {**good, "result": {}},
                 {**good, "result": {"messages": [{**row, "peer_ref": "wrong"}]}},
                 {**good, "result": {"messages": [{**row, "text": "  "}]}},
                 {**good, "result": {"messages": [{**row, "message_ref": "1"}, row]}}]
    for code in ("unsupported_operation", "invalid_request", "forbidden", "not_found",
                 "unavailable", "unknown", "provider_rejected", None):
        for effect in ("none", "accepted", None):
            responses.append({**good, "ok": False, "error": {"code": code, "effect": effect}})
    for response in responses:
        fake = SimpleNamespace(execute=lambda _: response)
        try:
            page = scope["execute"](object(), "owner", "account", "history_page",
                                    {"peer_ref": "-1", "cursor": "3", "limit": 1},
                                    request_id=request_id, connector=fake)
        except scope["ConnectorError"] as error:
            expected = {"error": str(error), "effect": error.effect}
        else:
            try:
                exec(row_shape, dict(page=page, peer_id="-1", provider_message_id="2"))
            except ValueError as error:
                expected = {"row_refusal": str(error)}
            else:
                expected = {"shape_observed": True}
        cases.append(dict(mode="history", response=response, expected=expected))
    return cases


def test_exact_legacy_registry_response_reference():
    assert reference() == json.loads(FIXTURE.read_text())
