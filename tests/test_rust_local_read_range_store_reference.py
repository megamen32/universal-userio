"""Actual legacy range marker compared with the native SQL and readback facts.

Fictional metadata only. The Rust tests separately assert the transaction
rolls back on a lost local stamp or changed provider-read flag.
"""
import ast
import re
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "rust/userio-read-store/src"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/local_read_effect.sql"
OBSERVE = SRC / "local_read_range_observe.sql"


def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy(db, owner, chat, message, now):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"resolve_conversation_id", "read_cursor", "mark_read_through"}]
    assert len(functions) == 3
    scope = {"time": SimpleNamespace(time=lambda: now)}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<legacy store>", "exec"), scope)
    store = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    store.resolve_conversation_id = lambda *a, **k: scope["resolve_conversation_id"](store, *a, **k)
    store.read_cursor = lambda *a, **k: scope["read_cursor"](store, *a, **k)
    return scope["mark_read_through"](store, chat, message, user_id=owner)


def statement():
    return re.search(r'const MARK_READ_THROUGH:\s*&str\s*=\s*"([^"]*)";',
                     (SRC / "local_read_through_candidate.rs").read_text()).group(1)


def contents(db):
    return [tuple(row) for row in db.execute("SELECT rowid,* FROM messages ORDER BY rowid")]


def observation(db, query, owner="owner-a", chat="canonical", date=2.0, rowid=2):
    return [tuple(row) for row in db.execute(query, (owner, chat, date, rowid))]


def expected(before, stamp):
    # This is the externally observed contract: all previously unread rows
    # now have the requested timestamp and all other metadata is unchanged.
    return [(*row[:5], stamp if row[5] is None else row[5], row[6]) for row in before]


def test_range_snapshot_observes_exact_legacy_boundary_and_stays_owner_scoped():
    legacy, native = fixture(), fixture()
    try:
        observe = OBSERVE.read_text()
        update = statement()
        for chat, msg, date, key, now, changed in [
            ("old", "m2", 2.0, 2, 10.0, 2),
            ("canonical", "m2", 2.0, 2, 20.0, 0),
            ("canonical", "m3", 2.0, 3, 30.0, 1),
            ("canonical", "later", 3.0, 7, 40.0, 1),
        ]:
            assert actual_legacy(legacy, "owner-a", chat, msg, now) == changed
            with native:
                before = observation(native, observe, date=date, rowid=key)
                assert native.execute(update, (now,"owner-a","canonical",date,date,key)).rowcount == changed
                after = observation(native, observe, date=date, rowid=key)
                assert after == expected(before, now)
            assert contents(native) == contents(legacy)
        assert observation(native, observe, owner="owner-b", rowid=11) == [
            (11, "sms", "m2", 2.0, "incoming", None, None)]
    finally:
        legacy.close()
        native.close()


def test_range_observation_detects_lost_stamp_and_remote_flag():
    db = fixture()
    try:
        observe = OBSERVE.read_text()
        update = statement()
        for trigger in [
            "UPDATE messages SET seen_at=NULL WHERE rowid=NEW.rowid",
            "UPDATE messages SET provider_read=1 WHERE rowid=NEW.rowid",
        ]:
            db.execute(f"""CREATE TRIGGER sabotage AFTER UPDATE OF seen_at ON messages
                WHEN NEW.message_id='m2' BEGIN {trigger}; END""")
            db.execute("BEGIN")
            before = observation(db, observe)
            assert db.execute(update,(10.0,"owner-a","canonical",2.0,2.0,2)).rowcount == 2
            assert observation(db, observe) != expected(before, 10.0)
            db.rollback()
            assert observation(db, observe) == before
            db.execute("DROP TRIGGER sabotage")
    finally:
        db.close()
