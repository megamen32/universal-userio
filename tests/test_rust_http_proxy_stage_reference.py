"""Existing HTTP proxy stage on fictional inputs, never a live request."""
import ast
import hmac
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]


def test_actual_legacy_proxy_requires_route_marker_and_exact_value():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "_principal")
    callers = [n for n in ast.walk(tree) if isinstance(n, ast.Call)
               and isinstance(n.func, ast.Attribute) and n.func.attr == "_principal"
               and any(k.arg == "allow_proxy" for k in n.keywords)]
    assert callers
    class UserPrincipal:
        def __init__(self, user_id, username, role):
            self.user_id, self.username, self.role = user_id, username, role
    calls = []
    def owner():
        calls.append("owner")
        return UserPrincipal("fictional-owner", "owner", "owner")
    scope = {
        "token": "fictional-service", "trusted_proxy_token": "fictional-proxy", "hmac": hmac,
        "UserPrincipal": UserPrincipal,
        "service": SimpleNamespace(_store=SimpleNamespace(owner=owner, authenticate_token=lambda _: None)),
    }
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy-proxy>", "exec"), scope)
    def observe(allowed, marker, token):
        calls.clear()
        handler = SimpleNamespace(
            headers={"X-UserIO-Authenticated": marker, "X-UserIO-Proxy-Token": token},
            _cookie_principal=lambda _: None,
            _auto_account_principal=lambda: None,
        )
        result = scope["_principal"](handler, allow_proxy=allowed)
        return (None if result is None else result.user_id), list(calls)

    assert observe(True, "1", "fictional-proxy") == ("fictional-owner", ["owner"])
    assert observe(False, "1", "fictional-proxy") == (None, [])
    assert observe(True, "0", "fictional-proxy") == (None, [])
    assert observe(True, "1", "fictional-foreign") == (None, [])


def test_native_proxy_returns_existing_match_not_admission():
    source = (ROOT / "rust/userio-read-store/src/http_credential_dispatch.rs").read_text()
    assert "let Some(route) = self.proxy_route else" in source
    assert "route != ProxyRouteEligibility::Allowed || !self.policy.proxy_configured()" in source
    assert "self.proxy_markers.len() > 1" in source and "self.proxy_tokens.len() > 1" in source
    assert ".match_proxy(" in source and "matched.map(ObservedHttpCredential::Proxy)" in source
    assert "proxy_route != Some(ProxyRouteEligibility::Denied)" in source
    code = "\n".join(line for line in source.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
