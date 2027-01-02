import ast
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/store.py"
PEERS = ROOT / "src/universal_userio/contact_keys.py"
NATIVE = ROOT / "rust/userio-read-store/src/conversation_key_read.rs"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/conversation_key_read.sql"


def reference():
    nodes = ast.walk(ast.parse(LEGACY.read_text()))
    method = next(n for n in nodes if isinstance(n, ast.FunctionDef) and n.name == "conversation_id_for_key")
    alias = next(n for n in ast.walk(ast.parse(LEGACY.read_text())) if isinstance(n, ast.FunctionDef) and n.name == "resolve_conversation_id")
    key = next(n for n in ast.parse(PEERS.read_text()).body if isinstance(n, ast.FunctionDef) and n.name == "peer_conversation_key")
    ns = {}
    exec(compile(ast.Module(body=[method, alias, key], type_ignores=[]), str(LEGACY), "exec"), ns)
    return ns


def lookup_both(owner, source, account="", peer="", sender=""):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    try:
        ns = reference()
        store = SimpleNamespace(_lock=nullcontext(), _connection=db, _user=lambda user: user)
        store.resolve_conversation_id = lambda cid, *, user_id: ns["resolve_conversation_id"](store, cid, user_id=user_id)
        key = ns["peer_conversation_key"](source, account, peer, sender)
        expected = ns["conversation_id_for_key"](store, key, user_id=owner, account_ref=account)
        sql = "SELECT COALESCE(" + NATIVE.read_text().split('"SELECT COALESCE(', 1)[1].split('"', 1)[0]
        row = db.execute(sql, (owner, key)).fetchone()
        actual = None if row is None else row[0]
        assert actual == expected
        return actual
    finally:
        db.close()


def test_owner_account_derived_key_and_nontransitive_alias():
    assert lookup_both("fictional-a", "telegram", "telegram:fictional-a", "101", "fictional-peer") == "canonical"
    assert lookup_both("fictional-b", "telegram", "telegram:fictional-a", "101", "fictional-peer") == "foreign-canonical"
    assert lookup_both("fictional-a", "telegram", "telegram:fictional-b", "101", "fictional-peer") == "second"
    assert lookup_both("fictional-a", "telegram", "telegram:absent", "101", "fictional-peer") is None


def test_legacy_mail_key_alias_and_no_new_account_predicate():
    assert lookup_both("fictional-a", "gmail:fictional-link", "different-mail-account", "", "FICTIONAL") == "mail-shared"
    assert lookup_both("fictional-a", "email", "different-mail-account", "", "FICTIONAL") == "mail-shared"
    assert lookup_both("fictional-a", "email:fictional-link", "different-mail-account", "", "FICTIONAL") == "imap-private"


def test_foreign_alias_dangling_and_absence():
    assert lookup_both("fictional-a", "local", "", "", "plain") == "plain"
    assert lookup_both("fictional-a", "local", "", "", "dangling") == "missing-target"
    assert lookup_both("fictional-missing", "local", "", "", "plain") is None
