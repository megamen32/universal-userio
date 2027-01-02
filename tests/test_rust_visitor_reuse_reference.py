"""Existing visitor reuse transaction on fictional memory data, no live store."""
import ast
import hashlib
import re
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]


def test_actual_legacy_existing_visitor_reuse_updates_only_matching_last_seen():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    method = next(n for n in ast.walk(tree)
                  if isinstance(n, ast.FunctionDef) and n.name == "create_anonymous_visitor")
    class UserPrincipal:
        def __init__(self, user_id, username, role):
            self.user_id, self.username, self.role = user_id, username, role

    def unexpected(*_):
        raise AssertionError("existing visitor must not generate a credential or user")

    scope = {
        "re": re, "time": SimpleNamespace(time=lambda: 10.0), "UserPrincipal": UserPrincipal,
        "secrets": SimpleNamespace(token_bytes=unexpected), "uuid": SimpleNamespace(uuid4=unexpected),
    }
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy-visitor-reuse>", "exec"), scope)
    conn = sqlite3.connect(":memory:")
    conn.row_factory = sqlite3.Row
    conn.executescript("""
        CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
        CREATE TABLE visitor_sessions (visitor_hash BLOB PRIMARY KEY, user_id TEXT UNIQUE NOT NULL,
            created_at REAL NOT NULL, last_seen REAL NOT NULL);
        INSERT INTO users VALUES ('fictional-user','fictional-name','user'), ('other-user','other-name','user');
    """)
    digest = lambda value: hashlib.sha256(value.encode()).digest()
    for token, user in [("x"*43, "fictional-user"), ("y"*43, "other-user")]:
        conn.execute("INSERT INTO visitor_sessions VALUES (?, ?, 1, 2)", (digest(token), user))
    conn.commit()
    fake = SimpleNamespace(_connection=conn, _lock=RLock(), _token_hash=digest)
    observed, created = scope["create_anonymous_visitor"](fake, "x"*43)
    assert (observed.user_id, observed.username, observed.role, created) == (
        "fictional-user", "fictional-name", "user", False)
    assert [tuple(row) for row in conn.execute(
        "SELECT user_id,last_seen FROM visitor_sessions ORDER BY user_id"
    )] == [("fictional-user", 10.0), ("other-user", 2.0)]
    conn.close()


def test_native_reuse_commits_existing_row_without_grant_or_creation():
    source = (ROOT / "rust/userio-read-store/src/visitor_reuse_effect.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert "plan_visitor_request(hosts, host_headers, false, decoded_cookie)" in production
    assert "credential_digest(cookie)" in production
    assert "transaction_with_behavior(TransactionBehavior::Immediate)" in production
    assert "JOIN main.users" in production
    assert "UPDATE main.visitor_sessions SET last_seen=?" in production
    assert production.index("tx.commit()?") < production.index("Ok(VisitorReuse::Reused(observed))")
    assert "INSERT INTO" not in production
    code = "\n".join(line for line in production.splitlines() if not line.lstrip().startswith("//"))
    assert "AdmittedOwner" not in code and "VerifiedReadAdmission" not in code
