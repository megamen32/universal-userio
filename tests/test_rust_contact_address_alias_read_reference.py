import ast
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/store.py"
SOURCE = ROOT / "rust/userio-read-store/src/contact_address_alias_read.rs"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/contact_address_alias_read.sql"


def lookup(owner, address):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    ns = {}
    nodes = ast.walk(ast.parse(LEGACY.read_text()))
    method = next(n for n in nodes if isinstance(n, ast.FunctionDef) and n.name == "conversation_id_for_contact_address")
    alias = next(n for n in ast.walk(ast.parse(LEGACY.read_text())) if isinstance(n, ast.FunctionDef) and n.name == "resolve_conversation_id")
    exec(compile(ast.Module(body=[method, alias], type_ignores=[]), str(LEGACY), "exec"), ns)
    try:
        store = SimpleNamespace(_lock=nullcontext(), _connection=db, _user=lambda user: user)
        store.resolve_conversation_id = lambda cid, *, user_id: ns["resolve_conversation_id"](store, cid, user_id=user_id)
        expected = ns["conversation_id_for_contact_address"](store, address, user_id=owner)
        normalized = (address or "").strip().casefold()
        if not normalized:
            actual = None
        else:
            sql = "SELECT COALESCE(" + SOURCE.read_text().split('"SELECT COALESCE(', 1)[1].split('"', 1)[0]
            row = db.execute(sql, (owner, normalized)).fetchone()
            actual = None if row is None else row[0]
        assert actual == expected
        return actual
    finally:
        db.close()


def test_normalized_owner_global_contact_and_one_hop():
    assert lookup("fictional-owner-a", "  FICTIONAL-CONTACT-MARKER  ") == "canonical"
    assert lookup("fictional-owner-b", "  FICTIONAL-CONTACT-MARKER  ") == "foreign-canonical"


def test_foreign_alias_and_dangling_are_only_historical_metadata():
    assert lookup("fictional-owner-a", "other-marker") == "plain"
    assert lookup("fictional-owner-a", "dangling-marker") == "missing-target"
    assert lookup("fictional-owner-b", "other-marker") is None


def test_empty_and_absent_normalized_lexemes():
    assert lookup("fictional-owner-a", "  ") is None
    assert lookup("fictional-owner-a", None) is None
    assert lookup("fictional-owner-a", "missing-marker") is None
    assert lookup("fictional-missing", "fictional-contact-marker") is None
