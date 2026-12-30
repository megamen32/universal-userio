"""Extract the existing Python visitor plan without making any accounts.

Actual parser/host/cache/cookie methods and store branching execute against
only synthetic recorders. No real token generation/hash, user grant, actual
SQLite writes, environment, provider, or listener is used.
"""
import ast
from http.cookies import CookieError, SimpleCookie
import json
from pathlib import Path
import re
from threading import RLock
from types import SimpleNamespace
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/anonymous_visitor_plan.json"
DATA = json.loads(FIXTURE.read_text())
GENERATED = "G" * 43


def existing_http(config, headers, cookie, cached):
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler = next(node for node in tree.body
                   if isinstance(node, ast.FunctionDef) and node.name == "handler")
    assignment = next(node for node in handler.body if isinstance(node, ast.Assign)
                      and any(isinstance(t, ast.Name) and t.id == "auto_account_hosts"
                              for t in node.targets))
    klass = next(node for node in handler.body if isinstance(node, ast.ClassDef)
                 and node.name == "UserIOHandler")
    names = {"_request_hostname", "_auto_account_enabled", "_auto_account_principal"}
    methods = [node for node in klass.body if isinstance(node, ast.FunctionDef)
               and node.name in names]
    events = []
    principal = object()
    cached_principal = object()

    def mint(n):
        assert n == 32
        events.append("need_fresh_token")
        return GENERATED  # synthetic value, never actual randomness

    def lookup(token):
        events.append(("lookup_or_create", token))
        return principal, False  # no lookup or account creation occurs

    env = {
        "os": SimpleNamespace(environ={"USERIO_AUTO_ACCOUNT_HOSTS": config}),
        "urlparse": urlparse,
        "SimpleCookie": SimpleCookie,
        "CookieError": CookieError,
        "UserPrincipal": object,
        "re": re,
        "secrets": SimpleNamespace(token_urlsafe=mint),
        "service": SimpleNamespace(_store=SimpleNamespace(create_anonymous_visitor=lookup)),
        "auto_account_cookie_name": "userio_visitor",
        "auto_account_cookie_lifetime": 365 * 24 * 60 * 60,
    }
    exec(compile(ast.Module(body=[assignment, *methods], type_ignores=[]),
                 "<existing visitor reference>", "exec"), env)

    class Recorder:
        def _session_cookie(self, name, value, *, max_age, path):
            assert name == "userio_visitor" and value == GENERATED
            assert max_age == 365 * 24 * 60 * 60 and path == "/"
            events.append("new_cookie_metadata")
            return "synthetic-cookie-placeholder"

    for name in names:
        setattr(Recorder, name, env[name])
    recorder = Recorder()
    # Existing headers.get selects its first value; candidate checks
    # multiplicity and deliberately denies ambiguity instead.
    recorder.headers = {"Host": headers[0] if headers else "", "Cookie": cookie}
    if cached:
        recorder._auto_account_principal_value = cached_principal
    enabled = recorder._auto_account_enabled()
    result = recorder._auto_account_principal()
    if result is None:
        assert not events
        step = "DisabledByHost"
    elif result is cached_principal:
        assert not events
        step = "ReuseRequestCache"
    elif events and events[0] == "need_fresh_token":
        assert events == ["need_fresh_token", "new_cookie_metadata",
                          ("lookup_or_create", GENERATED)]
        step = "NeedFreshOpaqueToken"
    else:
        assert len(events) == 1 and events[0][0] == "lookup_or_create"
        step = "LookupUsingValidCookie"
    return enabled, step


def test_actual_legacy_host_parsing_and_explicit_conservative_denials():
    for case in DATA["host_cases"]:
        enabled, _ = existing_http(case["config"], case["headers"], "", False)
        assert enabled == case["legacy_enabled"], case["name"]
        # The candidate only admits supported valid normal Host authorities;
        # permissive malformed URL or duplicated Host cases are explicit
        # intentional refusals, never additional grants.
        if case["allowed"]:
            assert enabled, case["name"]


def test_actual_cookie_cache_and_host_gate_reference():
    for case in DATA["request_cases"]:
        enabled, step = existing_http(
            case["config"], case["headers"], case["cookie"], case["cached"]
        )
        cookie = SimpleCookie()
        cookie.load(case["cookie"])
        morsel = cookie.get("userio_visitor")
        assert (morsel.value if morsel else None) == case["decoded"], case["name"]
        assert step == case["step"], case["name"]
        assert enabled or step == "DisabledByHost"


def existing_store(token, outcome):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    klass = next(node for node in tree.body if isinstance(node, ast.ClassDef)
                 and node.name == "SQLiteUserIOStore")
    method = next(node for node in klass.body if isinstance(node, ast.FunctionDef)
                  and node.name == "create_anonymous_visitor")
    events = []

    class Recorder:
        def __enter__(self):
            return self

        def __exit__(self, *_args):
            return False

        def execute(self, query, _parameters):
            sql = " ".join(query.split())
            if sql.startswith("SELECT u.id,u.username,u.role FROM visitor_sessions"):
                events.append("lookup")
                if outcome == "unavailable":
                    raise RuntimeError("synthetic unavailable")
                row = {"id": "fixture-user", "username": "fixture-guest", "role": "user"}
                return SimpleNamespace(fetchone=lambda: row if outcome == "existing" else None)
            if sql.startswith("UPDATE visitor_sessions SET last_seen"):
                events.append("refresh")
            elif sql.startswith("INSERT INTO users"):
                assert "'anonymous'" in sql
                events.append("plan_anonymous_insert")
            elif sql.startswith("INSERT INTO visitor_sessions"):
                events.append("plan_session_insert")
            else:
                raise AssertionError("unexpected existing store action")

    env = {
        "re": re,
        "time": SimpleNamespace(time=lambda: 1.0),
        "uuid": SimpleNamespace(uuid4=lambda: SimpleNamespace(hex="0" * 32)),
        "secrets": SimpleNamespace(token_bytes=lambda n: bytes(n)),
        "_ITERATIONS": 1,
        "UserPrincipal": lambda *args: args,  # inert fictional tuple, no principal
    }
    # Defer the return annotation; Python evaluates it at definition time.
    method.returns = None
    exec(compile(ast.Module(body=[method], type_ignores=[]),
                 "<existing visitor store reference>", "exec"), env)
    store = SimpleNamespace(
        _lock=RLock(), _connection=Recorder(),
        _token_hash=lambda _value: "fictional-digest-not-derived-from-token",
    )
    try:
        _principal, created = env["create_anonymous_visitor"](store, token)
    except ValueError:
        assert not events
        return False, events
    except RuntimeError:
        assert outcome == "unavailable"
        return True, events
    assert created == (outcome == "missing")
    return True, events


def test_actual_store_token_validation_and_effect_order_reference():
    for case in DATA["store_tokens"]:
        valid, events = existing_store(case["value"], "existing")
        assert valid == case["valid"], case["name"]
        assert events == (["lookup", "refresh"] if valid else [])
    token = "A" * 43
    assert existing_store(token, "existing") == (True, ["lookup", "refresh"])
    assert existing_store(token, "missing") == (
        True, ["lookup", "plan_anonymous_insert", "plan_session_insert"]
    )
    assert existing_store(token, "unavailable") == (True, ["lookup"])
