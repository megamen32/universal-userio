"""Read-contract regressions for a connection with hidden chats."""

from dataclasses import replace
from types import SimpleNamespace

import pytest

from universal_userio import semantic_index
from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture(params=[UserIOMcpSurface, UserIOToolDispatcher])
def dispatch(request, monkeypatch, tmp_path):
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    store = SQLiteUserIOStore(tmp_path / "visibility.sqlite")
    service = UserIOService(store, None, None)
    try:
        yield store, service, request.param(store, service).dispatch
    finally:
        store.close()


def add_message(store, chat, at, *, account=""):
    store.ingest(
        InboxMessage("max", f"fixture-{at}", chat, "needle", at),
        conversation_id=chat, policy=ConversationPolicy("max"), account_ref=account,
    )


def test_local_read_preserves_history_and_task_association(dispatch, monkeypatch):
    store, service, call = dispatch
    chat = store.create_conversation("max", "local-fixture")
    cid = chat["id"]
    for at in (1, 2, 3):
        add_message(store, cid, at)
    association = {"task_id": "fixture-task"}
    monkeypatch.setattr(service, "task_reply_association_for_message", lambda **_: association)
    principal = replace(store.owner(), hidden_chats=("other-hidden",))

    data = call("userio.conversation.get", {"conversation_id": cid}, principal=principal)
    assert data["conversation"]["account_ref"] == ""
    assert data["conversation"]["messages"][-1]["task_reply_association"] == association

    history = {"channel": "max", "chat_id": cid, "history_limit": 1, "include_images": False}
    result = call("userio.channels.read", history, principal=principal)
    assert [message["message_id"] for message in result["chat"]["messages"]] == ["fixture-3"]
    assert not call("userio.channels.read", {**history, "history_limit": 101}, principal=principal)["ok"]

    inbox = call("userio.inbox.list_new", {"limit": 1}, principal=principal)
    assert inbox["messages"][0]["task_reply_association"] == association

    account = "max:fixture"
    store.register_account(account_id=account, provider="max", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    scoped = replace(principal, messenger_grants=(
        {"account_ref": account, "chats": None, "access": "read_only"},
    ))
    assert not call("userio.conversation.get", {"conversation_id": cid}, principal=scoped)["ok"]


def test_search_pages_only_visible_matches_across_accounts(dispatch):
    store, _, call = dispatch
    account = "max:fixture"
    store.register_account(account_id=account, provider="max", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    add_message(store, "visible-old", 1)
    add_message(store, "visible-new", 2, account=account)
    add_message(store, "hidden", 3, account=account)
    principal = replace(store.owner(), hidden_chats=("hidden",))

    for scope, key in (("conversation", "id"), ("message", "conversation_id")):
        args = {"query": "needle", "scope": scope, "limit": 1, "match_type": "exact"}
        first = call("userio.channels.search", args, principal=principal)
        second = call("userio.channels.search", {**args, "offset": first["next_offset"]}, principal=principal)
        assert [row[key] for row in first["results"]] == ["visible-new"]
        assert [row[key] for row in second["results"]] == ["visible-old"]
        assert second["next_offset"] == 2

    listing = call("userio.channels.list", {"search": "needle", "scope": "conversation", "limit": 1},
                   principal=principal)
    assert listing["chats"][0]["id"] == "visible-new"
    assert listing["chats"][0]["last_message_snippet"] == "needle"
    assert listing["next_offset"] == 1

    scoped = replace(principal, messenger_grants=(
        {"account_ref": account, "chats": [{"conversation_id": "visible-new", "access": "read_only"}],
         "access": "read_only"},
    ))
    result = call("userio.channels.search", {"query": "needle"}, principal=scoped)
    assert [row["id"] for row in result["results"]] == ["visible-new"]


def test_semantic_candidate_limit_applies_after_visibility(dispatch, monkeypatch):
    store, _, call = dispatch
    add_message(store, "visible-old", 1)
    add_message(store, "visible-new", 2)
    add_message(store, "hidden", 3)
    principal = replace(store.owner(), hidden_chats=("hidden",))

    settings = SimpleNamespace(enabled=True, configured=lambda: True, dimensions=1,
                               embedding_model="fixture", qdrant_collection="fixture")
    monkeypatch.setattr(semantic_index, "resolve_settings", lambda *_, **__: settings)
    monkeypatch.setattr(semantic_index, "require_search_namespace", lambda *_: None)
    monkeypatch.setattr(semantic_index, "embed", lambda *_: [[1.0]])
    rows = store._connection.execute(
        "SELECT rowid, conversation_id, body FROM messages ORDER BY received_at DESC"
    ).fetchall()

    def candidates(settings, method, path, payload, *, timeout):
        ids = next(term["match"]["any"] for term in payload["filter"]["must"]
                   if term["key"] == "conversation_id")
        assert set(ids) == {"visible-old", "visible-new"}
        hits = [
            {"score": 1.0 - n / 10, "payload": {
                "message_rowid": row["rowid"], "conversation_id": row["conversation_id"],
                "body_sha256": semantic_index.body_hash(row["body"]),
            }}
            for n, row in enumerate(rows) if row["conversation_id"] in ids
        ]
        return 200, {"status": "ok", "result": hits[:payload["limit"]]}

    monkeypatch.setattr(semantic_index, "qdrant_request", candidates)
    args = {"query": "needle", "scope": "message", "mode": "semantic", "limit": 1}
    first = call("userio.channels.search", args, principal=principal)
    second = call("userio.channels.search", {**args, "offset": first["next_offset"]}, principal=principal)
    assert first["mode_used"] == "semantic"
    assert [row["conversation_id"] for row in first["results"]] == ["visible-new"]
    assert [row["conversation_id"] for row in second["results"]] == ["visible-old"]
