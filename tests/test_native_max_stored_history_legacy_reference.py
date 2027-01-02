"""Actual legacy page, without refresh or any provider available."""
import json
import pytest
from test_native_matrix_stored_history_legacy_reference import FIXTURES, Store, messenger


def max_store():
    store = Store()
    store._connection.executescript((FIXTURES / "max_stored_history.sql").read_text())
    return store


def pages(store):
    api = messenger(store)
    first = api.history("max:owner", "max-chat", limit=2)
    second = api.history("max:owner", "max-chat", limit=2, cursor=first["next_cursor"])
    return {"first": first, "second": second}


def test_literal_max_history_matches_legacy_pages():
    store = max_store()
    before = store._connection.total_changes
    assert pages(store) == json.loads((FIXTURES / "max_stored_history_v1.json").read_text())
    assert store._connection.total_changes == before


def test_literal_max_history_refuses_wrong_owner_account_source_or_id():
    api = messenger(max_store())
    for account, chat in [
        ("max:foreign", "max-foreign"), ("max:owner", "max-foreign"),
        ("max:owner", "max-other"), ("max:owner", "max-bad-source"),
        ("max:owner", "max-bad-prefix"), ("max:owner", "max-bad-id"),
        ("max:owner", "max-bad-peer"), ("max:owner", "max-bad-legacy-id"),
        ("max:disabled", "max-disabled"), ("max:noread", "max-noread"),
    ]:
        with pytest.raises((KeyError, ValueError, PermissionError)):
            api.history(account, chat)
    with pytest.raises(PermissionError):
        messenger(max_store(), "fictional-noread").history("max:locked", "max-locked")
