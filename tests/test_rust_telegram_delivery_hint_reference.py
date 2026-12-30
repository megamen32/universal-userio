"""Local history hint only; no provider reader, retry, receipt or effect."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


@pytest.mark.parametrize("owner,body,generation,cutoff,anchor,competing", [
    ("owner-a","fictional text",4,9,11,True),
    ("owner-a","fictional text",4,10,0,True),
    ("owner-a","fictional text",4,12,14,True),
    ("owner-a","fictional text",4,13,2147483647,True),
    ("owner-a","fictional text",4,14,0,True),
    ("owner-a","fictional text",4,15,1,True),
    ("owner-a","fictional text",4,16,0,True),
    ("owner-a","fictional text",4,99,0,True),
    ("owner-b","foreign fictional",9,9,81,False),
])
def test_local_telegram_history_hint_parity(owner,body,generation,cutoff,anchor,competing):
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/telegram_delivery_hint.sql").read_text())
        db.execute("PRAGMA query_only=ON")
        old = store.telegram_delivery_history_context("draft", user_id=owner,
            account_ref="fixture-account", peer_id="fixture-peer", after=cutoff)
        assert old == {"before_id":anchor,"competing_draft":competing}
        bound = (NATIVE / "src/telegram_delivery_hint_scope.sql").read_text()
        assert db.execute(bound, (owner,"draft","chat",body,generation,"fixture-account","fixture-peer")).fetchone()
        assert db.execute(bound, (owner,"draft","chat",body,generation+1,"fixture-account","fixture-peer")).fetchone() is None
        assert db.execute(bound, (owner,"draft","chat",body,generation,"wrong-account","fixture-peer")).fetchone() is None
        assert db.execute(bound, (owner,"draft","chat","wrong body",generation,"fixture-account","fixture-peer")).fetchone() is None
        assert db.execute(bound, (owner,"missing","chat",body,generation,"fixture-account","fixture-peer")).fetchone() is None
        other = db.execute((NATIVE / "src/telegram_delivery_hint_competing.sql").read_text(),
                           (owner,"chat",body,"draft")).fetchone()
        first = db.execute((NATIVE / "src/telegram_delivery_hint_anchor.sql").read_text(),
                           (owner,"chat",cutoff)).fetchone()
        prefix = "fixture-account|fixture-peer:"
        suffix = first[0][len(prefix):] if first and first[0].startswith(prefix) else ""
        value = int(suffix)+1 if suffix.isascii() and suffix.isdigit() else 0
        assert {"before_id":value if 0<value<=2147483647 else 0,
                "competing_draft":bool(other)} == old
    finally:
        db.close()


def test_same_body_competitor_is_not_a_different_body_conflict():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/telegram_delivery_hint.sql").read_text())
        db.execute("UPDATE drafts SET status='approved' WHERE user_id='owner-a' AND id='competitor'")
        db.commit()
        db.execute("PRAGMA query_only=ON")
        old = store.telegram_delivery_history_context("draft", user_id="owner-a",
            account_ref="fixture-account", peer_id="fixture-peer", after=9)
        assert old == {"before_id":11,"competing_draft":False}
        assert db.execute((NATIVE / "src/telegram_delivery_hint_competing.sql").read_text(),
            ("owner-a","chat","fictional text","draft")).fetchone() is None
    finally:
        db.close()
