"""Actual legacy page, without refresh or any provider available."""
import json
import pytest
from test_native_matrix_stored_history_legacy_reference import FIXTURES, Store, messenger


def vk_store():
    store = Store()
    store._connection.executescript((FIXTURES / "vk_stored_history.sql").read_text())
    return store


def pages(store):
    api = messenger(store)
    first = api.history("vk:owner", "vk-chat", limit=2)
    second = api.history("vk:owner", "vk-chat", limit=2, cursor=first["next_cursor"])
    return {"first": first, "second": second}


def test_literal_vk_history_matches_legacy_pages():
    store = vk_store()
    before = store._connection.total_changes
    assert pages(store) == json.loads((FIXTURES / "vk_stored_history_v1.json").read_text())
    assert store._connection.total_changes == before


def test_literal_vk_history_refuses_wrong_owner_account_source_or_id():
    api = messenger(vk_store())
    for account, chat in [
        ("vk:foreign", "vk-foreign"), ("vk:owner", "vk-foreign"),
        ("vk:owner", "vk-other"), ("vk:owner", "vk-bad-source"),
        ("vk:owner", "vk-bad-prefix"), ("vk:owner", "vk-bad-id"),
        ("vk:disabled", "vk-disabled"), ("vk:noread", "vk-noread"),
    ]:
        with pytest.raises((KeyError, ValueError, PermissionError)):
            api.history(account, chat)
    with pytest.raises(PermissionError):
        messenger(vk_store(), "fictional-noread").history("vk:locked", "vk-locked")
