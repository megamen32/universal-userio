"""Actual legacy discovery/error response serialization, no listener or effects."""
import ast
import io
import json
from pathlib import Path
from types import MethodType, SimpleNamespace

from universal_userio.oauth import OAuthError, OAuthProvider

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/oauth_public_response.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    names = {"_reply", "_oauth_error", "_mcp_unauthorized"}
    methods = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name in names]
    assert len(methods) == len(names)
    scope = {"json": json, "OAuthError": OAuthError}
    exec(compile(ast.Module(body=methods, type_ignores=[]),
                 "<legacy response methods>", "exec"), scope)

    def capture(base, invoke):
        out = SimpleNamespace(headers=[], status=None, wfile=io.BytesIO())
        out.send_response = lambda status: setattr(out, "status", status)
        out.send_header = lambda name, value: out.headers.append([name, value])
        out._send_auto_account_cookie = lambda: None
        out.end_headers = lambda: None
        out._base_url = lambda: base
        for name in names:
            setattr(out, name, MethodType(scope[name], out))
        invoke(out)
        return dict(status=out.status, headers=out.headers,
                    body=out.wfile.getvalue().decode("utf-8"))

    cases = []
    for base in ["http://localhost:1234", "https://Example.invalid:9443", "http://[::1]:8080"]:
        for kind, invoke in [
            ("resource", lambda out: out._reply(200, OAuthProvider.protected_resource_metadata(base))),
            ("server", lambda out: out._reply(200, OAuthProvider.authorization_server_metadata(base))),
            ("mcp", lambda out: out._mcp_unauthorized()),
        ]:
            cases.append(dict(kind=kind, base=base, **capture(base, invoke)))
    for error in [
        OAuthError("invalid_scope", "only the userio scope is available"),
        OAuthError("invalid_client", "client authentication failed", 401),
        OAuthError("invalid_request", "Синтетическое описание é\n\t\"quote\" \u0001"),
    ]:
        cases.append(dict(kind="error", error=error.error, description=error.description,
                          **capture("", lambda out: out._oauth_error(error))))
    return cases


def test_exact_legacy_oauth_application_response_bytes():
    assert json.loads(FIXTURE.read_text()) == reference()


if __name__ == "__main__":
    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
