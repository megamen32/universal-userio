"""Actual legacy ordinary preference response branches and application bytes.

Only fictional store results and recorder HTTP methods; no authentication,
provider, network, persistent data or listener.
"""
import ast
import io
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]


def legacy_reply(path, value):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    get = next(node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "do_GET"
               and any(isinstance(branch, ast.If)
                       and ast.unparse(branch.test) == "path == '/v1/connection-principal'"
                       for branch in ast.walk(node)))
    gate = next(node for node in get.body if isinstance(node, ast.If)
                and ast.unparse(node.test) == f"path == {path!r}")
    methods = [next(node for node in ast.walk(tree)
                    if isinstance(node, ast.FunctionDef) and node.name == name)
               for name in ("_reply", "_send_auto_account_cookie")]
    wrapper = ast.parse("def observe(self, path, service, user_id):\n    pass").body[0]
    wrapper.body = [gate]
    namespace = {"json": json}
    exec(compile(ast.fix_missing_locations(ast.Module(body=methods + [wrapper], type_ignores=[])),
                 "<unchanged legacy preference branch and reply>", "exec"), namespace)
    seen = []
    def result(*, user_id):
        seen.append(user_id)
        return value
    def reading(key, *, user_id, default):
        assert key == "auto_read" and default == "true"
        seen.append(user_id)
        return "true" if value else "false"
    store = SimpleNamespace(automatic_ai_paused=result, send_enabled=result, user_preference=reading)
    statuses, headers, body = [], [], io.BytesIO()
    request = SimpleNamespace(wfile=body, send_response=statuses.append,
                              send_header=lambda k, v: headers.append((k, v)),
                              end_headers=lambda: None)
    for name in ("_reply", "_send_auto_account_cookie", "observe"):
        setattr(request, name, namespace[name].__get__(request))
    request.observe(path, SimpleNamespace(_store=store), "fictional-owner")
    assert seen == ["fictional-owner"]
    return statuses, headers, body.getvalue()


def test_exact_preference_application_response_bytes():
    for path, key in [("/v1/preferences/ai", "paused"),
                      ("/v1/preferences/reading", "auto_read"),
                      ("/v1/preferences/send", "send_enabled")]:
        for value in (True, False):
            status, headers, body = legacy_reply(path, value)
            expected = ('{"%s": %s}' % (key, str(value).lower())).encode()
            assert body == expected
            assert status == [200]
            assert headers == [("Content-Type", "application/json; charset=utf-8"),
                               ("Content-Length", str(len(expected)))]


def test_private_transport_projection_does_not_supply_authority_or_cookie():
    source = (ROOT / "rust/userio-read-store/src/private_read_response_parts.rs").read_text()
    assert "serve_verified_raw_read(" in source
    assert "fact.raw_target != raw_target" in source
    assert "complete_without_refusal(raw_target)" in source
    assert "project_outer_refusal_envelope(method, raw_target, observations)" in source
    assert "ReadResponseProjection::NoResponseProjected" in source
    assert "Set-Cookie" not in source and "pub fn " not in source
    assert "object.len() != 1" in source


def test_actual_raw_boolean_preferences_use_existing_finite_display_encoder():
    listener=(ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    serve=listener.split("fn serve_one",1)[1].split("pub(super) fn run",1)[0]
    for path in ("/v1/preferences/reading","/v1/preferences/ai","/v1/preferences/send"):
        assert f'"{path}"' in serve
    assert "raw_boolean_preference_response(reply, path)" in serve
    assert "serve_dispatch_received(request)" in serve
    assert "boolean_preference_wire_body(" in listener
    assert "Cache-Control: no-store" in listener and "X-Content-Type-Options: nosniff" in listener
    typed=(ROOT / "rust/userio-read-store/src/read_trusted_startup_composition.rs").read_text()
    assert "preference_parts(" in typed
