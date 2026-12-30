"""Disposable legacy email challenge attempt/consume witness; no identity effect."""
import json
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.login_codes import LoginCodeService, hash_code
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/login_challenge_transaction.json"
DEST = "fictional@example.invalid"
SALT = b"fictional-salt"
MATCH = "123456"  # fixed fictional input only; never generated/delivered
OTHER = "654321"


def reference():
    return {
        "salt": list(SALT), "match_hash": list(hash_code(MATCH, SALT)),
        "other_hash": list(hash_code(OTHER, SALT)),
        "unicode_hash": list(hash_code("١٢٣٤٥٦", SALT)),
    }


def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.execute("CREATE TABLE login_challenges (id TEXT PRIMARY KEY,channel TEXT NOT NULL,"
               "destination TEXT NOT NULL,code_hash BLOB NOT NULL,salt BLOB NOT NULL,"
               "created_at REAL NOT NULL,expires_at REAL NOT NULL,consumed_at REAL,"
               "attempts INTEGER NOT NULL,request_ip TEXT NOT NULL)")
    for id, destination, channel, code, created, expiry, consumed, attempts in [
        ("newest", DEST, "email", OTHER, 8, 20, None, 2),
        ("match", DEST, "email", MATCH, 7, 10, None, 0),  # inclusive boundary
        ("older", DEST, "email", OTHER, 6, 20, None, 0),
        ("old4", DEST, "email", OTHER, 5, 20, None, 1),
        ("old5", DEST, "email", OTHER, 4, 20, None, 0),
        ("sixth", DEST, "email", OTHER, 3, 20, None, 0),
        ("expired", DEST, "email", MATCH, 9, 9, None, 0),
        ("consumed", DEST, "email", MATCH, 10, 20, 1, 0),
        ("foreign", "other@example.invalid", "email", MATCH, 11, 20, None, 0),
        ("other-channel", DEST, "telegram", MATCH, 12, 20, None, 0),
    ]:
        db.execute("INSERT INTO login_challenges VALUES (?,?,?,?,?,?,?,?,?,?)",
                   (id, channel, destination, hash_code(code, SALT), SALT, created, expiry,
                    consumed, attempts, "fictional-address"))
    db.commit()
    store = SimpleNamespace(_connection=db, _lock=RLock())
    calls = []
    def candidates(**kwargs):
        calls.append("lookup")
        return SQLiteUserIOStore.login_challenge_candidates(store, **kwargs)
    store.login_challenge_candidates = candidates
    store.consume_login_challenge = lambda id: SQLiteUserIOStore.consume_login_challenge(store, id)
    store.bump_login_challenge_attempts = lambda ids: SQLiteUserIOStore.bump_login_challenge_attempts(store, ids)
    service = SimpleNamespace(_settings=SimpleNamespace(enabled=True, max_attempts=2),
                              _store=store, _clock=lambda: 10.0)
    def stop_before_identity(**kwargs):
        calls.append("identity-prerequisite")
        # No identity lookup, user, session or grant is constructed.
        assert kwargs["identifier"] == DEST
        return "fixture-consume-prerequisite"
    service._resolve = stop_before_identity
    return db, service, calls


def state(db):
    return {r["id"]: (r["attempts"], r["consumed_at"])
            for r in db.execute("SELECT id,attempts,consumed_at FROM login_challenges")}


def test_fixed_fictional_digest_witnesses():
    assert json.loads(FIXTURE.read_text()) == reference()


