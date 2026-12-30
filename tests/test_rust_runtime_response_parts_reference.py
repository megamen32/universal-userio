"""Existing runtime metadata HTTP envelope, no actual runtime or file access."""
import ast
import io
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]


def legacy_runtime_reply(identity):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    assignments = [node for node in ast.walk(tree) if isinstance(node, ast.Assign)
                   and any(isinstance(target, ast.Name) and target.id in
                           ("supplied_identity", "public_runtime_identity")
                           for target in node.targets)]
    assert len(assignments) == 2
    get = next(node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "do_GET")
    branch = next(node for node in get.body if isinstance(node, ast.If)
                  and ast.unparse(node.test) == "path == '/v1/runtime'")
    wrapper = ast.parse("def observe(self):\n    pass").body[0]
    wrapper.body = branch.body
    methods = [next(node for node in ast.walk(tree)
                    if isinstance(node, ast.FunctionDef) and node.name == name)
               for name in ("_reply", "_send_auto_account_cookie")]
    scope = {"runtime_identity": identity, "json": json}
    exec(compile(ast.fix_missing_locations(ast.Module(body=assignments + methods + [wrapper],
                                                     type_ignores=[])),
                 "<unchanged legacy runtime identity response>", "exec"), scope)
    statuses, headers, body = [], [], io.BytesIO()
    request = SimpleNamespace(wfile=body, send_response=statuses.append,
                              send_header=lambda k, v: headers.append((k, v)),
                              end_headers=lambda: None)
    for name in ("_reply", "_send_auto_account_cookie", "observe"):
        setattr(request, name, scope[name].__get__(request))
    request.observe()
    return statuses, headers, body.getvalue()


def test_runtime_metadata_exact_order_and_application_headers():
    for supplied, expected in [
        ({}, b'{"schema_version": 1, "commit": null, "manifest_sha256": null, "verified": false}'),
        ({"schema_version": 1, "commit": "a" * 40, "manifest_sha256": "b" * 64,
          "verified": True, "other": "fictional-extra"},
         ('{"schema_version": 1, "commit": "%s", "manifest_sha256": "%s", "verified": true}'
          % ("a" * 40, "b" * 64)).encode()),
    ]:
        statuses, headers, body = legacy_runtime_reply(supplied)
        assert statuses == [200]
        assert body == expected
        assert headers == [("Content-Type", "application/json; charset=utf-8"),
                           ("Content-Length", str(len(expected)))]


def test_private_runtime_transport_uses_existing_verified_read():
    source = (ROOT / "rust/userio-read-store/src/private_read_response_parts.rs").read_text()
    assert '"/v1/runtime"' in source
    assert "runtime_parts(" in source
    assert "serve_verified_raw_read(" in source
    assert "complete_without_refusal(raw_target)" in source
