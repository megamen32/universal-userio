"""Actual Python account-freshness reference for synthetic Rust store fixtures."""
import sqlite3
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore


def test_native_account_freshness_reference():
    # The real method uses only these two store internals and its explicit
    # owner. No service startup, migrations, connectors, or real database.
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        # Same rows as rust/userio-read-store/src/accounts.rs.
        store._connection.executescript("""
            CREATE TABLE conversations (
                user_id TEXT NOT NULL, id TEXT NOT NULL, account_ref TEXT NOT NULL,
                PRIMARY KEY(user_id,id)
            );
            CREATE TABLE messages (
                user_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                source TEXT NOT NULL, received_at REAL NOT NULL, deleted_at REAL
            );
            INSERT INTO conversations VALUES
                ('owner-a','same-id','account-a'),
                ('owner-a','second-id','account-b'),
                ('owner-a','unbound-id',''),
                ('owner-b','same-id','account-b'),
                ('owner-b','foreign-id','account-a');
            INSERT INTO messages VALUES
                ('owner-a','same-id','telegram',10.25,NULL),
                ('owner-a','same-id','telegram',12.5,13.0),
                ('owner-a','same-id','vk',100.0,NULL),
                ('owner-a','second-id','telegram',22.0,NULL),
                ('owner-a','unbound-id','telegram',25.0,NULL),
                ('owner-a','foreign-id','telegram',9999.0,NULL),
                ('owner-b','same-id','telegram',999.0,NULL),
                ('owner-b','foreign-id','telegram',888.0,NULL);
        """)
        for owner, source, account, expected in [
            ("owner-a", "telegram", "account-a", 12.5),
            ("owner-a", "telegram", "account-b", 22.0),
            ("owner-a", "vk", "account-a", 100.0),
            ("owner-b", "telegram", "account-a", 888.0),
            ("owner-b", "telegram", "account-b", 999.0),
            ("owner-a", "telegram", "", 25.0),
            ("owner-b", "telegram", "", 999.0),
            ("owner-a", "telegram", "missing", None),
            ("owner-a", "Telegram", "account-a", None),
            ("owner-a", "missing-source", "", None),
            ("absent-owner", "telegram", "", None),
        ]:
            assert store.latest_message_at(source, user_id=owner, account_ref=account) == expected
        store._connection.execute("DROP TABLE messages")
        with pytest.raises(sqlite3.OperationalError):
            store.latest_message_at("telegram", user_id="owner-a", account_ref="account-a")
    finally:
        store._connection.close()
