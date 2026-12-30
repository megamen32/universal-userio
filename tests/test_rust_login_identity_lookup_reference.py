"""Exact existing login identity lookup on a wholly fictional local fixture.

Only unchanged Python read methods on an owned SQLite memory connection.
No provider, credentials, identity validation, registration, or real data.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

from universal_userio.contracts import UserPrincipal

ROOT = Path(__file__).resolve().parents[1]


def fixture(connection, case="normal"):
    connection.row_factory = sqlite3.Row
    connection.executescript("""
        CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
                            role TEXT NOT NULL);
        CREATE TABLE login_identities (id TEXT PRIMARY KEY, user_id TEXT NOT NULL,
            channel TEXT NOT NULL, identifier TEXT NOT NULL, display_name TEXT NOT NULL,
            verified_at REAL NOT NULL, created_at REAL NOT NULL,
            UNIQUE(channel,identifier));
        INSERT INTO users VALUES ('fictional-owner','fictional-owner-name','owner'),
            ('fictional-user','fictional-user-name','user'), ('fictional-alias','missing-id','user');
        INSERT INTO login_identities VALUES
            ('identity-a','fictional-owner','email','fictional@example.invalid','stale display',1,1),
            ('identity-b','fictional-user','telegram','fictional@example.invalid','stale display',1,1),
            ('identity-c','missing-id','email','orphan@example.invalid','stale display',1,1),
            ('identity-d','absent-id','email','removed@example.invalid','stale display',1,1);
    """)
    if case == "changed":
        connection.execute("UPDATE users SET role='user',username='fictional-renamed' "
                           "WHERE id='fictional-owner'")
    if case == "collision":
        connection.execute("INSERT INTO users VALUES ('fictional-collision','FICTIONAL-OWNER','user')")
    connection.commit()
    connection.execute("PRAGMA query_only=ON")
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    methods = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
               and node.name in ("login_identity", "login_identity_user", "user")]
    assert len(methods) == 3
    namespace = {"UserPrincipal": UserPrincipal}
    exec(compile(ast.Module(body=methods, type_ignores=[]), "<unchanged legacy reads>", "exec"),
         namespace)
    store = SimpleNamespace(_connection=connection, _lock=RLock())
    for name in ("login_identity", "login_identity_user", "user"):
        setattr(store, name, namespace[name].__get__(store))
    return store


def test_actual_scoped_lookup_and_current_user_record():
    for case in ("normal", "changed"):
        with sqlite3.connect(":memory:") as connection:
            store = fixture(connection, case)
            email = store.login_identity_user(channel="email", identifier="fictional@example.invalid")
            assert email.user_id == "fictional-owner"
            assert email.role == ("owner" if case == "normal" else "user")
            assert email.username == ("fictional-owner-name" if case == "normal" else "fictional-renamed")
            telegram = store.login_identity_user(channel="telegram", identifier="fictional@example.invalid")
            assert telegram == UserPrincipal("fictional-user", "fictional-user-name", "user")
            assert store.login_identity_user(channel="other", identifier="fictional@example.invalid") is None
            assert store.login_identity_user(channel="email", identifier="unbound@example.invalid") is None


def test_legacy_alias_is_not_exact_binding_and_rust_refuses():
    with sqlite3.connect(":memory:") as connection:
        store = fixture(connection)
        bound = store.login_identity(channel="email", identifier="orphan@example.invalid")
        assert bound["user_id"] == "missing-id"
        # This is deliberately not copied into Rust: legacy uses username
        # fallback after the exact bound id is absent.
        alias = store.login_identity_user(channel="email", identifier="orphan@example.invalid")
        assert alias.user_id != bound["user_id"]
        assert store.login_identity_user(channel="email", identifier="removed@example.invalid") is None
    with sqlite3.connect(":memory:") as connection:
        store = fixture(connection, "collision")
        # A legacy OR+LIMIT chooses one row; exact binding must refuse when
        # both candidate rows exist instead of relying on query order.
        rows = connection.execute("SELECT id FROM users WHERE id=? OR username=? COLLATE NOCASE",
                                  ("fictional-owner", "fictional-owner")).fetchall()
        assert len(rows) == 2
        assert store.login_identity_user(channel="email", identifier="fictional@example.invalid") is not None
    source = (ROOT / "rust/userio-read-store/src/login_identity_lookup.rs").read_text()
    assert "Connection::open_in_memory()" in source and "PRAGMA query_only=ON" in source
    assert "user.id != user_id || rows.next()?.is_some()" in source
    assert "pub " not in source and "pub(crate)" not in source
