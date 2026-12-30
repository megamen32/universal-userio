"""Actual legacy configured bearer/proxy stages with fictional header facts."""
import ast
import hmac
import json
from email.message import Message
from pathlib import Path
from types import SimpleNamespace

from universal_userio.contracts import UserPrincipal

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/configured_auth_match.json"


def principal_method(case):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    method, = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "_principal"]
    # Actual legacy method in a fixture with all intermediate stages declining.
    # No authentication, persisted users or actual credentials are used.
    owner = UserPrincipal("fictional-owner", "fictional-user", "owner", service_account=True)
    store = SimpleNamespace(owner=lambda: owner, authenticate_token=lambda _: None)
    scope = {
        "UserPrincipal": UserPrincipal, "hmac": hmac,
        "token": case["service_token"], "trusted_proxy_token": case["proxy_token"],
        "service": SimpleNamespace(_store=store),
    }
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<actual legacy principal>", "exec"), scope)
    return scope["_principal"]


def test_configured_auth_match_reference():
    for case in json.loads(FIXTURE.read_text()):
        headers = Message()
        headers["Authorization"] = case["authorization"]
        if case["marker"] is not None:
            headers["X-UserIO-Authenticated"] = case["marker"]
        headers["X-UserIO-Proxy-Token"] = case["proxy_header"]
        handler = SimpleNamespace(
            headers=headers, _cookie_principal=lambda _: None, _auto_account_principal=lambda: None,
        )
        try:
            principal = principal_method(case)(handler, allow_proxy=case["route_allowed"])
        except TypeError:
            observed = "comparison_unavailable"
        else:
            observed = "none" if principal is None else "service" if principal.service_account else "proxy"
            if principal is not None:
                assert principal.user_id == "fictional-owner"
                assert not principal.read_only and principal.messenger_accounts is None
                assert not principal.meeting_recorder and principal.messenger_grants is None
                assert principal.token_id is None
        assert observed == case["expected"], case["name"]
