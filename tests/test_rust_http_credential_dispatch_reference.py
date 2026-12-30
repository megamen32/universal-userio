"""Existing private HTTP dispatch order on fictional inputs, never a live request."""
import ast
import hmac
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]


def test_legacy_actual_lazy_stage_order_on_fictional_inputs():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "_principal")
    calls = []
    configured = SimpleNamespace(user_id="fictional-owner", username="owner", role="owner")
    stored = SimpleNamespace(user_id="fictional-stored", username="stored", role="user", read_only=True)
    web = SimpleNamespace(user_id="fictional-web", username="web", role="user")
    def owner():
        calls.append("configured")
        return configured
    def bearer(value):
        calls.append("stored")
        return stored if value == "fictional-stored" else None
    class UserPrincipal:
        pass
    scope = {
        "token": "fictional-service", "trusted_proxy_token": "", "hmac": hmac,
        "UserPrincipal": UserPrincipal,
        "service": SimpleNamespace(_store=SimpleNamespace(owner=owner, authenticate_token=bearer)),
    }
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy-dispatch>", "exec"), scope)
    def observe(authorization, cookie, visitor=None):
        calls.clear()
        def web_session(_):
            calls.append("web")
            return cookie
        def visitor_stage():
            calls.append("visitor")
            return visitor
        handler = SimpleNamespace(
            headers={"Authorization": authorization},
            _cookie_principal=web_session,
            _auto_account_principal=visitor_stage,
        )
        result = scope["_principal"](handler, allow_proxy=False)
        return result, list(calls)

    assert observe("Bearer fictional-service", web) == (configured, ["configured"])
    assert observe("Bearer fictional-stored", web) == (stored, ["stored"])
    assert observe("Bearer fictional-foreign", web) == (web, ["stored", "web"])
    assert observe("", None) == (None, ["web", "visitor"])


def test_native_dispatch_uses_existing_stages_without_admitting_owner():
    production = (ROOT / "rust/userio-read-store/src/http_credential_dispatch.rs").read_text()
    assert "impl<'s> VerifiedPrincipalStages for CredentialStages" in production
    assert ".match_service(presented)" in production
    assert "match_stored_bearer(&self.store.connection, presented, self.now)" in production
    assert ".resolve_web_session_stage(self.credentials.cookie_headers(), self.now)" in production
    assert "HttpCredentialError::VisitorUnavailable" in production
    assert "HttpCredentialError::ProxyUnavailable" in production
    assert "proxy_route != Some(ProxyRouteEligibility::Denied)" in production
    assert "RequestCredentialSelection::from_headers(headers)" in production
    code = "\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
    assert "pub fn " not in code and "pub struct " not in code
