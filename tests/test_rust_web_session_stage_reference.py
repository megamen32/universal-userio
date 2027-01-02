"""Exact legacy cookie handler/session lookup on fictional query-only metadata.

No live store, credential generation, account creation, public endpoint,
provider or network. The Rust fixture uses the same maintained parser and hash
primitive; this reference only executes unchanged Python reads.
"""
import ast
import hashlib
import sqlite3
from http.cookies import CookieError, SimpleCookie
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

from universal_userio.contracts import UserPrincipal

ROOT = Path(__file__).resolve().parents[1]
FICTIONAL = "fictional_" + "x" * 33

# Independent fictional subset of the initialized Python auth schema.
# Create this before making each connection read-only; runtime startup
# migrations (including the legacy named-token column) run before lookup.
STORED_TOKEN_LOOKUP_SCHEMA = """
    CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
        revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,
        name TEXT NOT NULL DEFAULT '',account_refs TEXT,hidden_chats TEXT,oauth_client_id TEXT,oauth_connection_id TEXT);
    CREATE TABLE oauth_connections(id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER,hidden_chats TEXT);
"""


def method(tree, name):
    return next(node for node in ast.walk(tree)
                if isinstance(node, ast.FunctionDef) and node.name == name)


def setup(connection, scenario="normal"):
    connection.row_factory = sqlite3.Row
    clock = SimpleNamespace(time=lambda: 20.999)
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    digest = method(store_tree, "_token_hash")
    digest.decorator_list = []
    lookup = method(store_tree, "oauth_session_user")
    namespace = {"hashlib": hashlib, "UserPrincipal": UserPrincipal, "time": clock}
    exec(compile(ast.Module(body=[digest, lookup], type_ignores=[]), "<unchanged legacy store>", "exec"),
         namespace)
    connection.executescript("""
        CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
        CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL,source_token_id TEXT);
        INSERT INTO users VALUES ('fictional-user','fictional-name','owner');
    """)
    connection.execute("INSERT INTO oauth_sessions VALUES (?, 'fictional-user', 21.0,NULL)",
                       (namespace["_token_hash"](FICTIONAL),))
    if scenario == "changed":
        connection.execute("UPDATE users SET role='user',username='fictional-renamed'")
    if scenario == "revoked":
        connection.execute("DELETE FROM oauth_sessions")
    if scenario == "orphan":
        connection.execute("DELETE FROM users")
    connection.commit()
    connection.execute("PRAGMA query_only=ON")
    store = SimpleNamespace(_connection=connection, _lock=RLock(), _token_hash=namespace["_token_hash"])
    store.oauth_session_user = namespace["oauth_session_user"].__get__(store)
    http_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler = method(http_tree, "_cookie_principal")
    context = {"SimpleCookie": SimpleCookie, "CookieError": CookieError,
               "UserPrincipal": UserPrincipal, "service": SimpleNamespace(_store=store)}
    exec(compile(ast.Module(body=[handler], type_ignores=[]), "<unchanged legacy handler>", "exec"), context)

    def principal(header=None):
        headers = {} if header is None else {"Cookie": header}
        return context["_cookie_principal"](SimpleNamespace(headers=headers), "userio_web_session")
    return principal, clock


def test_actual_hash_cookie_join_and_current_role():
    for scenario, expected in [
        ("normal", UserPrincipal("fictional-user", "fictional-name", "owner")),
        ("changed", UserPrincipal("fictional-user", "fictional-renamed", "user")),
    ]:
        with sqlite3.connect(":memory:") as connection:
            principal, clock = setup(connection, scenario)
            assert principal("userio_web_session=" + FICTIONAL) == expected
            assert principal('theme=day; userio_web_session="' + FICTIONAL + '"') == expected
            assert not expected.service_account and not expected.read_only
            assert principal() is None
            assert principal("theme=day") is None
            assert principal("userio_web_session=invalid") is None
            assert principal("userio_web_session=" + "y" * 43) is None
            clock.time = lambda: 21.0
            assert principal("userio_web_session=" + FICTIONAL) is None


