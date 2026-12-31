"""Synthetic SQLite reference through the exact existing Messenger.history path.

The connector registry is explicitly empty and no provider or network is
available. Compare the entire legacy stored page; native activation remains
behind its existing PersonalFull admission.
"""
import json
import sqlite3
import threading
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio.messenger import Messenger

FIXTURES = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"


class EmptyRegistry:
    def has_account(self, user_id, account_ref):
        return False


class Store:
    def __init__(self):
        self._connection = sqlite3.connect(":memory:")
        self._connection.row_factory = sqlite3.Row
        self._lock = threading.RLock()
        self._connection.executescript((FIXTURES / "matrix_stored_history_schema.sql").read_text())
        self._connection.executescript((FIXTURES / "matrix_stored_history.sql").read_text())

    def accounts(self, *, user_id):
        rows = self._connection.execute("SELECT * FROM provider_accounts WHERE user_id=?", [user_id])
        result = []
        for row in rows:
            d = dict(row)
            d["capabilities"] = ["read"] if d["can_read"] else []
            result.append(d)
        return result

    def conversation(self, conversation_id, *, user_id):
        row = self._connection.execute("SELECT * FROM conversations WHERE user_id=? AND id=?",
                                       [user_id, conversation_id]).fetchone()
        return dict(row) if row else None

    def capability_enabled(self, capability, *, user_id):
        row = self._connection.execute("SELECT value FROM user_preferences WHERE user_id=? AND key=?",
                                       [user_id, "capability:" + capability]).fetchone()
        return bool(row and row[0] == "1")

    def attachments_for_message(self, *, source, message_id, user_id):
        rows = self._connection.execute("SELECT * FROM message_attachments WHERE user_id=? AND source=? AND message_id=? ORDER BY idx",
                                        [user_id, source, message_id])
        return [dict(row) for row in rows]


def messenger(store, user="fictional-owner"):
    return Messenger(store, SimpleNamespace(connector_registry=EmptyRegistry()),
                     SimpleNamespace(user_id=user, messenger_accounts=None))


def pages(store):
    api = messenger(store)
    first = api.history("matrix:fixture", "matrix-chat", limit=2)
    second = api.history("matrix:fixture", "matrix-chat", limit=2, cursor=first["next_cursor"])
    return {"first": first, "second": second,
            "sms": api.history("sms:fixture", "sms-chat"),
            "wa": api.history("whatsapp:fixture", "wa-chat")}


def test_literal_matrix_history_matches_legacy_pages():
    store = Store()
    before = store._connection.total_changes
    assert pages(store) == json.loads((FIXTURES / "matrix_stored_history_v1.json").read_text())
    assert store._connection.total_changes == before


def test_literal_matrix_history_refuses_wrong_owner_account_and_source():
    api = messenger(Store())
    for account, chat in [
        ("matrix:foreign", "foreign-chat"),
        ("matrix:fixture", "foreign-chat"),
        ("matrix:fixture", "alias-source-chat"),
        ("matrix:fixture", "wrong-account-chat"),
        ("matrix:disabled", "disabled-chat"),
        ("matrix:no-account-read", "noread-chat"),
    ]:
        with pytest.raises((KeyError, ValueError, PermissionError)):
            api.history(account, chat)
    with pytest.raises(PermissionError):
        messenger(Store(), "fictional-noread").history("matrix:locked", "locked-chat")
