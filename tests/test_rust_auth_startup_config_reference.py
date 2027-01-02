"""Synthetic reference for the existing startup mapping, never process environment."""
import ast
from pathlib import Path
from types import SimpleNamespace
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
SERVICE = "USERIO_API_TOKEN"
PROXY = "USERIO_TRUSTED_PROXY_TOKEN"
VISITORS = "USERIO_AUTO_ACCOUNT_HOSTS"


def test_legacy_actual_startup_selection_on_fictional_values():
    runtime = ast.parse((ROOT / "src/universal_userio/runtime.py").read_text())
    required = next(n for n in runtime.body if isinstance(n, ast.FunctionDef) and n.name == "_required")
    scope = {"Mapping": Mapping}
    exec(compile(ast.Module(body=[required], type_ignores=[]), "<legacy-required>", "exec"), scope)
    main = next(n for n in runtime.body if isinstance(n, ast.FunctionDef) and n.name == "main")
    token = next(n.value for n in ast.walk(main) if isinstance(n, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "token" for t in n.targets))
    proxy = next(n.value for n in ast.walk(main) if isinstance(n, ast.keyword)
                 and n.arg == "trusted_proxy_token")

    for fixture in ({}, {SERVICE: ""}, {SERVICE: " \x1c "}):
        try:
            eval(compile(ast.Expression(token), "<legacy-token>", "eval"),
                 {**scope, "environment": fixture})
        except ValueError:
            pass
        else:
            raise AssertionError("legacy service token is required")
    fixture = {SERVICE: " fictional-service ", PROXY: " fictional-proxy "}
    assert eval(compile(ast.Expression(token), "<legacy-token>", "eval"),
                {**scope, "environment": fixture}) == "fictional-service"
    assert eval(compile(ast.Expression(proxy), "<legacy-proxy>", "eval"),
                {"environment": fixture}) == " fictional-proxy "
    assert eval(compile(ast.Expression(proxy), "<legacy-proxy>", "eval"),
                {"environment": {}}) == ""

    http = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    hosts = next(n.value for n in ast.walk(http) if isinstance(n, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "auto_account_hosts" for t in n.targets))
    mock_os = SimpleNamespace(environ={VISITORS: " Fictional.Invalid., SECOND.invalid , "})
    assert eval(compile(ast.Expression(hosts), "<legacy-hosts>", "eval"),
                {"os": mock_os}) == {"fictional.invalid", "second.invalid"}
    assert eval(compile(ast.Expression(hosts), "<legacy-hosts>", "eval"),
                {"os": SimpleNamespace(environ={})}) == set()


def test_native_selection_is_private_and_never_grants_authority():
    source = (ROOT / "rust/userio-read-store/src/auth_startup_config.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert all(name in production for name in (SERVICE, PROXY, VISITORS))
    assert "AuthStartupError::RequiredService" in production
    assert "text(select(SERVICE)?)?" in production
    assert "text(select(PROXY)?)?" in production
    assert "text(select(VISITORS)?)?" in production
    assert "configured_service_match(authorization, &self.service)" in production
    assert "trusted_proxy_match(route, marker, presented, &self.proxy)" in production
    assert "AutoAccountHosts::from_explicit_config" in production
    assert "std::env::vars" not in production
    code = "\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
    assert "pub fn " not in code and "pub struct " not in code
