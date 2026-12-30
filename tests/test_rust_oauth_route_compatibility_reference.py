"""Offline compatibility witnesses for legacy OAuth response plumbing.

This deliberately excludes registration, authentication, authorization code
issuance/redemption, refresh rotation, redirects over the network, session
writing and route activation. The existing verified provider must still
supply any successful authorized callback; these are not grant tests.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qsl, urlsplit

from universal_userio.oauth import OAuthError, OAuthProvider

ROOT = Path(__file__).resolve().parents[1]
HTTP = ROOT / "src/universal_userio/http_api.py"


def method(name):
    tree = ast.parse(HTTP.read_text())
    matches = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == name]
    assert len(matches) == 1
    return matches[0]


def extracted_function(name, namespace):
    node = method(name)
    scope = dict(namespace)
    exec(compile(ast.Module(body=[node], type_ignores=[]),
                 "<legacy response function>", "exec"), scope)
    return scope[name]


def response_recorder():
    calls = []
    recorder = SimpleNamespace(
        _reply=lambda status, body, headers=None: calls.append((status, body, headers)),
        _base_url=lambda: "https://fixture.invalid",
    )
    oauth_error = extracted_function("_oauth_error", {"OAuthError": OAuthError})
    recorder._oauth_error = lambda error: oauth_error(recorder, error)
    return recorder, calls


def test_callback_query_preserves_order_duplicates_blank_and_utf8():
    # The callback builder is not a redirect validator. Invoke it only on a
    # syntactically valid fictional URI and purely inspect the returned string.
    uri = "https://fixture.invalid/callback?kept=first&blank=&kept=second&encoded=%2B"
    assert OAuthProvider._valid_redirect_uri(uri)
    for state in ("", "fictional state-é"):
        location = OAuthProvider._redirect(uri, code="fictional-result", state=state)
        parsed = urlsplit(location)
        assert (parsed.scheme, parsed.netloc, parsed.path, parsed.fragment) == (
            "https", "fixture.invalid", "/callback", "",
        )
        expected = [("kept", "first"), ("blank", ""), ("kept", "second"),
                    ("encoded", "+"), ("code", "fictional-result")]
        if state:
            expected.append(("state", state))
        assert parse_qsl(parsed.query, keep_blank_values=True) == expected
        assert parsed.query.startswith("kept=first&blank=&kept=second&encoded=%2B&code=")
        assert ("state=fictional+state-%C3%A9" in parsed.query) == bool(state)


def test_discovery_and_protocol_error_response_contracts():
    base = "https://fixture.invalid/prefix"
    assert OAuthProvider.protected_resource_metadata(base) == {
        "resource": base + "/mcp", "authorization_servers": [base],
    }
    assert OAuthProvider.authorization_server_metadata(base) == {
        "issuer": base, "authorization_endpoint": base + "/authorize",
        "token_endpoint": base + "/token", "registration_endpoint": base + "/register",
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "response_types_supported": ["code"], "code_challenge_methods_supported": ["S256"],
    }
    recorder, calls = response_recorder()
    for error, description, status in (
        ("invalid_client", "fictional client rejection", 401),
        ("invalid_request", "fictional request rejection", 400),
        ("invalid_grant", "fictional grant rejection", 400),
    ):
        recorder._oauth_error(OAuthError(error, description, status))
        assert calls[-1] == (
            status, {"error": error, "error_description": description},
            {"WWW-Authenticate": 'Basic realm="token"'} if status == 401 else None,
        )
    mcp = extracted_function("_mcp_unauthorized", {})
    mcp(recorder)
    assert calls[-1] == (401, {"error": "unauthorized"}, {
        "WWW-Authenticate": 'Bearer resource_metadata="https://fixture.invalid/.well-known/oauth-protected-resource"',
    })


def route(method_name, variable, path, namespace):
    """Compile exactly one existing dispatch branch, never the outer handler."""
    original = method(method_name)
    predicate = f"{variable} == {path!r}"
    branch, = [node for node in original.body if isinstance(node, ast.If)
               and ast.unparse(node.test) == predicate]
    # The branch must terminate explicitly; no unrelated route can be reached.
    assert isinstance(branch.body[-1], ast.Return)
    fn = ast.parse(f"def branch(self, {variable}, query):\n    pass").body[0]
    fn.body = [branch, ast.parse("raise AssertionError('unexpected fallthrough')").body[0]]
    scope = dict(namespace)
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[])),
                 "<legacy route response branch>", "exec"), scope)
    return scope["branch"]


def test_oauth_http_error_branches_are_terminal_without_effects():
    recorder, calls = response_recorder()
    # Deliberately refuse the delegated work. Success paths would need actual
    # authorization/issuance and are outside this non-authority reference.
    def refuse(*args):
        raise OAuthError("invalid_request", "fictional delegate rejection", 400)

    def unexpected_effect(*args, **kwargs):
        raise AssertionError("an error branch attempted a success effect")

    oauth = SimpleNamespace(register=refuse, token=refuse, authorize=refuse,
                            authorize_request=refuse, authorization_form=unexpected_effect)
    recorder._html = unexpected_effect
    recorder._redirect = unexpected_effect
    recorder._json = lambda: {}
    recorder._form = lambda: {}
    recorder._basic_client = lambda: None
    recorder._oauth_session = lambda: None
    from urllib.parse import urlencode
    namespace = {"oauth": oauth, "OAuthError": OAuthError, "json": json, "urlencode": urlencode}
    for path in ("/register", "/token", "/authorize"):
        route("do_POST", "path", path, namespace)(recorder, path, {})
        assert calls[-1] == (400, {"error": "invalid_request",
                                  "error_description": "fictional delegate rejection"}, None)
    route("do_GET", "requested_path", "/authorize", namespace)(recorder, "/authorize", {})
    assert calls[-1] == (400, {"error": "invalid_request",
                              "error_description": "fictional delegate rejection"}, None)
    assert len(calls) == 4


def test_discovery_http_route_delegates_exact_metadata_and_returns():
    recorder, calls = response_recorder()
    namespace = {"oauth": OAuthProvider(None)}
    for path, expected in (
        ("/.well-known/oauth-protected-resource",
         OAuthProvider.protected_resource_metadata(recorder._base_url())),
        ("/.well-known/oauth-authorization-server",
         OAuthProvider.authorization_server_metadata(recorder._base_url())),
    ):
        route("do_GET", "requested_path", path, namespace)(recorder, path, {})
        assert calls[-1] == (200, expected, None)
    assert len(calls) == 2
