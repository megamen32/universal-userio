"""Stored conversation display parity through the existing scoped and unscoped lists."""
import json
import sys
from types import SimpleNamespace

import pytest

from universal_userio.contracts import ConversationPolicy, InboxMessage, UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def reference_stored_chat_fields(raw):
    request = json.loads(raw)
    value = request["input"]
    result = {"title":value["title"], "last_message_snippet":value["preview"][:500],
              "unread":value["unread"]}
    return json.dumps({"version":1, "request_id":request["request_id"],
                       "ok":True, "result":result}, ensure_ascii=False).encode()


def check_stored_chat_fields_consumers(tmp_path, monkeypatch, evaluator):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite")
    try:
        owner = store.owner()
        account = "telegram:123"
        store.register_account(account_id=account, provider="telegram", display_name="Fixture account",
                               can_read=True, can_reply=False, credential_ref="fixture")
        policy = ConversationPolicy("telegram")
        body = "я😀" * 260
        for cid, peer, sender, text, at in [
            ("chat-allowed","101","Allowed title","older",1),
            ("chat-allowed","101","Allowed title",body,2),
            ("chat-denied","102","Denied title","private fixture",3),
        ]:
            store.ingest(InboxMessage("telegram", f"{account}|{peer}:{at}", sender, text, float(at),
                                      peer_id=peer, conversation_kind="direct"),
                         conversation_id=cid, policy=policy, account_ref=account, user_id=owner.user_id)
        token = PersonalTokens(store).create(owner.user_id, "fixture", scope="scoped_messenger", grants=[
            {"account_ref":account, "access":"read_only",
             "chats":[{"conversation_id":"chat-allowed", "access":"read_only"}]}])["token"]
        scoped = store.authenticate_token(token)
        service = UserIOService(store, None, None)
        args = {"channel":"telegram", "limit":10}

        def chats(service, principal):
            result = UserIOMcpSurface(store, service).dispatch("userio.channels.list", args, principal=principal)
            assert result["ok"], result
            return result["chats"]
        baseline = chats(service, owner)
        allowed = next(row for row in baseline if row["id"]=="chat-allowed")
        assert allowed == {"id":"chat-allowed", "channel":"telegram", "title":"Allowed title",
                           "last_message_snippet":body[:500], "unread":2}
        assert chats(service, scoped) == [allowed]

        seen = []
        def evaluate(raw):
            request = json.loads(raw)
            assert request["operation"] == "read.project_stored_chat_fields"
            assert set(request["input"]) == {"title", "preview", "unread"}
            seen.append(request["input"])
            return evaluator(raw)
        monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
        monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=evaluate))
        selected = UserIOService(store, None, None)
        assert selected.connector_registry.read_evaluator is evaluate
        assert chats(selected, owner) == baseline
        assert sorted(item["title"] for item in seen) == ["Allowed title", "Denied title"]
        seen.clear()
        assert chats(selected, scoped) == [allowed]
        assert seen == [{"title":"Allowed title", "preview":body, "unread":2}]
    finally:
        store.close()


def test_actual_stored_list_consumers_use_selected_core(tmp_path, monkeypatch):
    check_stored_chat_fields_consumers(tmp_path, monkeypatch, reference_stored_chat_fields)


@pytest.mark.parametrize("display,identity,sender,expected", [
    ("Display", "identity", "Sender", "Display"),
    ("", "identity", "Sender", "identity"),
    (None, None, "Sender", "Sender"),
    (None, "", "", ""),
])
def test_stored_title_lexical_fallback_and_integer_count(display, identity, sender, expected):
    from universal_userio.adapters import stored_chat_fields
    row = {"display_name":display,"identity_id":identity,"sender":sender,
           "preview":None,"unread_count":17}
    result = {"title":expected,"last_message_snippet":"","unread":17}
    assert stored_chat_fields(row) == result
    assert stored_chat_fields(row, evaluator=reference_stored_chat_fields) == result


