"""Actual legacy Yandex stored history with an empty registry; no provider call."""
import json
import pytest
from test_native_matrix_stored_history_legacy_reference import FIXTURES, Store, messenger


def yandex_store():
    store = Store()
    store._connection.executescript((FIXTURES / "yandex_stored_history.sql").read_text())
    return store


def pages(store):
    api = messenger(store)
    first = api.history("yandex:owner", "yandex-chat", limit=2)
    second = api.history("yandex:owner", "yandex-chat", limit=2, cursor=first["next_cursor"])
    return {"first": first, "second": second}


def test_literal_yandex_history_preserves_complete_opaque_ids_and_pages():
    store = yandex_store()
    before = store._connection.total_changes
    observed = pages(store)
    assert observed == json.loads((FIXTURES / "yandex_stored_history_v1.json").read_text())
    messages = observed["second"]["messages"] + observed["first"]["messages"]
    assert [m["source"]["provider_message_id"] for m in messages] == ["same", "yandex:owner|room-y:opaque", "out"]
    assert [m["source"]["message_id"] for m in messages] == ["same", "yandex:owner|room-y:opaque", "out"]
    assert store._connection.total_changes == before


def test_literal_yandex_history_refuses_wrong_owner_account_or_source():
    api = messenger(yandex_store())
    for account, chat in [
        ("yandex:foreign", "yandex-foreign"), ("yandex:owner", "yandex-foreign"),
        ("yandex:owner", "yandex-other"), ("yandex:owner", "yandex-bad-source"),
        ("yandex:disabled", "yandex-disabled"), ("yandex:noread", "yandex-noread"),
    ]:
        with pytest.raises((KeyError, ValueError, PermissionError)):
            api.history(account, chat)
    with pytest.raises(PermissionError):
        messenger(yandex_store(), "fictional-noread").history("yandex:locked", "yandex-locked")