def test_actual_legacy_attempts_inclusive_expiry_and_limit():
    db, service, calls = fixture()
    try:
        before = state(db)
        assert LoginCodeService.verify_email_code(service, DEST, "invalid") is None
        assert calls == [] and state(db) == before
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert LoginCodeService.verify_email_code(service, DEST, "000000") is None
        after = state(db)
        selected = {"newest", "match", "older", "old4", "old5"}
        for id, (attempts, consumed) in before.items():
            assert after[id] == (attempts + (id in selected), consumed)
        assert after["newest"][0] == 3  # exhausted rows also bump on no match
    finally:
        db.close()

    db, service, calls = fixture()
    try:
        before = state(db)
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert LoginCodeService.verify_email_code(service, DEST, MATCH) == "fixture-consume-prerequisite"
        assert calls == ["lookup", "identity-prerequisite"]
        after = state(db)
        assert after["match"] == (0, 10.0)
        assert all(after[k] == v for k, v in before.items() if k != "match")
        calls.clear()
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert LoginCodeService.verify_email_code(service, DEST, MATCH) is None
        assert calls == ["lookup"]
    finally:
        db.close()


def test_actual_legacy_attempt_and_consume_rollback_never_reach_identity():
    for field, rejected_id, code in (("attempts", "older", "000000"), ("consumed_at", "match", MATCH)):
        db, service, calls = fixture()
        try:
            db.execute(f"CREATE TRIGGER fixture_abort BEFORE UPDATE OF {field} ON login_challenges "
                       f"WHEN OLD.id='{rejected_id}' BEGIN SELECT RAISE(ABORT,'fictional rollback'); END")
            db.commit()
            before = state(db)
            with patch("universal_userio.store.time.time", return_value=10.0):
                with pytest.raises(sqlite3.IntegrityError):
                    LoginCodeService.verify_email_code(service, DEST, code)
            assert state(db) == before
            assert calls == ["lookup"]
        finally:
            db.close()


if __name__ == "__main__":
    FIXTURE.write_text(json.dumps(reference()) + "\n")


def test_exact_candidate_fixture_sql_atomic_bump_and_consume():
    # Execute exact candidate fixture SQL in Python SQLite, not native Rust.
    # This proves conditional row/rollback behavior without real credentials.
    import re
    source = (ROOT / "rust/userio-read-store/src/login_challenge_transaction_fixture_tests.rs").read_text()
    bump, = re.findall(r'"(UPDATE main\.login_challenges SET attempts=attempts\+1[^"]+?)"', source)
    consume, = re.findall(r'"(UPDATE main\.login_challenges SET consumed_at=\?1[^"]+?)"', source)
    for operation in ("bump", "consume"):
        db, _, _ = fixture()
        try:
            rows = db.execute(
                "SELECT * FROM login_challenges WHERE channel='email' AND destination=?"
                " AND consumed_at IS NULL AND expires_at>=? ORDER BY created_at DESC LIMIT 5",
                (DEST, 10),
            ).fetchall()
            before = state(db)
            def change():
                with db:
                    if operation == "bump":
                        for row in rows:
                            assert db.execute(bump, (
                                row["id"], DEST, row["expires_at"], 10, row["attempts"],
                                row["code_hash"], row["salt"], row["created_at"], row["request_ip"],
                            )).rowcount == 1
                    else:
                        row = next(row for row in rows if row["id"] == "match")
                        assert db.execute(consume, (
                            10, row["id"], DEST, row["expires_at"], row["attempts"], 2,
                            row["code_hash"], row["salt"], row["created_at"], row["request_ip"],
                        )).rowcount == 1
            id = "older" if operation == "bump" else "match"
            field = "attempts" if operation == "bump" else "consumed_at"
            db.execute(f"CREATE TRIGGER fixture_abort BEFORE UPDATE OF {field} ON login_challenges "
                       f"WHEN OLD.id='{id}' BEGIN SELECT RAISE(ABORT,'fictional rollback'); END")
            db.commit()
            with pytest.raises(sqlite3.IntegrityError):
                change()
            assert state(db) == before
            db.execute("DROP TRIGGER fixture_abort")
            db.commit()
            change()
            after = state(db)
            selected = {row["id"] for row in rows}
            for id, (attempts, consumed) in before.items():
                if operation == "bump":
                    assert after[id] == (attempts + (id in selected), consumed)
                else:
                    assert after[id] == (attempts, 10 if id == "match" else consumed)
        finally:
            db.close()
