"""Actual admitted legacy mark_seen versus candidate SQL and row observation.

Only synthetic metadata, not message content, real read marks, or provider ACKs.
"""
import ast
import re
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "rust/userio-read-store/src"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/local_mark_seen_store.sql"
OBSERVE = SRC / "local_mark_seen_observe.sql"


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy(db, owner, source, key, now):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    fn = next(node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
              and node.name == "mark_seen")
    scope = {"time": SimpleNamespace(time=lambda: now)}
    exec(compile(ast.Module(body=[fn], type_ignores=[]), "<legacy store>", "exec"), scope)
    stub = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user)
    return scope[fn.name](stub, user_id=owner, source=source, message_id=key)


def rows(db):
    return db.execute(
        "SELECT * FROM messages ORDER BY user_id,source,message_id"
    ).fetchall()


def test_legacy_and_fixed_native_mark_seen_commit_same_exact_row():
    legacy, candidate = fixture(), fixture()
    try:
        observe = OBSERVE.read_text()
        update = re.search(
            r'const MARK_SEEN:\s*&str\s*=\s*"([^"]*)";',
            (SRC / "local_mark_seen_candidate.rs").read_text(),
        ).group(1)
        for owner, source, key, now, changed in [
            ("owner-a", "telegram", "ordinary", 17.0, True),
            ("owner-a", "telegram", "ordinary", 18.0, False),
            ("owner-a", "telegram", "outgoing", 19.0, True),
            ("owner-a", "telegram", "deleted", 20.0, True),
            ("owner-a", "telegram", "already", 21.0, False),
            ("owner-a", "telegram", "foreign-only", 22.0, False),
            ("owner-a", "local", "ordinary", 23.0, True),
        ]:
            assert actual_legacy(legacy, owner, source, key, now) is changed
            with candidate:
                prior = candidate.execute(observe, (owner, source, key)).fetchall()
                assert len(prior) <= 1
                affected = candidate.execute(update, (now, owner, source, key)).rowcount
                after = candidate.execute(observe, (owner, source, key)).fetchall()
                if changed:
                    assert after == [(*prior[0][:4], now)]
                else:
                    assert after == prior
                assert (affected == 1) is changed
            assert rows(candidate) == rows(legacy)
        assert ("owner-b", "telegram", "ordinary", "chat-b", "incoming", None, None, 0) in rows(candidate)
        assert ("owner-a", "telegram", "deleted", "chat-a", "incoming", 20.0, 12.0, 0) in rows(candidate)
    finally:
        legacy.close()
        candidate.close()


def test_observation_exposes_duplicate_metadata_for_native_refusal():
    db = sqlite3.connect(":memory:")
    try:
        db.executescript("""
            CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,seen_at REAL);
            INSERT INTO messages VALUES ('owner-a','local','k','chat-a',NULL),
                ('owner-a','local','k','other-chat',NULL), ('owner-b','local','k','chat-b',NULL);
        """)
        found = db.execute(OBSERVE.read_text(), ("owner-a", "local", "k")).fetchall()
        assert len(found) == 2 and {row[3] for row in found} == {"chat-a", "other-chat"}
        assert {row[0] for row in found} == {"owner-a"}
    finally:
        db.close()