@pytest.mark.parametrize("change", [
    {"unread":True}, {"unread":0}, {"title":"different"}, {"last_message_snippet":"incorrect"},
    {"last_message_snippet":""}, {"id":"invented"},
])
def test_stored_list_invalid_selected_projection_fails_closed(change):
    from universal_userio.adapters import stored_chat_fields
    from universal_userio.rust_core_binding import CoreBindingError
    row = {"display_name":"Title","identity_id":None,"sender":"Sender","preview":"fixture","unread_count":2}
    def evaluate(raw):
        req = json.loads(raw)
        result = {"title":"Title","last_message_snippet":"fixture","unread":2}
        result.update(change)
        return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,"result":result}).encode()
    with pytest.raises(CoreBindingError):
        stored_chat_fields(row, evaluator=evaluate)


def test_connection_hides_configured_chats_from_list_search_and_read(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "hidden.sqlite")
    owner = store.owner()
    account = "telegram:hidden"
    store.register_account(account_id=account, provider="telegram", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    policy = ConversationPolicy("fixture")
    for cid, peer, body in [("private-chat", "101", "private needle"), ("visible-chat", "102", "visible needle")]:
        store.ingest(InboxMessage("telegram", f"{account}|{peer}:1", peer, body, 1,
                                  peer_id=peer, conversation_kind="direct"),
                     conversation_id=cid, policy=policy, account_ref=account,
                     user_id=owner.user_id)
    principal = UserPrincipal(owner.user_id, owner.username, owner.role, hidden_chats=("private-chat",))
    service = UserIOService(store, None, None)
    surface = UserIOMcpSurface(store, service)
    listed = surface.dispatch("userio.channels.list", {"channel": "telegram"}, principal=principal)
    assert [row["id"] for row in listed["chats"]] == ["visible-chat"]
    searched = surface.dispatch("userio.channels.search", {"query": "private needle"}, principal=principal)
    assert searched["results"] == []
    hidden = surface.dispatch("userio.channels.read", {"channel": "telegram", "chat_id": "private-chat"}, principal=principal)
    assert hidden == {"ok": False, "error": "closed for this connection"}


def test_hidden_chats_are_persisted_on_connection_token(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "hidden-token.sqlite")
    owner = store.owner()
    account = "telegram:hidden-token"
    store.register_account(account_id=account, provider="telegram", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    store.ingest(InboxMessage("telegram", f"{account}|101:1", "101", "private needle", 1,
                              peer_id="101", conversation_kind="direct"),
                 conversation_id="private-chat", policy=ConversationPolicy("fixture"),
                 account_ref=account, user_id=owner.user_id)
    store.ingest(InboxMessage("telegram", f"{account}|102:1", "102", "visible needle", 1,
                              peer_id="102", conversation_kind="direct"),
                 conversation_id="visible-chat", policy=ConversationPolicy("fixture"),
                 account_ref=account, user_id=owner.user_id)
    token = PersonalTokens(store).create(owner.user_id, "connection", hidden_chats=["old-private-chat"])["token"]
    with store._connection:
        store._connection.execute(
            "INSERT INTO phone_conversation_aliases (user_id,old_id,canonical_id) VALUES (?,?,?)",
            (owner.user_id, "old-private-chat", "private-chat"),
        )
    principal = store.authenticate_token(token)
    assert principal.hidden_chats == ("private-chat",)
    surface = UserIOMcpSurface(store, UserIOService(store, None, None))
    owner_list = surface.dispatch("userio.channels.list", {"channel": "telegram"}, principal=owner)
    assert {row["id"] for row in owner_list["chats"]} == {"private-chat", "visible-chat"}
    listed = surface.dispatch("userio.channels.list", {"channel": "telegram"}, principal=principal)
    assert [row["id"] for row in listed["chats"]] == ["visible-chat"]
    searched = surface.dispatch("userio.channels.search", {"query": "private needle"}, principal=principal)
    assert searched["results"] == []
    hidden = surface.dispatch("userio.channels.read", {"channel": "telegram", "chat_id": "private-chat"}, principal=principal)
    assert hidden == {"ok": False, "error": "closed for this connection"}


def test_hidden_chat_policy_is_reloaded_and_covers_both_dispatchers(tmp_path):
    from universal_userio.mcp_dispatch import UserIOToolDispatcher

    store = SQLiteUserIOStore(tmp_path / "policy.sqlite")
    owner = store.owner()
    account = "telegram:fixture"
    store.register_account(account_id=account, provider="telegram", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    for number, cid in enumerate(("closed-a", "closed-b", "visible"), 1):
        peer = str(number)
        store.ingest(InboxMessage("telegram", f"{account}|{peer}:1", peer, f"needle {cid}", 4 - number,
                                  peer_id=peer, conversation_kind="direct"),
                     conversation_id=cid, policy=ConversationPolicy("fixture"),
                     account_ref=account, user_id=owner.user_id)
    tokens = PersonalTokens(store)
    limited = tokens.create(owner.user_id, "fixture-limited", scope="read_only")
    control = tokens.create(owner.user_id, "fixture-control", scope="read_only")
    # The policy existed before phone grouping introduced the canonical alias.
    tokens.update_hidden_chats(owner.user_id, limited["id"], ["old-a", "closed-b"])
    assert store.authenticate_token(limited["token"]).hidden_chats == ("old-a", "closed-b")
    with store._connection:
        store._connection.execute(
            "INSERT INTO phone_conversation_aliases (user_id,old_id,canonical_id) VALUES (?,?,?)",
            (owner.user_id, "old-a", "closed-a"),
        )
    assert store.authenticate_token(limited["token"]).hidden_chats == ("closed-a", "closed-b")
    service = UserIOService(store, None, None)
    for surface in (UserIOMcpSurface(store, service), UserIOToolDispatcher(store, service)):
        tokens.update_hidden_chats(owner.user_id, limited["id"], ["closed-a", "closed-b"])

        def call(name, args, token=limited):
            principal = store.authenticate_token(token["token"])
            return surface.dispatch(name, args, principal=principal)

        assert [x["id"] for x in call("userio.channels.list", {"channel": "telegram"})["chats"]] == ["visible"]
        assert [x["id"] for x in call("userio.channels.list", {"limit": 1})["chats"]] == ["visible"]
        assert {x["id"] for x in call("userio.channels.list", {"channel": "telegram"}, control)["chats"]} == {
            "closed-a", "closed-b", "visible",
        }
        for cid in ("closed-a", "closed-b"):
            query = {"conversation_id": cid}
            assert call("userio.channels.search", query)["results"] == []
            assert [x["id"] for x in call("userio.channels.search", query, control)["results"]] == [cid]
        for cid in ("closed-a", "closed-b"):
            read = {"channel": "telegram", "chat_id": cid}
            assert call("userio.channels.read", read) == {"ok": False, "error": "closed for this connection"}
            assert call("userio.channels.read", read, control)["chat"]["id"] == cid
            assert call("userio.channels.export", {"conversation_id": cid})["error"] == "closed for this connection"
        assert call("userio.channels.read", {"channel": "telegram", "chat_id": "missing"}) == {
            "ok": False, "error": "closed for this connection",
        }
        assert call("userio.channels.read", {"channel": "telegram", "chat_id": "visible"})["chat"]["id"] == "visible"
        assert {event["message"]["text"] for event in call(
            "userio.messenger.events", {"account_ref": account, "after": 0}
        )["events"]} == {"needle visible"}
        assert {event["conversation_id"] for event in call("userio.workspace.poll", {"after": 0})["events"]} == {"visible"}
        assert {m["conversation_id"] for m in call("userio.inbox.list_new", {})["messages"]} == {"visible"}
        assert [m["conversation_id"] for m in call("userio.inbox.list_new", {"limit": 1})["messages"]] == ["visible"]
        tokens.update_hidden_chats(owner.user_id, limited["id"], ["closed-b"])
        assert call("userio.channels.read", {"channel": "telegram", "chat_id": "closed-a"})["chat"]["id"] == "closed-a"
        args = {"channel": "telegram", "limit": 1, "ignored_chats": ["old-a"]}
        assert [x["id"] for x in call("userio.channels.list", args)["chats"]] == ["visible"]
        assert [m["conversation_id"] for m in call("userio.inbox.list_new", args)["messages"]] == ["visible"]
        search = {"conversation_id": "closed-a", "ignored_chats": ["old-a"]}
        assert call("userio.channels.search", search)["results"] == []

        # The caller-only exclusion is not an access-control policy, but old
        # and canonical IDs should still produce the same legacy page.
        for name, key in (("userio.channels.list", "chats"), ("userio.inbox.list_new", "messages")):
            legacy = {"channel": "telegram", "limit": 1}
            old = call(name, {**legacy, "ignored_chats": ["old-a"]}, control)
            canonical = call(name, {**legacy, "ignored_chats": ["closed-a"]}, control)
            assert old[key] == canonical[key]
        for name, args in (
                ("userio.channels.search", {"conversation_id": "closed-a"}),
                ("userio.channels.read", {"channel": "telegram", "chat_id": "closed-a"}),
                ("userio.conversation.get", {"conversation_id": "closed-a"})):
            old = call(name, {**args, "ignored_chats": ["old-a"]}, control)
            canonical = call(name, {**args, "ignored_chats": ["closed-a"]}, control)
            assert old == canonical


@pytest.mark.parametrize("channel", ["telegram", "max"])
def test_hidden_chat_is_rejected_before_configured_connector_read(tmp_path, channel):
    from universal_userio.mcp_dispatch import UserIOToolDispatcher

    store = SQLiteUserIOStore(tmp_path / "connector-read.sqlite")
    owner = store.owner()
    account = f"{channel}:fixture"
    store.register_account(account_id=account, provider=channel, display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    for peer, chat_id in (("101", "hidden"), ("102", "visible")):
        store.ingest(InboxMessage(channel, f"{account}|{peer}:1", peer, "fixture", 1,
                                  peer_id=peer, conversation_kind="direct"),
                     conversation_id=chat_id, policy=ConversationPolicy("fixture"),
                     account_ref=account, user_id=owner.user_id)

    reads = []

    def read(user_id, account_ref, target):
        assert (user_id, account_ref) == (owner.user_id, account)
        reads.append(target)
        return {"chat": {"id": target["chat_id"]}}

    service = UserIOService(store, None, None)
    service.connector_registry = SimpleNamespace(
        registrations=True, has_account=lambda uid, ref: (uid, ref) == (owner.user_id, account), read=read,
    )
    principal = UserPrincipal(owner.user_id, owner.username, owner.role, hidden_chats=("hidden",))
    for dispatcher in (UserIOMcpSurface(store, service), UserIOToolDispatcher(store, service)):
        reads.clear()
        for target in ({"chat_id": "hidden"}, {"message_id": f"{account}|101:1"}):
            assert dispatcher.dispatch("userio.channels.read", {"channel": channel, **target},
                                       principal=principal) == {"ok": False, "error": "closed for this connection"}
        assert reads == []
        assert dispatcher.dispatch("userio.channels.read", {"channel": channel, "chat_id": "visible"},
                                   principal=principal)["chat"]["id"] == "visible"
        assert reads == [{"chat_id": "visible"}]


def test_hidden_chat_is_rejected_before_direct_export(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "direct-export.sqlite")
    owner = store.owner()
    account = "telegram:fixture-export"
    store.register_account(account_id=account, provider="telegram", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture")
    hidden_id = "fixture-hidden-export"
    store.ingest(InboxMessage("telegram", f"{account}|101:1", "101", "fixture", 1,
                              peer_id="101", conversation_kind="direct"),
                 conversation_id=hidden_id, policy=ConversationPolicy("fixture"),
                 account_ref=account, user_id=owner.user_id)
    principal = UserPrincipal(owner.user_id, owner.username, owner.role, hidden_chats=(hidden_id,))
    calls = []

    def unexpected_export(*args, **kwargs):
        calls.append((args, kwargs))
        return {"markdown": "must-not-be-read"}

    monkeypatch.setattr("universal_userio.chat_export.export_conversation", unexpected_export)
    service = UserIOService(store, None, None)
    for dispatcher in (UserIOMcpSurface(store, service),
                       __import__("universal_userio.mcp_dispatch", fromlist=["UserIOToolDispatcher"]).UserIOToolDispatcher(store, service)):
        result = dispatcher.dispatch("userio.channels.export", {"conversation_id": hidden_id},
                                     principal=principal)
        assert result == {"ok": False, "error": "closed for this connection"}
    assert calls == []
