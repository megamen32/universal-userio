"""Actual legacy contact-address alias mutation versus pinned fold and SQL.

Fictional contacts only. Rust tests check fixed owner/source/account refusal
and rollback; this reference exercises the real SQL and existing store method.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/contact_address_alias_bind.sql"
READBACK = ROOT / "rust/userio-read-store/src/contact_address_alias_bind_readback.sql"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/contact_address_alias_bind.sql"
UNICODE = ROOT / "rust/userio-core/tests/fixtures/unicode-15.0.0"


def pinned_casefold(raw):
    mappings = {}
    for file in ("CaseFolding.txt", "CaseFolding.part2.txt", "CaseFolding.part3.txt"):
        for line in (UNICODE / file).read_text().splitlines():
            record = line.partition("#")[0].strip()
            if record:
                code, status, result, _ = map(str.strip, record.split(";"))
                if status in {"C", "F"}:
                    mappings[chr(int(code, 16))] = "".join(chr(int(cp,16)) for cp in result.split())
    assert len(mappings) == 1530
    return "".join(mappings.get(ch,ch) for ch in raw.strip())


def actual_legacy(db, owner, raw, conversation_id):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    fn = next(node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
              and node.name == "bind_contact_address")
    scope = {}
    exec(compile(ast.Module(body=[fn], type_ignores=[]), "<legacy store>", "exec"), scope)
    stub = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    return scope[fn.name](stub, user_id=owner, address=raw, conversation_id=conversation_id)


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def contents(db):
    return db.execute("SELECT * FROM contact_address_aliases ORDER BY user_id,address").fetchall()


def test_gmail_contact_alias_sql_matches_legacy_and_pinned_plain_casefold():
    legacy, native = fixture(), fixture()
    try:
        update, readback = SQL.read_text(), READBACK.read_text()
        for raw, chat, source, account in [
            (" \u001cＳtraße@EXAMPLE.test\u001f ","contact","gmail","gmail:default"),
            ("ｓtrasse@example.test","contact","gmail","gmail:default"),
            ("İΣς@EXAMPLE.test","other-contact","gmail:work","gmail:work"),
            ("ﬃ@EXAMPLE.test","other-contact","gmail:work","gmail:work"),
        ]:
            key = pinned_casefold(raw)
            assert key == raw.strip().casefold()
            actual_legacy(legacy,"owner-a",raw,chat)
            with native:
                assert native.execute(update,("owner-a",key,chat,source,account)).rowcount == 1
                assert native.execute(readback,("owner-a",key,chat,source,account)).fetchone() == (
                    "owner-a",key,chat,source,account)
            assert contents(native) == contents(legacy)
        assert ("owner-a","ｓtrasse@example.test","contact") in contents(native)
        assert ("owner-b","ｓtrasse@example.test","foreign-only") in contents(native)
        before = contents(legacy)
        with pytest.raises(ValueError,match="address is required"):
            actual_legacy(legacy,"owner-a"," \u001f ","contact")
        assert contents(legacy) == before
    finally:
        legacy.close()
        native.close()


def test_fixed_alias_sql_refuses_foreign_and_mismatched_registered_scope():
    db = fixture()
    try:
        before = contents(db)
        update, readback = SQL.read_text(), READBACK.read_text()
        for chat, source, account in [
            ("foreign-only", "gmail", "gmail:default"),
            ("contact", "gmail", "gmail:work"),
            ("other-contact", "gmail", "gmail:work"),
            ("non-mail", "local", "local:default"),
        ]:
            with db:
                args = ("owner-a","marker@example.test",chat,source,account)
                assert db.execute(update,args).rowcount == 0
                assert db.execute(readback,args).fetchone() is None
            assert contents(db) == before
    finally:
        db.close()