def test_actual_revoked_and_orphan_join_do_not_match():
    for scenario in ("revoked", "orphan"):
        with sqlite3.connect(":memory:") as connection:
            principal, _ = setup(connection, scenario)
            assert principal("userio_web_session=" + FICTIONAL) is None
    source = (ROOT / "rust/userio-read-store/src/web_session_stage_fixture.rs").read_text()
    assert "Connection::open_in_memory()" in source and "PRAGMA query_only=ON" in source
    production = (ROOT / "rust/userio-read-store/src/web_session_projection.rs").read_text().split("#[cfg(test)]", 1)[0]
    assert "s.expires_at>?" in production and "VerifiedWebSessionMatch {" in production
    assert "select_web_session_digest(headers)" in production
    assert "observe_session as observe_fixture_session" in source
    assert "opened.store().observe_web_session(" in source
    assert "pub " not in source and "pub(crate)" not in source


def test_same_readonly_fixture_connection_both_legacy_verifiers(tmp_path):
    # Both actual legacy verifier methods use one already-opened read-only
    # SQLite connection containing fictional rows only. No account creation,
    # session issuance, runtime setup, write during lookup or authority grant.
    path = tmp_path / "fictional.sqlite"
    with sqlite3.connect(path) as seed:
        seed.executescript(STORED_TOKEN_LOOKUP_SCHEMA)
        seed.executescript("""
            CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
            CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL,source_token_id TEXT);

            INSERT INTO users VALUES ('fictional-session-user','fixture-session','owner'),
                                     ('fictional-stored-user','fixture-stored','user');
        """)
        seed.execute("INSERT INTO oauth_sessions VALUES (?, 'fictional-session-user',21.0,NULL)",
                     (hashlib.sha256(FICTIONAL.encode()).digest(),))
        seed.execute("INSERT INTO api_tokens (id,user_id,token_hash,kind,token_type,expires_at,scope)"
                     " VALUES ('fictional-restricted','fictional-stored-user',?,'personal','access',21.0,'read_only')",
                     (hashlib.sha256(b"fictional-stored-only").digest(),))
        # A legacy scoped-NULL named token and an unnamed login share the
        # same fictional owner role, but only the former is delegated.
        seed.execute("INSERT INTO api_tokens (id,user_id,token_hash,kind,token_type,expires_at,name)"
                     " VALUES ('fictional-named','fictional-session-user',?,'personal','access',21.0,'fixture-name')",
                     (hashlib.sha256(b"fictional-legacy-named").digest(),))
        seed.execute("INSERT INTO api_tokens (id,user_id,token_hash,kind,token_type,expires_at)"
                     " VALUES ('fictional-unnamed','fictional-session-user',?,'personal','access',21.0)",
                     (hashlib.sha256(b"fictional-legacy-unnamed").digest(),))
    seed.close()
    before = path.read_bytes()
    connection = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    try:
        connection.row_factory = sqlite3.Row
        clock = SimpleNamespace(time=lambda: 20.999)
        tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
        names = ["_token_hash", "_authenticate_token", "authenticate_token", "oauth_session_user"]
        functions = [method(tree, name) for name in names]
        functions[0].decorator_list = []
        import json
        scope = {"hashlib": hashlib, "json": json, "UserPrincipal": UserPrincipal, "time": clock}
        exec(compile(ast.Module(body=functions, type_ignores=[]), "<unchanged legacy store>", "exec"), scope)
        store = SimpleNamespace(_connection=connection, _lock=RLock(), _token_hash=scope["_token_hash"])
        for name in names[1:]:
            setattr(store, name, scope[name].__get__(store))
        handler = method(ast.parse((ROOT / "src/universal_userio/http_api.py").read_text()), "_cookie_principal")
        http_scope = {"SimpleCookie": SimpleCookie, "CookieError": CookieError,
                      "UserPrincipal": UserPrincipal, "service": SimpleNamespace(_store=store)}
        exec(compile(ast.Module(body=[handler], type_ignores=[]), "<unchanged cookie selection>", "exec"), http_scope)
        req = SimpleNamespace(headers={"Cookie": 'theme=day; userio_web_session="' + FICTIONAL + '"'})
        observe_session = lambda: http_scope["_cookie_principal"](req, "userio_web_session")
        session = observe_session()
        assert session == UserPrincipal("fictional-session-user", "fixture-session", "owner")
        stored = store.authenticate_token("fictional-stored-only")
        assert stored == UserPrincipal("fictional-stored-user", "fixture-stored", "user",
                                       read_only=True, token_id="fictional-restricted", delegated_credential=True)
        assert store.authenticate_token("fictional-legacy-named") == UserPrincipal(
            "fictional-session-user", "fixture-session", "owner",
            token_id="fictional-named", delegated_credential=True)
        assert store.authenticate_token("fictional-legacy-unnamed") == UserPrincipal(
            "fictional-session-user", "fixture-session", "owner", token_id="fictional-unnamed")
        assert store.authenticate_token("fictional-restricted") is None
        clock.time = lambda: 21.0
        assert observe_session() is None
        assert store.authenticate_token("fictional-stored-only") is None
        assert store.authenticate_token("fictional-legacy-named") is None
        assert store.authenticate_token("fictional-legacy-unnamed") is None
        try:
            connection.execute("DELETE FROM oauth_sessions")
        except sqlite3.OperationalError:
            pass
        else:
            raise AssertionError("fictional connection was not read-only")
    finally:
        connection.close()
    assert path.read_bytes() == before


