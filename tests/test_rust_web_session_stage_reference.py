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
        CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL);
        INSERT INTO users VALUES ('fictional-user','fictional-name','owner');
    """)
    connection.execute("INSERT INTO oauth_sessions VALUES (?, 'fictional-user', 21.0)",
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
    assert "s.expires_at>?" in source and "VerifiedWebSessionMatch {" in source
    assert "select_web_session_digest(headers)" in source
    assert "pub " not in source and "pub(crate)" not in source


def test_same_readonly_fixture_connection_both_legacy_verifiers(tmp_path):
    # Both actual legacy verifier methods use one already-opened read-only
    # SQLite connection containing fictional rows only. No account creation,
    # session issuance, runtime setup, write during lookup or authority grant.
    path = tmp_path / "fictional.sqlite"
    with sqlite3.connect(path) as seed:
        seed.executescript("""
            CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
            CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL);
            CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
                revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
            INSERT INTO users VALUES ('fictional-session-user','fixture-session','owner'),
                                     ('fictional-stored-user','fixture-stored','user');
        """)
        seed.execute("INSERT INTO oauth_sessions VALUES (?, 'fictional-session-user',21.0)",
                     (hashlib.sha256(FICTIONAL.encode()).digest(),))
        seed.execute("INSERT INTO api_tokens (id,user_id,token_hash,kind,token_type,expires_at,scope)"
                     " VALUES ('fictional-restricted','fictional-stored-user',?,'personal','access',21.0,'read_only')",
                     (hashlib.sha256(b"fictional-stored-only").digest(),))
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
                                       read_only=True, token_id="fictional-restricted")
        assert store.authenticate_token("fictional-restricted") is None
        clock.time = lambda: 21.0
        assert observe_session() is None
        assert store.authenticate_token("fictional-stored-only") is None
        try:
            connection.execute("DELETE FROM oauth_sessions")
        except sqlite3.OperationalError:
            pass
        else:
            raise AssertionError("fictional connection was not read-only")
    finally:
        connection.close()
    assert path.read_bytes() == before
