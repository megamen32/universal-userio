"""Existing pure route policies only; no listeners, credentials, or new admission."""
from pathlib import Path
import sqlite3
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore
from universal_userio.token_permissions import (
    meeting_recorder_http_allowed,
    read_only_http_allowed,
)


def test_native_legacy_phone_history_exact_method_policy():
    route = "/v1/conversations/synthetic-phone/phone-history"
    assert read_only_http_allowed("GET", route)
    assert not read_only_http_allowed("POST", route)
    assert not read_only_http_allowed("DELETE", route)
    assert not meeting_recorder_http_allowed("GET", route)
    # Messenger-account principals are separately rejected in the actual HTTP
    # handler before principal route dispatch (not a token_permissions helper).
    # No credential parsing or fake listener is used to reproduce that guard.


def test_native_legacy_phone_history_scope_stays_with_verified_owner():
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/phone_history_response.sql"
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript(fixture.read_text())
        page = store.phone_history_page("old", before_message_id="m3", limit=2,
                                        user_id="fixture-a")
        assert page["conversation_id"] == "canonical"
        assert [x["message_id"] for x in page["messages"]] == ["m1", "m2"]
        # The same literal identifier must not confer another owner's account
        # or alias scope. The existing owner-scoped lookup yields absence.
        with pytest.raises(KeyError, match="conversation not found"):
            store.phone_history_page("foreign-alias", before_message_id="m3",
                                     limit=2, user_id="fixture-a")
        with pytest.raises(KeyError, match="conversation not found"):
            store.phone_history_page("not-phone", before_message_id="m3",
                                     limit=2, user_id="fixture-b")
    finally:
        store._connection.close()
