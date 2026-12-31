"""Execute existing owner context GET and store projection on fictional rows.

The candidate seam has no initializer or live route and cannot inspect env;
the reference receives a fictional environment snapshot.
"""
import ast
import io
import json
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def reference(cases, wire=False):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"user_preference", "context_settings"}]
    constants = [
        node for node in tree.body if isinstance(node, ast.Assign)
        and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name)
        and node.targets[0].id.startswith(("CONTEXT_", "SUMMARY_"))
    ]
    assert len(functions) == 2 and len(constants) == 14
    scope = {"json": json}
    exec(compile(ast.Module(body=[*constants, *functions], type_ignores=[]),
                 "<existing store context projection>", "exec"), scope)

    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    helper, = [node for node in tree.body if isinstance(node, ast.FunctionDef)
               and node.name == "_context_preferences"]
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/preferences/context'"]
    wrapper = ast.parse("def admitted_get(self, service, user_id):\n    pass\n").body[0]
    wrapper.body = branch.body
    scope["UserIOService"] = object
    reply_methods = [next(node for node in ast.walk(tree)
                          if isinstance(node, ast.FunctionDef) and node.name == name)
                     for name in ("_reply", "_send_auto_account_cookie")]
    exec(compile(ast.fix_missing_locations(ast.Module(body=[helper, wrapper] + reply_methods, type_ignores=[])),
                 "<existing admitted context preference GET>", "exec"), scope)

    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    output = []
    try:
        db.executescript((FIXTURES / "owner_context_preference.sql").read_text())
        db.execute("PRAGMA query_only=ON")
        store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda owner: owner)
        store.user_preference = lambda *a, **kw: scope["user_preference"](store, *a, **kw)
        store.context_settings = lambda **kw: scope["context_settings"](store, **kw)
        for case in cases:
            env = {}
            if case["text_model"] is not None:
                env["USERIO_AI_MODEL"] = case["text_model"]
            if case["image_model"] is not None:
                env["USERIO_AI_IMAGE_MODEL"] = case["image_model"]
            scope["os"] = SimpleNamespace(environ=env)
            replies = []
            scope["admitted_get"](
                SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                SimpleNamespace(_store=store), case["owner"],
            )
            assert len(replies) == 1 and replies[0][0] == 200
            if wire:
                statuses, headers, body = [], [], io.BytesIO()
                recorder = SimpleNamespace(wfile=body, send_response=statuses.append,
                                           send_header=lambda k, v: headers.append((k, v)),
                                           end_headers=lambda: None)
                for name in ("_reply", "_send_auto_account_cookie"):
                    setattr(recorder, name, scope[name].__get__(recorder))
                scope["admitted_get"](recorder, SimpleNamespace(_store=store), case["owner"])
                assert statuses == [200]
                assert headers == [("Content-Type", "application/json; charset=utf-8"),
                                   ("Content-Length", str(len(body.getvalue())))]
                output.append(body.getvalue().decode())
            else:
                output.append(replies[0][1])
    finally:
        db.close()
    return output


def test_owner_context_preference_python_reference():
    cases = json.loads((FIXTURES / "owner_context_preference.json").read_text())
    assert reference(cases) == [case["python_body"] for case in cases]


def test_context_ordered_wire_exact_legacy_supported_fixture():
    cases = json.loads((FIXTURES / "owner_context_wire.json").read_text())
    supported = [case for case in cases if case["body"] is not None]
    assert reference(supported, wire=True) == [case["body"] for case in supported]
    body = json.loads(supported[0]["body"])
    assert list(body["context"]["cache_channels"])[-3:] == ["z", "я", "a"]
    assert list(body["context"]["cache_conversation_kinds"])[-2:] == ["😀", "escaped key"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "owner_context_preference.json"
        cases = json.loads(path.read_text())
        for case, body in zip(cases, reference(cases)):
            case["python_body"] = body
        path.write_text(json.dumps(cases, indent=2, ensure_ascii=False) + "\n")
    else:
        test_owner_context_preference_python_reference()
        print("Context preference reference PASS")


def test_actual_raw_context_wire_consumes_one_verified_snapshot_without_value_reencoding():
    listener=(ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    serve=listener.split("fn serve_one",1)[1].split("pub(super) fn run",1)[0]
    assert "runtime.serve_context_wire_received(request)" in serve
    assert "raw_context_wire_response(" in serve
    source=(ROOT / "rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    dispatch=(ROOT / "rust/userio-read-store/src/read_configured_metadata_owner_dispatch.rs").read_text()
    assert "serve_private_configured_context_wire" in source
    assert "self.service.serve_context_wire(" in "".join(dispatch.split())
    store=(ROOT / "rust/userio-read-store/src/owner_context_preference.rs").read_text()
    wire=store.split("pub(crate) fn owner_context_wire_body",1)[1].split("fn read_context_rows",1)[0]
    assert wire.count("self.read_context_rows(owner)")==1
    assert "ordered_context_wire(&raw, &body)" in wire
