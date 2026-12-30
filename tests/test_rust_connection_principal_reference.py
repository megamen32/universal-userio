"""Exact legacy connection-principal self diagnostic, fictional memory only.

The unchanged GET branch and preceding read-only gate execute with verified
synthetic principals and the actual legacy preference read functions. No
credential parsing, route activation, provider, network or real user record.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

from universal_userio.contracts import UserPrincipal
from universal_userio.token_permissions import read_only_http_allowed

ROOT = Path(__file__).resolve().parents[1]
SELF = "fictional-self"
NAME = "fictional-name"


def namespace_for(tree, names, namespace):
    methods = [next(node for node in ast.walk(tree)
                    if isinstance(node, ast.FunctionDef) and node.name == name)
               for name in names]
    exec(compile(ast.Module(body=methods, type_ignores=[]), "<unchanged legacy reads>", "exec"),
         namespace)
    return namespace


def fixture(connection, value=None, schema=True):
    connection.row_factory = sqlite3.Row
    if schema:
        connection.executescript("""
            CREATE TABLE user_preferences (user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
                updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
            INSERT INTO user_preferences VALUES ('fictional-other','capability:read','off',0),
                ('fictional-self','send_enabled','off',0);
        """)
        if value is not None:
            connection.execute("INSERT INTO user_preferences VALUES (?, 'capability:read', ?, 0)", (SELF, value))
    connection.commit()
    connection.execute("PRAGMA query_only=ON")
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    names = ("_user", "user_preference", "capability_enabled")
    namespace = namespace_for(store_tree, names, {})
    store = SimpleNamespace(_connection=connection, _lock=RLock(),
                            USER_CAPABILITIES=("read", "subscribe", "download", "send"),
                            default_user_id="fictional-other")
    for name in names:
        setattr(store, name, namespace[name].__get__(store))
    http_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    get = next(node for node in ast.walk(http_tree)
               if isinstance(node, ast.FunctionDef) and node.name == "do_GET"
               and any(isinstance(branch, ast.If)
                       and ast.unparse(branch.test) == "path == '/v1/connection-principal'"
                       for branch in ast.walk(node)))
    gate = next(node for node in ast.walk(get) if isinstance(node, ast.If)
                and ast.unparse(node.test) == "principal.read_only and (not read_only_http_allowed(self.command, path))")
    route = next(node for node in ast.walk(get) if isinstance(node, ast.If)
                 and ast.unparse(node.test) == "path == '/v1/connection-principal'")
    wrapper = ast.parse("def respond(self, principal, path):\n    user_id = principal.user_id\n").body[0]
    wrapper.body.extend([gate, route])
    scope = {"read_only_http_allowed": read_only_http_allowed,
             "service": SimpleNamespace(_store=store)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<unchanged legacy route>", "exec"), scope)

    def evaluate(principal):
        responses = []
        req = SimpleNamespace(command="GET",
                              _reply=lambda status, body, headers=None: responses.append((status, body, headers)))
        scope["respond"](req, principal, "/v1/connection-principal")
        return responses
    return evaluate


def test_exact_self_read_capability_and_no_store_envelope():
    for value, expected in [
        (None, True), ("", True), ("1", True), ("OFF", False),
        ("\x1c false \x1f", False), ("No", False), ("0", False),
    ]:
        with sqlite3.connect(":memory:") as connection:
            evaluate = fixture(connection, value)
            assert evaluate(UserPrincipal(SELF, NAME, "owner")) == [
                (200, {"user_id": SELF, "username": NAME, "can_manage": expected},
                 {"Cache-Control": "no-store"})
            ]


def test_service_and_readonly_short_circuit_without_store_access():
    # No preference table at all: successful service diagnostic and
    # read-only-token refusal therefore demonstrate actual short circuit.
    with sqlite3.connect(":memory:") as connection:
        evaluate = fixture(connection, schema=False)
        assert evaluate(UserPrincipal(SELF, NAME, "owner", service_account=True)) == [
            (200, {"user_id": SELF, "username": NAME, "can_manage": False},
             {"Cache-Control": "no-store"})
        ]
        assert not read_only_http_allowed("GET", "/v1/connection-principal")
        assert evaluate(UserPrincipal(SELF, NAME, "owner", read_only=True)) == [
            (403, {"error": "read_only_token"}, None)
        ]
    source = (ROOT / "rust/userio-read-store/src/connection_principal_fixture.rs").read_text()
    assert "Connection::open_in_memory()" in source and "PRAGMA query_only=ON" in source
    assert "SELECT value FROM main.user_preferences WHERE user_id=? AND key='capability:read'" in source
    assert "project_capability_status(value.as_deref())" in source
    assert "pub " not in source and "pub(crate)" not in source