def test_three_actual_legacy_stages_share_one_readonly_database_and_stop_lazily():
    """Only real legacy lookup methods; the unresolved visitor is a sentinel."""
    import hmac
    import json
    import pytest
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    names = ["_token_hash", "_authenticate_token", "authenticate_token", "oauth_session_user", "owner"]
    functions = [method(tree, name) for name in names]
    functions[0].decorator_list = []
    clock = SimpleNamespace(time=lambda: 10.0)
    scope = {"hashlib": hashlib, "json": json, "UserPrincipal": UserPrincipal, "time": clock}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<unchanged legacy store>", "exec"), scope)
    http_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    class UnresolvedVisitor(Exception):
        pass
    service_token = "fictional-stage-service"
    stored_token = "fictional-stage-stored"

    for scenario in ("normal", "missing_owner", "missing_stored", "missing_web", "expired", "orphan"):
        with sqlite3.connect(":memory:") as connection:
            connection.row_factory = sqlite3.Row
            connection.executescript(STORED_TOKEN_LOOKUP_SCHEMA)
            connection.executescript("""
                CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
                CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);

                CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL,source_token_id TEXT);
                INSERT INTO users VALUES('fictional-service-owner','fixture-service','owner'),
                                        ('fictional-stored-user','fixture-stored','user'),
                                        ('fictional-session-user','fixture-session','owner');
                INSERT INTO settings VALUES('service_owner_user_id','fictional-service-owner');
                UPDATE users SET username='fixture-session-current',role='user' WHERE id='fictional-session-user';
            """)
            for ident, raw in [("fixture-overlap", service_token), ("fixture-stored", stored_token)]:
                connection.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope)"
                                   " VALUES(?,'fictional-stored-user',?,'personal','access','read_only')",
                                   (ident, scope["_token_hash"](raw)))
            connection.execute("INSERT INTO oauth_sessions VALUES(?,'fictional-session-user',11.0,NULL)",
                               (scope["_token_hash"](FICTIONAL),))
            alterations = {
                "missing_owner": "DELETE FROM settings",
                "missing_stored": "DROP TABLE api_tokens",
                "missing_web": "DROP TABLE oauth_sessions",
                "expired": "UPDATE oauth_sessions SET expires_at=10.0",
                "orphan": "DELETE FROM users WHERE id='fictional-session-user'",
            }
            if scenario != "normal":
                connection.execute(alterations[scenario])
            connection.commit()
            connection.execute("PRAGMA query_only=ON")
            store = SimpleNamespace(_connection=connection, _lock=RLock(), _token_hash=scope["_token_hash"])
            for name in names[1:]:
                setattr(store, name, scope[name].__get__(store))
            calls = []
            for name in ("owner", "authenticate_token", "oauth_session_user"):
                actual = getattr(store, name)
                def traced(*args, name=name, actual=actual):
                    calls.append(name)
                    return actual(*args)
                setattr(store, name, traced)
            http_scope = {"SimpleCookie": SimpleCookie, "CookieError": CookieError,
                          "UserPrincipal": UserPrincipal, "hmac": hmac, "token": service_token,
                          "trusted_proxy_token": "fictional-unresolved-proxy", "service": SimpleNamespace(_store=store)}
            methods = [method(http_tree, name) for name in ("_principal", "_cookie_principal")]
            exec(compile(ast.Module(body=methods, type_ignores=[]), "<unchanged legacy stages>", "exec"), http_scope)
            def visitor():
                calls.append("visitor")
                raise UnresolvedVisitor
            def observe(authorization=""):
                calls.clear()
                req = SimpleNamespace(
                    headers={"Authorization": authorization,
                             "Cookie": 'theme=day; userio_web_session="' + FICTIONAL + '"'},
                    _auto_account_principal=visitor,
                )
                req._cookie_principal = http_scope["_cookie_principal"].__get__(req)
                return http_scope["_principal"](req, allow_proxy=True)
            if scenario == "normal":
                assert observe("Bearer "+service_token) == UserPrincipal(
                    "fictional-service-owner", "fixture-service", "owner", service_account=True)
                assert calls == ["owner"]
                assert observe("Bearer  "+stored_token+"  ") == UserPrincipal(
                    "fictional-stored-user", "fixture-stored", "user", read_only=True, token_id="fixture-stored", delegated_credential=True)
                assert calls == ["authenticate_token"]
                assert observe("Bearer fictional-absent") == UserPrincipal(
                    "fictional-session-user", "fixture-session-current", "user")
                assert calls == ["authenticate_token", "oauth_session_user"]
                with pytest.raises(TypeError):
                    observe("Bearer fictional-é")
                assert calls == []
            elif scenario == "missing_owner":
                with pytest.raises(RuntimeError, match="owner user is not configured"):
                    observe("Bearer "+service_token)
                assert calls == ["owner"]
            elif scenario == "missing_stored":
                with pytest.raises(sqlite3.OperationalError):
                    observe("Bearer fictional-absent")
                assert calls == ["authenticate_token"]
            elif scenario == "missing_web":
                with pytest.raises(sqlite3.OperationalError):
                    observe("Bearer fictional-absent")
                assert calls == ["authenticate_token", "oauth_session_user"]
                assert observe("Bearer "+stored_token).read_only
                assert calls == ["authenticate_token"]
            else:
                with pytest.raises(UnresolvedVisitor):
                    observe("Bearer fictional-absent")
                assert calls == ["authenticate_token", "oauth_session_user", "visitor"]


