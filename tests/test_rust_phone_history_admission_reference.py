"""Existing pure public route policy and scoped store reference; no auth listener.

Owner-only Rust composition intentionally cannot admit the reader/proxy/service
principal classes until their existing trusted adapters are ported. This test
records the actual legacy distinction rather than pretending owner-only is full
public route parity.
"""
from pathlib import Path
import sqlite3
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore
from universal_userio.token_permissions import (
    meeting_recorder_http_allowed,
    read_only_http_allowed,
)


def test_native_phone_history_legacy_route_policy_reference():
    route = "/v1/conversations/synthetic-phone/phone-history"
    assert read_only_http_allowed("GET", route)
    assert not meeting_recorder_http_allowed("GET", route)


def test_native_phone_history_cross_owner_absence_reference():
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/phone_history_response.sql"
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript(fixture.read_text())
        # Existing authorized owner-a sees its own scoped page.
        page = store.phone_history_page("old", before_message_id="m3", limit=2,
                                        user_id="fixture-a")
        assert page["conversation_id"] == "canonical"
        assert [x["message_id"] for x in page["messages"]] == ["m1", "m2"]
        # The same route must not discover another owner's exclusive chat.
        # This is scoped absence in the actual store, not a foreign-owner query.
        with pytest.raises(KeyError, match="conversation not found"):
            store.phone_history_page("not-phone", before_message_id="m3", limit=2,
                                     user_id="fixture-b")
    finally:
        store._connection.close()
