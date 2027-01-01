"""Disposable legacy web-ticket conditional delete/rollback; no session issuance."""
import ast
import base64
import hashlib
import hmac
from pathlib import Path
import re
import sqlite3
from threading import RLock
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
AUDIENCE = "https://userio.dmo.airlockrun.ru"
TICKET = "t" * 40
VERIFIER = "v" * 43
CHALLENGE = base64.urlsafe_b64encode(hashlib.sha256(VERIFIER.encode("ascii")).digest()).decode().rstrip("=")


class RollbackFixture(Exception):
    pass


def fixture(audience=AUDIENCE, challenge=CHALLENGE, expiry=20.0):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.execute("CREATE TABLE web_session_tickets (ticket_hash BLOB PRIMARY KEY,"
               "user_id TEXT,audience TEXT,code_challenge TEXT,expires_at REAL,source_token_id TEXT)")
    db.execute("INSERT INTO web_session_tickets VALUES (?,?,?,?,?,NULL)", (
        SQLiteUserIOStore._token_hash(TICKET), "fictional-user", audience, challenge, expiry
    ))
    db.commit()
    return db, SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=SQLiteUserIOStore._token_hash)


def legacy_rollback():
    # Keep actual shape/proof/SELECT/DELETE logic; replace only success return
    # inside its transaction with an exception to make rollback observable.
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    node, = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef)
             and n.name == "redeem_web_session_ticket"]
    block = node.body[-1]
    assert isinstance(block, ast.With)
    index, = [i for i, stmt in enumerate(block.body) if "DELETE FROM web_session_tickets" in ast.unparse(stmt)]
    assert isinstance(block.body[index], ast.If) and index < len(block.body)-1
    assert isinstance(block.body[-1], ast.Return)
    block.body[-1] = ast.parse("raise RollbackFixture()").body[0]
    scope = {"hashlib": hashlib, "hmac": hmac, "re": re, "time": SimpleNamespace(time=lambda: 10.0),
             "RollbackFixture": RollbackFixture}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[node], type_ignores=[])),
                 "<legacy web ticket rollback>", "exec"), scope)
    return scope["redeem_web_session_ticket"]


def test_actual_legacy_ticket_delete_and_rollback_on_disposable_store():
    db, store = fixture()
    args = dict(ticket=TICKET, code_verifier=VERIFIER, audience=AUDIENCE)
    count = lambda: db.execute("SELECT count(*) FROM web_session_tickets").fetchone()[0]
    try:
        with patch("universal_userio.store.time.time", return_value=10.0):
            for changes in ({"ticket": TICKET[:-1]}, {"code_verifier": VERIFIER[:-1]},
                            {"code_verifier": "w" * 43}, {"audience": "https://fixture.invalid"}):
                assert SQLiteUserIOStore.redeem_web_session_ticket(store, **{**args, **changes}) is None
        assert count() == 1
        with pytest.raises(RollbackFixture):
            legacy_rollback()(store, **args)
        assert count() == 1
        with patch("universal_userio.store.time.time", return_value=20.0):
            assert SQLiteUserIOStore.redeem_web_session_ticket(store, **args) is None
        assert count() == 1
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert SQLiteUserIOStore.redeem_web_session_ticket(store, **args) == ("fictional-user", None)
            assert count() == 0
            assert SQLiteUserIOStore.redeem_web_session_ticket(store, **args) is None
    finally:
        db.close()


def test_legacy_current_row_audience_and_challenge_not_caller_assertions():
    for audience, challenge in (("https://fixture.invalid", CHALLENGE), (AUDIENCE, "w" * 43)):
        db, store = fixture(audience, challenge)
        try:
            with patch("universal_userio.store.time.time", return_value=10.0):
                assert SQLiteUserIOStore.redeem_web_session_ticket(
                    store, ticket=TICKET, code_verifier=VERIFIER, audience=AUDIENCE
                ) is None
            assert db.execute("SELECT count(*) FROM web_session_tickets").fetchone()[0] == 1
        finally:
            db.close()


def test_exact_fixture_cas_sql_requires_current_plan_row_and_real_commit():
    # Independently execute candidate fixture SQL in Python SQLite. This is
    # not a native Rust execution or a session/authority receipt.
    source = (ROOT / "rust/userio-read-store/src/web_ticket_transaction_fixture_tests.rs").read_text()
    delete, = re.findall(r'"(DELETE FROM main\.web_session_tickets WHERE ticket_hash=\?1[^"]+?)"', source)
    db, _ = fixture()
    digest = SQLiteUserIOStore._token_hash(TICKET)
    args = (digest, AUDIENCE, "fictional-user", CHALLENGE, 20.0, 10.0)
    count = lambda: db.execute("SELECT count(*) FROM web_session_tickets").fetchone()[0]
    try:
        # Exact plan metadata mismatch must not consume the actual row.
        with db:
            assert db.execute(delete, (*args[:4], 21.0, args[5])).rowcount == 0
            assert db.execute(delete, (digest, AUDIENCE, "other-fixture", *args[3:])).rowcount == 0
            assert db.execute(delete, (*args[:3], "w" * 43, *args[4:])).rowcount == 0
        assert count() == 1
        with db:
            db.execute("UPDATE web_session_tickets SET source_token_id='fixture-source'")
            assert db.execute(delete, args).rowcount == 0
            assert count() == 1
            db.execute("UPDATE web_session_tickets SET source_token_id=NULL")
        with pytest.raises(RollbackFixture):
            with db:
                assert db.execute(delete, args).rowcount == 1
                assert count() == 0
                raise RollbackFixture()
        assert count() == 1
        with db:
            assert db.execute(delete, args).rowcount == 1
        assert count() == 0
        with db:
            assert db.execute(delete, args).rowcount == 0
    finally:
        db.close()
