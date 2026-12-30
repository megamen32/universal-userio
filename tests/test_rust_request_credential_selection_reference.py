"""Actual stdlib parsed header values and legacy selection, no auth effects."""
import ast
import hmac
import http.client
from http.cookies import CookieError, SimpleCookie
from io import BytesIO
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[1]


def observe(raw, configured="test-token"):
    headers = http.client.parse_headers(BytesIO(raw + b"\r\n"))
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    names = {"_principal", "_cookie_principal"}
    methods = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name in names]
    assert len(methods) == 2
    calls = []

    class StopBeforeVerification(Exception):
        pass

    def stop(name, value=None):
        calls.append((name, value))
        raise StopBeforeVerification

    store = SimpleNamespace(
        owner=lambda: stop("configured"),
        authenticate_token=lambda token: stop("stored", token),
        oauth_session_user=lambda cookie: stop("web", cookie),
    )
    scope = {
        "hmac": hmac, "SimpleCookie": SimpleCookie, "CookieError": CookieError,
        "UserPrincipal": object, "service": SimpleNamespace(_store=store),
        "token": configured, "trusted_proxy_token": "fictional-unresolved-proxy",
    }
    exec(compile(ast.Module(body=methods,type_ignores=[]), "<unchanged legacy header selection>", "exec"),scope)
    req = SimpleNamespace(headers=headers,_auto_account_principal=lambda:stop("visitor"))
    req._cookie_principal=scope["_cookie_principal"].__get__(req)
    try:
        # Fixed denied internal route context, never determined by headers.
        scope["_principal"](req,allow_proxy=False)
    except StopBeforeVerification:
        pass
    return headers, calls


def test_actual_legacy_header_prefix_trim_and_lazy_cookie_stage():
    cookie = b"fictional_" + b"x"*33
    for raw, expected in [
        (b"aUtHoRiZaTiOn: Bearer test-token\r\n", ("configured", None)),
        (b"Authorization: Bearer  fictional-stored  \r\n", ("stored", "fictional-stored")),
        (b"Authorization: Bearer \x1cfictional-stored\x1f\r\n", ("stored", "fictional-stored")),
        (b"Authorization: Bearer \r\n", ("stored", "")),
        (b"Authorization: bearer fictional-stored\r\n", ("visitor", None)),
        (b"Authorization: Bearer\tfictional-stored\r\n", ("visitor", None)),
        (b"", ("visitor", None)),
        (b"cOoKiE: theme=day; userio_web_session="+cookie+b"\r\n", ("web", cookie.decode())),
        (b"Authorization: Bearer test-token\r\nCookie: invalid\r\n",
         ("configured", None)),
        (b"Authorization: Bearer fictional-stored\r\nCookie: invalid\r\n",
         ("stored", "fictional-stored")),
    ]:
        _, calls = observe(raw)
        assert calls == [expected]
    # Non-ASCII configured comparison error occurs before stored or web
    # selection; empty configuration skips that comparison, retaining strip.
    with pytest.raises(TypeError):
        observe(b"Authorization: Bearer \x85fictional-stored\x85\r\n")
    _, calls=observe(b"Authorization: Bearer \x85fictional-stored\x85\r\n",configured="")
    assert calls==[("stored","fictional-stored")]


def test_legacy_repeated_fields_are_first_value_but_candidate_refuses_ambiguity():
    cookie = b"fictional_" + b"x"*33
    headers,calls=observe(
        b"Authorization: Bearer test-token\r\n"
        b"AUTHORIZATION: Bearer fictional-other\r\n"
        b"Cookie: userio_web_session="+cookie+b"\r\n")
    assert len(headers.get_all("Authorization"))==2
    assert calls==[("configured",None)]
    headers,calls=observe(b"Cookie: userio_web_session="+cookie+b"\r\nCookie: theme=night\r\n")
    assert len(headers.get_all("Cookie"))==2
    assert calls==[("web",cookie.decode())]
    # Deliberately narrower Rust selection (not claimed exact duplicate parity)
    # is pinned by its source-only tests; existing cookie parser refuses repeats.
    raw_source=(ROOT/"rust/userio-read-store/src/request_credential_selection.rs").read_text()
    assert "AmbiguousAuthorization" in raw_source
    assert "eq_ignore_ascii_case" in raw_source
    fixture_source=(ROOT/"rust/userio-read-store/src/principal_verified_stage_tests.rs").read_text()
    assert "raw_header_selection_drives_existing_lazy_stages_without_route_inference" in fixture_source
    assert "use crate::request_credential_selection::{HeaderSelectionError, RequestCredentialSelection}" in fixture_source
    library=(ROOT/"rust/userio-read-store/src/lib.rs").read_text()
    assert "#[allow(dead_code)]\nmod request_credential_selection;" in library
    production=raw_source.split("#[test]",1)[0]
    assert "pub fn " not in production and "pub struct " not in production
    code="\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
    _,calls=observe(b"X-UserIO-Authenticated: 1\r\nX-UserIO-Proxy-Token: fictional-unresolved-proxy\r\n")
    assert calls==[("visitor",None)]
