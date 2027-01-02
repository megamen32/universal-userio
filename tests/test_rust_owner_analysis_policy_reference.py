"""Actual Python owner analysis-policy GET after admission, fictional SQLite.

No principal creation, listener, policy mutation, AI or provider effects.
"""
import ast
import io
import json
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace
from urllib.parse import parse_qsl, unquote, urlparse

from test_rust_workspace_chat_policy_reference import legacy_fixture_type

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def existing_route():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    wanted = ast.parse(
        "path.startswith('/v1/conversations/') and path.endswith('/analysis-policy')",
        mode="eval",
    ).body
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.dump(node.test) == ast.dump(wanted)]
    wrapper = ast.parse("def admitted_get(self, service, user_id, path):\n    pass\n").body[0]
    wrapper.body = branch.body
    scope = {"unquote": unquote, "json": json}
    reply_methods = [next(node for node in ast.walk(tree)
                          if isinstance(node, ast.FunctionDef) and node.name == name)
                     for name in ("_reply", "_send_auto_account_cookie")]
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper] + reply_methods, type_ignores=[])),
                 "<existing admitted analysis policy GET>", "exec"), scope)
    return scope["admitted_get"]


def reference(case, wire_text=None):
    store = legacy_fixture_type()()
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "workspace_chat_policy.sql").read_text())
        db.executescript((FIXTURES / "owner_analysis_policy_rows.sql").read_text())
        db.execute("INSERT INTO user_preferences VALUES (?,?,?,?)",
                   ("fixture-owner", "capability:read", "1" if case["read"] else "0", 0))
        if wire_text is not None:
            db.execute("UPDATE conversations SET sender=? WHERE user_id=? AND id=?",
                       (wire_text, "fixture-owner", "fixture-chat"))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        path = urlparse(case["raw"]).path
        replies = []
        existing_route()(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                         SimpleNamespace(_store=store), "fixture-owner", path)
        assert len(replies) == 1
        if wire_text is not None:
            statuses, headers, body = [], [], io.BytesIO()
            request = SimpleNamespace(wfile=body, send_response=statuses.append,
                                      send_header=lambda k, v: headers.append((k, v)),
                                      end_headers=lambda: None)
            route = existing_route()
            for name in ("_reply", "_send_auto_account_cookie"):
                setattr(request, name, route.__globals__[name].__get__(request))
            route(request, SimpleNamespace(_store=store), "fixture-owner", path)
            assert statuses == [replies[0][0]]
            assert headers == [("Content-Type", "application/json; charset=utf-8"),
                               ("Content-Length", str(len(body.getvalue())))]
            return {"status": statuses[0], "body": body.getvalue().decode()}
        decoded = unquote(path.removeprefix("/v1/conversations/")
                          .removesuffix("/analysis-policy").strip("/"))
        return {
            "path": path,
            "decoded": decoded,
            "pairs": [list(pair) for pair in parse_qsl(urlparse(case["raw"]).query, keep_blank_values=True)],
            "python_response": {"status": replies[0][0], "body": replies[0][1]},
        }
    finally:
        db.close()


def test_owner_analysis_policy_exact_python_reference():
    cases = json.loads((FIXTURES / "owner_analysis_policy_route.json").read_text())
    for case in cases:
        assert reference(case) == {key: case[key] for key in
            ("path", "decoded", "pairs", "python_response")}, case["name"]


def test_analysis_policy_exact_dynamic_wire_fixture():
    fixture = json.loads((FIXTURES / "owner_analysis_policy_wire.json").read_text())
    text = fixture["chat_name"]
    assert all(chr(i) in text for i in range(32))
    assert '\"' in text and "\\" in text and "" in text
    assert "Привет" in text and "😀" in text and " " in text and " " in text
    for case in fixture["cases"]:
        assert reference(case, text) == case["wire"]


def test_private_analysis_policy_transport_is_exact_typed_read():
    source = (ROOT / "rust/userio-read-store/src/private_read_response_parts.rs").read_text()
    assert "analysis_policy_parts(" in source
    assert "serve_verified_raw_read(" in source
    assert "complete_without_refusal(raw_target)" in source


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "owner_analysis_policy_route.json"
        cases = json.loads(path.read_text())
        for case in cases:
            case.update(reference(case))
        path.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_owner_analysis_policy_exact_python_reference()
        print("Owner analysis policy reference PASS")


def test_actual_raw_analysis_receiver_reuses_proven_dynamic_wire_encoder():
    listener=(ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    serve=listener.split("fn serve_one",1)[1].split("pub(super) fn run",1)[0]
    assert 'path.starts_with("/v1/conversations/")' in serve
    assert 'path.ends_with("/analysis-policy")' in serve
    assert "raw_analysis_policy_response(reply)" in serve
    assert "serve_dispatch_received(request)" in serve
    assert "analysis_policy_wire_body()" in listener
    assert "Cache-Control: no-store" in listener and "X-Content-Type-Options: nosniff" in listener
    typed=(ROOT / "rust/userio-read-store/src/read_trusted_startup_composition.rs").read_text()
    assert "analysis_policy_parts(" in typed
