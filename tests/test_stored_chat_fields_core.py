"""Stored conversation display parity through the existing scoped and unscoped lists."""
import json
import sys
from types import SimpleNamespace

import pytest

from universal_userio.contracts import ConversationPolicy, InboxMessage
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
