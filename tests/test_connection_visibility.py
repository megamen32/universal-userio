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


def test_exact_message_read_uses_channel_before_admission(dispatch):
    store, _, call = dispatch
    for source in ("max", "vk"):
        store.ingest(InboxMessage(source, "shared-id", source, source, 1),
                     conversation_id=source + "-fixture", policy=ConversationPolicy(source))
    principal = replace(store.owner(), hidden_chats=("vk-fixture",))
    args = {"channel": "max", "message_id": "shared-id", "include_images": False}
    control = call("userio.channels.read", args, principal=store.owner())
    assert control["ok"] and control["message"]["conversation_id"] == "max-fixture"
    restricted = call("userio.channels.read", args, principal=principal)
    assert restricted["ok"] and restricted["message"] == control["message"]
    assert call("userio.channels.read", {**args, "channel": "vk"}, principal=principal) == {
        "ok": False, "error": "closed for this connection",
    }
    assert not call("userio.channels.read", {**args, "channel": "telegram"}, principal=principal)["ok"]


def test_messenger_history_hides_absence_like_hidden_chat(dispatch):
    store, _, call = dispatch
    account = "max:fixture"
    store.register_account(account_id=account, provider="max", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    for n, chat in ((101, "visible"), (102, "hidden")):
        store.ingest(InboxMessage("max", f"{account}|{n}:1", chat, "body", n, peer_id=str(n)),
                     conversation_id=chat, policy=ConversationPolicy("max"), account_ref=account)
    args = {"account_ref": account}
    principal = replace(store.owner(), hidden_chats=("hidden",))
    assert call("userio.messenger.history", {**args, "conversation_id": "visible"},
                principal=principal)["ok"]
    assert call("userio.messenger.history", {**args, "conversation_id": "hidden"},
                principal=store.owner())["ok"]
    expected = {"ok": False, "error": "closed for this connection"}
    assert call("userio.messenger.history", {**args, "conversation_id": "hidden"},
                principal=principal) == expected
    assert call("userio.messenger.history", {**args, "conversation_id": "absent"},
                principal=principal) == expected
    assert call("userio.messenger.history", {**args, "conversation_id": "absent"},
                principal=store.owner())["error"] == "conversation_not_found"


def test_visible_source_activity_cost_does_not_scale_with_list_rows(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "activity.sqlite")
    account = "max:fixture"
    store.register_account(account_id=account, provider="max", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    try:
        for i in range(1, 21):
            add_message(store, f"visible-{i}", i, account=account)
        add_message(store, "hidden", 100, account=account)
        # Populate only the synthetic hidden history; the read query should
        # traverse it once per source, not once per returned conversation.
        store._connection.executemany(
            "INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) "
            "VALUES (?, 'max', ?, 'hidden', 'fixture', '', ?)",
            [(store.owner().user_id, f"bulk-{i}", i) for i in range(101, 3101)],
        )
        grants = [{"account_ref": account, "chats": None, "access": "read_only"}]

        def list_and_count(ids=None):
            calls = 0

            def progress():
                nonlocal calls
                calls += 1
                return 0

            store._connection.set_progress_handler(progress, 100)
            try:
                rows = store.conversations(conversation_ids=ids, hidden_chats=("hidden",),
                                           chat_grants=grants)
            finally:
                store._connection.set_progress_handler(None, 0)
            return rows, calls

        one, one_cost = list_and_count(["visible-20"])
        many, many_cost = list_and_count()
        assert len(one) == 1 and len(many) == 20
        assert [row["id"] for row in many] == [f"visible-{i}" for i in range(20, 0, -1)]
        assert {row["account_last_at"] for row in one + many} == {20}
        assert many_cost < one_cost * 8, (one_cost, many_cost)
    finally:
        store.close()


def test_gmail_family_exact_read_keeps_account_and_hidden_alias_scope(dispatch):
    store, _, call = dispatch
    account = "gmail:fixture"
    other_account = "gmail:other"
    for ref in (account, other_account):
        store.register_account(account_id=ref, provider="gmail", display_name="Fixture",
                               can_read=True, can_reply=False, credential_ref="fixture")
    for n, source, cid, ref in (
            (1, "gmail:fixture", "visible-mail", account),
            (2, "mail", "visible-legacy-mail", account),
            (3, "gmail:fixture", "hidden-mail", account),
            (4, "gmail:other", "other-mail", other_account)):
        store.ingest(InboxMessage(source, f"mail-{n}", cid, "fixture", n),
                     conversation_id=cid, policy=ConversationPolicy("fixture"), account_ref=ref)
    with store._connection:
        store._connection.execute(
            "INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES (?,?,?)",
            (store.owner().user_id, "old-hidden-mail", "hidden-mail"))
    principal = replace(store.owner(), hidden_chats=("hidden-mail",),
                        messenger_accounts=(account,),
                        messenger_grants=({"account_ref": account, "access": "read_only", "chats": None},))
    for channel in ("gmail", "mail", "email"):
        for n, cid in ((1, "visible-mail"), (2, "visible-legacy-mail")):
            view = call("userio.channels.read", {"channel": channel, "chat_id": cid}, principal=principal)
            assert view["ok"] and view["chat"]["id"] == cid
            message = call("userio.channels.read", {"channel": channel, "message_id": f"mail-{n}"}, principal=principal)
            assert message["ok"] and message["message"]["conversation_id"] == cid
        for cid in ("hidden-mail", "old-hidden-mail", "other-mail"):
            assert not call("userio.channels.read", {"channel": channel, "chat_id": cid},
                            principal=principal)["ok"]
        assert not call("userio.channels.read", {"channel": channel, "message_id": "mail-3"},
                        principal=principal)["ok"]
        assert not call("userio.channels.read", {"channel": channel, "message_id": "mail-4"},
                        principal=principal)["ok"]


def test_scoped_without_hidden_policy_keeps_legacy_page_exclusion(dispatch):
    store, _, call = dispatch
    account = "max:fixture"
    store.register_account(account_id=account, provider="max", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    for n in range(1, 103):
        add_message(store, f"page-{n}", n, account=account)
    principal = replace(store.owner(), messenger_accounts=(account,),
                        messenger_grants=({"account_ref": account, "access": "read_only", "chats": None},))
    args = {"channel": "max", "limit": 100, "ignored_chats": ["page-102"]}
    legacy = call("userio.channels.list", args, principal=principal)
    assert len(legacy["chats"]) == 99
    assert "page-102" not in {row["id"] for row in legacy["chats"]}
    filtered = call("userio.channels.list", args,
                    principal=replace(principal, hidden_chats=("page-1",)))
    assert len(filtered["chats"]) == 100
    assert not {"page-102", "page-1"} & {row["id"] for row in filtered["chats"]}


def test_filtered_adapter_runtime_error_remains_tool_result(dispatch, monkeypatch):
    from universal_userio.adapters import UnifiedChannels
    store, _, call = dispatch
    account = "chatgpt:fixture"
    store.register_account(account_id=account, provider="chatgpt", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    store.ingest(InboxMessage("chatgpt", "fixture-message", "fixture", "fixture", 1),
                 conversation_id="fixture-chat", policy=ConversationPolicy("fixture"), account_ref=account)
    def failed_read(**_):
        raise RuntimeError("synthetic read failure")
    monkeypatch.setattr(UnifiedChannels, "adapter", lambda _, channel: SimpleNamespace(read=failed_read))
    args = {"channel": "chatgpt", "chat_id": "fixture-chat"}
    old = call("userio.channels.read", args, principal=store.owner())
    filtered = call("userio.channels.read", args,
                    principal=replace(store.owner(), hidden_chats=("other-hidden",)))
    assert old["ok"] is filtered["ok"] is False
    assert old["error"] == filtered["error"] == "synthetic read failure"
