"""Legacy local-selection oracle for the admitted native literal Yandex test.

Only synthetic SQLite rows and an in-process connector are used. No provider,
credential, network or server is consulted.
"""
import json
from dataclasses import replace
from types import SimpleNamespace

import pytest

from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture
def stored_messages(tmp_path, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    store = SQLiteUserIOStore(tmp_path / "synthetic.sqlite")
    try:
        owner = store.owner()
        foreign = store.register_user("fictional-foreign", "synthetic-fixture-only")
        for principal, source, mid, content, chat in [
            (owner, "yandex", "same", "owner Yandex message", "own-chat"),
            (foreign, "yandex", "same", "foreign Yandex message", "foreign-chat"),
            (owner, "sms", "same", "owner SMS collision", "sms-chat"),
            (owner, "sms", "wrong-source", "wrong source", "sms-chat"),
            (foreign, "yandex", "foreign-only", "foreign only", "foreign-chat"),
        ]:
            store.ingest(
                InboxMessage(source, mid, "synthetic", content, 1.0),
                conversation_id=chat, policy=ConversationPolicy(source),
                account_ref=f"{source}:fixture", user_id=principal.user_id,
                passive=True,
            )
        yield store, owner, foreign
    finally:
        store.close()


def dispatcher(store, registry):
    service = SimpleNamespace(
        connector_registry=registry,
        task_reply_association_for_message=lambda **_: None,
    )
    return UserIOToolDispatcher(store, service)


def literal_read(api, principal, mid, **extra):
    return api.dispatch(
        "userio.channels.read",
        {"channel": "yandex", "message_id": mid, "include_images": False, **extra},
        principal=principal,
    )


@pytest.mark.parametrize("configured", [None, "[]"], ids=["absent", "explicit-empty"])
def test_empty_legacy_registry_selects_exact_owner_and_source(
    configured, stored_messages, monkeypatch,
):
    if configured is None:
        monkeypatch.delenv("USERIO_CONNECTORS_V1", raising=False)
    else:
        monkeypatch.setenv("USERIO_CONNECTORS_V1", configured)
    store, owner, foreign = stored_messages
    registry = ConnectorRegistry.from_environment()
    assert registry.registrations == {}
    api = dispatcher(store, registry)

    own = literal_read(api, owner, "same")
    assert own["ok"] is True
    assert (own["message"]["source"], own["message"]["body"]) == (
        "yandex", "owner Yandex message",
    )
    assert literal_read(api, foreign, "same")["message"]["body"] == "foreign Yandex message"
    for mid in ("wrong-source", "foreign-only"):
        assert literal_read(api, owner, mid) == {
            "ok": False, "error": "message not found",
            "next_step": "Fix the reported argument and call the same tool again.",
            "retry_allowed": True,
        }
    assert literal_read(api, owner, "same", ignored_chats=["own-chat"]) == {
        "ok": False, "error": "chat not found",
        "next_step": "Fix the reported argument and call the same tool again.",
        "retry_allowed": True,
    }
    scoped = replace(owner, messenger_accounts=("yandex:other",))
    assert literal_read(api, scoped, "same") == {
        "ok": False, "error": "messenger_scope_only",
    }
    store.set_user_preference("capability:read", "0", user_id=owner.user_id)
    assert literal_read(api, owner, "same") == {
        "ok": False, "error": "read_capability_disabled",
    }


@pytest.mark.parametrize("configured", ["", "{", "{}", "[{}]"])
def test_invalid_registry_is_not_the_empty_default(configured, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.setenv("USERIO_CONNECTORS_V1", configured)
    with pytest.raises((ValueError, KeyError)):
        ConnectorRegistry.from_environment()


def test_nonempty_selected_connector_refusal_never_falls_back_to_retained_content(
    stored_messages, monkeypatch,
):
    store, owner, _ = stored_messages
    store.register_account(
        account_id="yandex:fixture", provider="yandex", display_name="synthetic",
        can_read=True, can_reply=False, credential_ref="synthetic",
        user_id=owner.user_id,
    )
    # The configured route identifies by unqualified message ID before matching
    # a connector; select an unambiguous synthetic Yandex message.
    store.ingest(
        InboxMessage("yandex", "connector-only", "synthetic", "retained-only", 2.0),
        conversation_id="own-chat", policy=ConversationPolicy("yandex"),
        account_ref="yandex:fixture", user_id=owner.user_id, passive=True,
    )

    class RefusedConnector:
        calls = []

        def capabilities(self):
            return ["channels.read"]

        def execute(self, request):
            self.calls.append(request["input"])
            return {
                "version": 1, "request_id": request["request_id"], "ok": False,
                "error": {"code": "forbidden", "effect": "none"},
            }

    connector = RefusedConnector()
    monkeypatch.setenv("USERIO_CONNECTORS_V1", json.dumps([{
        "user_id": owner.user_id, "account_ref": "yandex:fixture", "adapter": "synthetic",
    }]))
    registry = ConnectorRegistry.from_environment({"synthetic": lambda *_: connector})
    assert registry.has_account(owner.user_id, "yandex:fixture")
    api = dispatcher(store, registry)
    result = literal_read(api, owner, "connector-only")
    assert result == {"ok": False, "error": "forbidden"}
    assert connector.calls == [{"message_id": "connector-only"}]
    assert "retained-only" not in repr(result)
