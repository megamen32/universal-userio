"""Actual legacy page, without refresh or any provider available."""
import json
import pytest
from test_native_matrix_stored_history_legacy_reference import FIXTURES, Store, messenger


def dion_store():
    store = Store()
    store._connection.executescript((FIXTURES / "dion_stored_history.sql").read_text())
    return store


def pages(store):
    api = messenger(store)
    first = api.history("dion:owner", "dion-chat", limit=2)
    second = api.history("dion:owner", "dion-chat", limit=2, cursor=first["next_cursor"])
    return {"first": first, "second": second}


def test_literal_dion_history_matches_legacy_pages():
    store = dion_store()
    before = store._connection.total_changes
    assert pages(store) == json.loads((FIXTURES / "dion_stored_history_v1.json").read_text())
    assert store._connection.total_changes == before


def test_literal_dion_history_refuses_wrong_owner_account_source_or_id():
    api = messenger(dion_store())
    for account, chat in [
        ("dion:foreign", "dion-foreign"), ("dion:owner", "dion-foreign"),
        ("dion:owner", "dion-other"), ("dion:owner", "dion-bad-source"),
        ("dion:owner", "dion-bad-prefix"), ("dion:owner", "dion-bad-id"),
        ("dion:disabled", "dion-disabled"), ("dion:noread", "dion-noread"),
    ]:
        with pytest.raises((KeyError, ValueError, PermissionError)):
            api.history(account, chat)
    with pytest.raises(PermissionError):
        messenger(dion_store(), "fictional-noread").history("dion:locked", "dion-locked")