def test_exact_legacy_disabled_visitor_can_reach_only_internal_proxy_gate():
    """Actual legacy read-only lookup and fallback, with visitor effects stopped."""
    import hmac
    import json
    import re
    import pytest
    from urllib.parse import urlparse
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "handler")
    assignment = next(node for node in handler.body if isinstance(node, ast.Assign)
                      and any(isinstance(t, ast.Name) and t.id == "auto_account_hosts" for t in node.targets))
    get = method(tree, "do_GET")
    # Independent immutable callsite observations: route flags are internally
    # supplied by the existing code, never derived from any request header.
    def internal_flag(target):
        nodes = [node for node in get.body if isinstance(node, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == target for t in node.targets)
                 and isinstance(node.value, ast.Call) and isinstance(node.value.func, ast.Attribute)
                 and node.value.func.attr == "_principal"]
        assert len(nodes) == 1
        keywords = {kw.arg: ast.literal_eval(kw.value) for kw in nodes[0].value.keywords}
        return nodes[0].lineno, keywords.get("allow_proxy", False)
    first, denied = internal_flag("restricted")
    last, allowed = internal_flag("principal")
    assert first < last and denied is False and allowed is True
    visitor = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/anonymous_visitor_plan.json").read_text())
    proxy = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/configured_auth_match.json").read_text())
    by_name = {c["name"]: c for c in visitor["host_cases"] + visitor["request_cases"]}
    proxy_by_name = {c["name"]: c for c in proxy}
    class UnresolvedEffect(Exception):
        pass
    calls = []
    def stop_effect(*args):
        calls.append("visitor-effect")
        raise UnresolvedEffect
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    names = ["_token_hash", "_authenticate_token", "authenticate_token", "oauth_session_user", "owner"]
    methods = [method(store_tree, n) for n in names]
    methods[0].decorator_list = []
    scope = {"hashlib": hashlib, "json": json, "UserPrincipal": UserPrincipal,
             "time": SimpleNamespace(time=lambda:10.0)}
    exec(compile(ast.Module(body=methods, type_ignores=[]), "<unchanged legacy reads>", "exec"), scope)
    with sqlite3.connect(":memory:") as connection:
        connection.row_factory = sqlite3.Row
        connection.executescript(STORED_TOKEN_LOOKUP_SCHEMA)
        connection.executescript("""
            CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
            CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL,source_token_id TEXT);

            INSERT INTO users VALUES('fictional-service-owner','fixture-service','owner');
            INSERT INTO settings VALUES('service_owner_user_id','fictional-service-owner');
        """)
        connection.execute("PRAGMA query_only=ON")
        store = SimpleNamespace(_connection=connection,_lock=RLock(),_token_hash=scope["_token_hash"],
                                create_anonymous_visitor=stop_effect)
        for name in names[1:]:
            setattr(store,name,scope[name].__get__(store))
        owner = store.owner
        def observed_owner():
            calls.append("owner")
            return owner()
        store.owner = observed_owner
        sentinel_cache = object()
        def observe(visitor_name, proxy_name, route):
            calls.clear()
            v, p = by_name[visitor_name], proxy_by_name[proxy_name]
            functions = [method(tree,n) for n in ("_request_hostname","_auto_account_enabled",
                "_auto_account_principal","_cookie_principal","_principal")]
            context = {"os":SimpleNamespace(environ={"USERIO_AUTO_ACCOUNT_HOSTS":v["config"]}),
                       "urlparse":urlparse,"SimpleCookie":SimpleCookie,"CookieError":CookieError,"re":re,
                       "UserPrincipal":UserPrincipal,"hmac":hmac,"token":"fictional-stage-service",
                       "trusted_proxy_token":p["proxy_token"],"service":SimpleNamespace(_store=store),
                       "auto_account_cookie_name":"userio_visitor","auto_account_cookie_lifetime":31536000,
                       "secrets":SimpleNamespace(token_urlsafe=stop_effect)}
            exec(compile(ast.Module(body=[assignment,*functions],type_ignores=[]),
                         "<unchanged legacy visitor and proxy>", "exec"),context)
            headers={"Host":v["headers"][0] if v["headers"] else "",
                     "Cookie":v.get("cookie",""),"X-UserIO-Proxy-Token":p["proxy_header"]}
            if p["marker"] is not None:
                headers["X-UserIO-Authenticated"]=p["marker"]
            req=SimpleNamespace(headers=headers)
            if v.get("cached",False):
                req._auto_account_principal_value=sentinel_cache
            for fn in functions:
                setattr(req,fn.name,context[fn.name].__get__(req))
            return req._principal(allow_proxy=route)
        for visit in ("default empty config","exact host not suffix","disabled host even cached"):
            assert observe(visit,"proxy exact",allowed)==UserPrincipal("fictional-service-owner","fixture-service","owner")
            assert calls==["owner"]
            assert observe(visit,"proxy exact",denied) is None
            assert calls==[]
        for proxy_case in ("proxy marker missing","proxy no trim","proxy configuration missing"):
            assert observe("default empty config",proxy_case,allowed) is None
            assert calls==[]
        with pytest.raises(TypeError):
            observe("default empty config","non ASCII proxy comparison unavailable",allowed)
        assert calls==[]
        # Every enabled legacy visitor branch stops before proxy, including
        # valid cookie and fresh-value prerequisites; cache is also earlier,
        # but our Rust test refuses to assert any actual cache authority.
        for visit in ("normalized explicit host","valid lower bound cookie","missing cookie","malformed port refused"):
            with pytest.raises(UnresolvedEffect):
                observe(visit,"proxy exact",allowed)
            assert calls==["visitor-effect"]
        assert observe("existing request cache","proxy exact",allowed) is sentinel_cache
        assert calls==[]


def test_private_web_session_stage_preserves_refusal_and_no_match():
    source = (ROOT / "rust/userio-read-store/src/web_session_projection.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    stage = production.split("fn resolve_session_stage(", 1)[1].split("impl crate::ReadStore", 1)[0]
    assert "ObservedWebSession::MissingCookie | ObservedWebSession::NoMatch => Ok(None)" in stage
    assert "ObservedWebSession::RefusedCookie => Err(WebSessionStageError::Refused)" in stage
    assert "ObservedWebSession::Unavailable => Err(WebSessionStageError::Unavailable)" in stage
    assert "matched @ ObservedWebSession::Projected { .. } => Ok(Some(matched))" in stage
    assert "pub(crate) fn resolve_web_session_stage(" in production
    assert "resolve_session_stage(&self.connection, headers, now)" in production
    code = "\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
    resolver = (ROOT / "rust/userio-read-store/src/principal_verified_stage_tests.rs").read_text()
    assert "resolve_session_stage(&self.db.connection" in resolver
