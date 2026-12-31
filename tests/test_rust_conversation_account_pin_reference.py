"""Actual admitted legacy account-pin behavior versus native scoped SQL.

Fictional databases only. The native tests separately exercise the real Rust
transaction and readback; caller admission is deliberately outside this test.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/conversation_account_pin.sql"
LOOKUP_SQL = ROOT / "rust/userio-read-store/src/conversation_identity_lookup.sql"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/conversation_account_pin.sql"
CASES = [
    ("owner-a", "old", " account-new ", True),       # one hop; never hop-two
    ("owner-a", "pending", "account-new", False),
    ("owner-a", "pending", "account-old", True),    # same value idempotent
    ("owner-a", "sending", "account-new", False),
    ("owner-a", "unknown", "account-new", False),
    ("owner-a", "approved", "account-new", True),
    ("owner-a", "locked-phone", "account-new", False),
    ("owner-a", "locked-phone", "account-old", True),
    ("owner-a", "other-phone", "\u001caccount-new\u001f", True),
    ("owner-a", "missing-alias", "account-new", False),
    ("owner-a", "foreign-alias", "account-new", False),
    ("owner-a", "foreign-only", "account-new", False),
    ("owner-a", "same-id", "", True),               # no foreign draft lock
    ("owner-b", "old", "foreign-new", True),
]


def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy_store(db, owner, raw_id, account):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"resolve_conversation_id", "set_conversation_account"}]
    assert len(functions) == 2
    scope = {}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<legacy store>", "exec"), scope)
    store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    store.resolve_conversation_id = lambda *a, **k: scope["resolve_conversation_id"](store, *a, **k)
    return scope["set_conversation_account"](store, raw_id, account, user_id=owner)


def contents(db):
    return [tuple(row) for row in db.execute(
        "SELECT user_id,id,account_ref FROM conversations ORDER BY user_id,id"
    )]


def test_owner_account_pin_sql_matches_legacy_and_refuses_protected_rows():
    legacy, candidate = fixture(), fixture()
    try:
        # The existing one-hop read query is the same query now used within the
        # actual write transaction; native SQL also applies the write guards.
        lookup = LOOKUP_SQL.read_text()
        update = SQL.read_text()
        for owner, raw_id, account, expected in CASES:
            assert actual_legacy_store(legacy, owner, raw_id, account) is expected
            with candidate:
                row = candidate.execute(lookup, (owner, raw_id)).fetchone()
                changed = 0 if row is None else candidate.execute(
                    update, (owner, row["id"], account.strip())
                ).rowcount
            assert bool(changed) is expected
            assert contents(candidate) == contents(legacy)
        assert ("owner-a", "normal", "account-new") in contents(candidate)
        assert ("owner-a", "hop-two", "account-second") in contents(candidate)
        assert ("owner-b", "normal", "foreign-account") in contents(candidate)
    finally:
        legacy.close()
        candidate.close()
