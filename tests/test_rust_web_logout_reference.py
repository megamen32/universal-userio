"""Legacy logout followed by browser revisit, using only fictional SQLite state.

Execute unchanged route branches and helpers, not a server. Logout's existing
contract clears the browser cookie; it does not change the stored session row.
This is a compatibility reference, not a proposal to change revocation policy.
"""
import ast
import hashlib
import sqlite3
from http.cookies import CookieError, SimpleCookie
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
from urllib.parse import urlparse

import pytest

from universal_userio.contracts import UserPrincipal

ROOT = Path(__file__).resolve().parents[1]
FICTIONAL = "fictional_" + "x" * 33


def method(tree, name):
    return next(node for node in ast.walk(tree)
                if isinstance(node, ast.FunctionDef) and node.name == name)


def compile_nodes(nodes, namespace):
    exec(compile(ast.fix_missing_locations(ast.Module(body=nodes, type_ignores=[])),
                 "<unchanged legacy branch/helper>", "exec"), namespace)


def handler(connection, auto, secure):
    connection.row_factory = sqlite3.Row
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    digest = method(store_tree, "_token_hash")
    digest.decorator_list = []
    store_ns = {"hashlib": hashlib, "UserPrincipal": UserPrincipal,
                "time": SimpleNamespace(time=lambda: 20.0)}
    compile_nodes([digest, method(store_tree, "oauth_session_user")], store_ns)
    connection.executescript("""
        CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
        CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL,source_token_id TEXT);
        INSERT INTO users VALUES ('fictional-user','fictional-name','user');
    """)
    connection.execute("INSERT INTO oauth_sessions VALUES (?, 'fictional-user', 21.0,NULL)",
                       (store_ns["_token_hash"](FICTIONAL),))
    connection.commit()
    # The reference read store is genuinely read-only after fixture setup.
    # An unexpected logout write fails the test instead of mutating state.
    connection.execute("PRAGMA query_only=ON")
    store = SimpleNamespace(_connection=connection, _lock=RLock(), _token_hash=store_ns["_token_hash"])
    store.oauth_session_user = store_ns["oauth_session_user"].__get__(store)
    http_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    post = method(http_tree, "do_POST")
    get = method(http_tree, "do_GET")
    def branch(fn, predicate, signature):
        target = next(n for n in ast.walk(fn) if isinstance(n, ast.If)
                      and ast.unparse(n.test) == predicate)
        wrapper = ast.parse(signature + ": pass").body[0]
        wrapper.body = [target]
        return wrapper
    logout = branch(post, "path == '/auth/logout'", "def logout(self, path)")
    login = branch(get, "requested_path == '/login'", "def revisit(self, requested_path)")
    names = ("_request_hostname", "_auto_account_enabled", "_cookie_principal",
             "_session_cookie", "_redirect", "_send_auto_account_cookie", "_safe_next")
    namespace = {"urlparse": urlparse, "SimpleCookie": SimpleCookie, "CookieError": CookieError,
                 "UserPrincipal": UserPrincipal, "service": SimpleNamespace(_store=store),
                 "auto_account_hosts": {"visitor.invalid"},
                 # Template rendering is outside this route/state assertion.
                 "_dashboard_login_page": lambda **_: "fictional login page"}
    compile_nodes([method(http_tree, n) for n in names] + [logout, login], namespace)
    responses = []
    headers = {"Host": "visitor.invalid" if auto else "ordinary.invalid",
               "Cookie": "userio_web_session=" + FICTIONAL}
    request = SimpleNamespace(
        headers=headers,
        _base_url=lambda: ("https://" if secure else "http://") + headers["Host"],
        _query_value=lambda key: "/app" if key == "next" else "",
        _login_options=lambda _: [],
        send_response=lambda status: responses.append(("status", status)),
        send_header=lambda key, value: responses.append((key, value)),
        end_headers=lambda: responses.append(("end", None)),
        _html=lambda status, body: responses.append(("html", status, body)),
    )
    for name in (*names[:-1], "logout", "revisit"):
        setattr(request, name, namespace[name].__get__(request))
    return request, responses


@pytest.mark.parametrize("auto,secure", [(False, False), (False, True), (True, True)])
def test_logout_clears_only_browser_session_and_legacy_revisit(auto, secure):
    with sqlite3.connect(":memory:") as connection:
        request, response = handler(connection, auto, secure)
        original = [tuple(row) for row in connection.execute("SELECT * FROM oauth_sessions")]
        request.revisit("/login")
        assert ("Location", "/app") in response
        response.clear()

        request.logout("/auth/logout")
        assert ("status", 302) in response
        assert ("Location", "/" if auto else "/login") in response
        assert ("Content-Length", "0") in response
        assert [tuple(row) for row in connection.execute("SELECT * FROM oauth_sessions")] == original
        cookie_headers = [value for key, value in response if key == "Set-Cookie"]
        assert len(cookie_headers) == 1
        cookie = SimpleCookie(cookie_headers[0])["userio_web_session"]
        assert cookie.value == "" and cookie["max-age"] == "0" and cookie["path"] == "/"
        assert cookie["httponly"] and cookie["samesite"] == "Lax"
        assert bool(cookie["secure"]) is secure

        # Model only the browser's ordinary Max-Age=0 removal, not replay.
        request.headers.pop("Cookie")
        assert request._cookie_principal("userio_web_session") is None
        response.clear()
        request.revisit("/login")
        if auto:
            assert ("Location", "/app") in response
        else:
            assert response == [("html", 200, b"fictional login page")]
        assert [tuple(row) for row in connection.execute("SELECT * FROM oauth_sessions")] == original
