"""Fictional legacy web-session reference. No runtime admission or sockets."""
import ast
import json
from http.cookies import CookieError, SimpleCookie
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from universal_userio.contracts import UserPrincipal
from universal_userio.store import SQLiteUserIOStore
from universal_userio import http_api

ROOT = Path(__file__).resolve().parents[1]


def test_legacy_cookie_and_session_join_on_fictional_memory_store():
    # Execute the unchanged handler method in isolation.
    method = next(
        node for node in ast.walk(ast.parse(Path(http_api.__file__).read_text()))
        if isinstance(node, ast.FunctionDef) and node.name == "_cookie_principal"
    )
    store = SQLiteUserIOStore(":memory:")
    try:
        scope = {
            "SimpleCookie": SimpleCookie, "CookieError": CookieError,
            "UserPrincipal": UserPrincipal, "service": SimpleNamespace(_store=store),
        }
        exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy fixture>", "exec"), scope)

        def principal(header=None):
            headers = {} if header is None else {"Cookie": header}
            return scope["_cookie_principal"](SimpleNamespace(headers=headers), "userio_web_session")

        with patch("universal_userio.store.time.time", return_value=20.0):
            user = store.owner()
            session = store.create_oauth_session(user.user_id, lifetime=1)
            raw = "userio_web_session=" + session
            interactive = UserPrincipal(user.user_id, user.username, user.role)
            assert principal() is None
            assert principal("unrelated=fictional") is None
            assert principal("userio_web_session=unmatched-fictional") is None
            assert principal(raw) == interactive
            assert principal("unrelated=fictional; " + raw) == interactive
            assert principal('userio_web_session="' + session + '"') == interactive
            assert principal(raw).role == "owner"
            with store._connection:
                store._connection.execute(
                    "UPDATE users SET role=? WHERE id=?", ("user", user.user_id)
                )
            current = principal(raw)
            assert current.user_id == user.user_id
            assert current.username == user.username
            assert current.role == "user"
            assert not current.service_account and not current.read_only

        with patch("universal_userio.store.time.time", return_value=20.999):
            assert principal(raw) == current
        for now in [21.0, 21.01]:
            with patch("universal_userio.store.time.time", return_value=now):
                assert principal(raw) is None

        # Revocation in this table is absence of the session row.
        # An orphaned session has no joined user either.
        with patch("universal_userio.store.time.time", return_value=20.0):
            with store._connection:
                store._connection.execute("DELETE FROM oauth_sessions")
            assert principal(raw) is None
            second = store.create_oauth_session(user.user_id, lifetime=1)
            second_header = "userio_web_session=" + second
            assert principal(second_header) == current
            with store._connection:
                store._connection.execute("DELETE FROM users WHERE id=?", (user.user_id,))
            assert principal(second_header) is None
    finally:
        store.close()


def test_projection_constructor_remains_private_and_not_admission():
    source = (ROOT / "rust/userio-read-store/src/web_session_projection.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert "pub(crate) struct VerifiedWebSessionMatch" in production
    assert "pub(crate) user_id:" not in production
    assert "row.expires_at <= observed_at" in production
    assert production.count("VerifiedWebSessionMatch {") == 1
    lookup = production.split("fn lookup_session(", 1)[1]
    assert lookup.index('connection.is_readonly("main")?') < lookup.index("VerifiedWebSessionMatch {")
    assert lookup.index("s.expires_at>?") < lookup.index("VerifiedWebSessionMatch {")
    assert lookup.index("rows.next()?.is_some()") < lookup.index("VerifiedWebSessionMatch {")
    assert "pub(crate) fn observe_web_session(&self" in production
    assert "observe_session(&self.connection, headers, now)" in production
    code = "\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "pub fn observe_web_session" not in code
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
    assert "AdmittedOwner::" not in production
    assert "WebSessionProjection::Unavailable" in production


def test_cookie_parser_contract_records_legacy_and_proposed_refusals():
    fixture = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/"
                          "web_session_cookie_contract.json").read_text())
    token = "fictional_" + "x" * 33
    other = "fictional_" + "y" * 33
    for case in fixture:
        headers = [header.replace("$TOKEN", token).replace("$OTHER", other)
                   for header in case["headers"]]
        if len(headers) > 1:
            # Legacy single-header selection is not a full cardinality check.
            assert case["legacy"] == "not-single"
            assert case["candidate"] == "refused"
            continue
        cookie = SimpleCookie()
        try:
            cookie.load(headers[0] if headers else "")
            morsel = cookie.get("userio_web_session")
            if morsel is None:
                actual = "missing"
            else:
                actual = {token: "token", other: "other", "": "empty"}.get(
                    morsel.value, "other-value"
                )
        except (CookieError, ValueError):
            actual = "error"
        assert actual == case["legacy"], case["name"]
        if case["candidate"] == "parsed":
            assert actual == "token", case["name"]
        elif case["candidate"] == "missing":
            assert actual == "missing", case["name"]
        else:
            assert case["candidate"] == "refused"
