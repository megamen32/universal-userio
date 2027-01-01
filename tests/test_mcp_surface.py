from __future__ import annotations

import base64
import json
from io import StringIO
import pytest

from universal_userio.contracts import ChannelFile, InboxMessage
from universal_userio.adapters import TelegramChannelAdapter
from universal_userio.mcp_http import McpHttpEndpoint
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import StdioJsonRpcTransport
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, **_kwargs): return "AI draft"


class Outbox:
    def __init__(self): self.calls = []
    def send_reply(self, **kwargs): self.calls.append(kwargs); return "receipt"


def test_channels_list_honors_conversation_id_scope(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    selected_id, _ = service.receive(
        InboxMessage("telegram", "selected", "Selected", "fixture one", 1.0),
        route_id="telegram",
    )
    other_id, _ = service.receive(
        InboxMessage("telegram", "other", "Other", "fixture two", 2.0),
        route_id="telegram",
    )
    surface = UserIOMcpSurface(store, service)

    result = surface.dispatch("userio.channels.list", {
        "channel": "telegram", "conversation_ids": [selected_id],
    })

    assert [chat["id"] for chat in result["chats"]] == [selected_id]


def test_mcp_read_includes_image_content_by_default_and_reports_audio_status(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "media-read.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, _ = service.receive(InboxMessage(
        "telegram", "tg:photo-1", "Alice", "Посмотри сюда", 1.0,
        attachments=(
            {"kind": "photo", "content_type": "image/png", "filename": "photo.png", "idx": 0},
            {"kind": "voice", "content_type": "audio/ogg", "filename": "voice.ogg",
             "idx": 1, "transcription_status": "not_requested", "transcript": ""},
        ),
    ), route_id="telegram")
    monkeypatch.setattr(TelegramChannelAdapter, "download_for_ai", lambda self, **_kwargs:
                        ChannelFile("photo.png", "image/png", b"\x89PNG\r\n\x1a\nfixture"))
    surface = UserIOMcpSurface(store, service)

    response = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "userio.channels.read", "arguments": {
            "channel": "telegram", "chat_id": conversation_id,
        }, "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
        }},
    })

    result = response["result"]
    assert result["resultType"] == "complete"
    image = next(block for block in result["content"] if block["type"] == "image")
    assert not any(block["type"] == "audio" for block in result["content"])
    assert image["data"] == base64.b64encode(b"\x89PNG\r\n\x1a\nfixture").decode()
    assert image["mimeType"] == "image/png"
    delivery = result["structuredContent"]["media_delivery"]
    photo=next(item for item in delivery if item["kind"] == "photo")
    assert photo["image_included"] is True
    assert photo["file_ref"].startswith("telegram:")
    voice_status = next(item for item in delivery if item["kind"] == "voice")
    assert voice_status["transcription_status"] == "not_requested"
    assert voice_status["delivery_note"] == "Аудио не отправлено модели; транскрипции нет."


def test_mcp_read_can_opt_out_of_image_bytes_without_hiding_media_status(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "media-opt-out.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, _ = service.receive(InboxMessage(
        "telegram", "tg:photo-2", "Alice", "Что на фото?", 1.0,
        attachments=({"kind": "photo", "content_type": "image/jpeg", "filename": "photo.jpg", "idx": 0},),
    ), route_id="telegram")
    calls = []
    monkeypatch.setattr(TelegramChannelAdapter, "download_for_ai", lambda self, **kwargs:
                        calls.append(kwargs) or ChannelFile("photo.jpg", "image/jpeg", b"\xff\xd8\xfffixture"))
    surface = UserIOMcpSurface(store, service)

    response = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "userio.channels.read", "arguments": {
            "channel": "telegram", "chat_id": conversation_id, "include_images": False,
        }},
    })

    result = response["result"]
    assert not any(block["type"] == "image" for block in result["content"])
    assert calls == []
    assert result["structuredContent"]["media_delivery"][0]["image_included"] is False
    assert result["structuredContent"]["media_delivery"][0]["opted_out"] is True


def test_telegram_download_can_open_document_as_mcp_resource(tmp_path,monkeypatch):
    store=SQLiteUserIOStore(tmp_path/"mcp-document.sqlite3")
    service=UserIOService(store,Generator(),Outbox())
    monkeypatch.setattr(TelegramChannelAdapter,"download_for_ai",lambda self,**kwargs:
        ChannelFile("contract.txt","text/plain",b"Payment is due on Friday."))
    surface=UserIOMcpSurface(store,service)
    response=json_rpc_response(surface,{
        "jsonrpc":"2.0","id":4,"method":"tools/call",
        "params":{"name":"userio.channels.download","arguments":{
            "file_ref":"telegram:tg:document-4","mode":"mcp_resource"},"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{},
            "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"}}}})
    result=response["result"]
    assert result["resultType"]=="complete"
    assert "Payment is due on Friday." in next(block["text"] for block in result["content"] if block["type"]=="text")
    resource=next(block["resource"] for block in result["content"] if block["type"]=="resource")
    assert resource["mimeType"]=="text/plain"
    assert base64.b64decode(resource["blob"])==b"Payment is due on Friday."
    assert result["structuredContent"]["file"]["delivery"]=="embedded_resource"


def test_channels_list_tool_documents_mcp_result_envelope_for_search_consumers(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))
    tools = surface.dispatch("tools/list", {}, principal=store.owner())["tools"]
    description = next(item["description"] for item in tools if item["name"] == "userio.channels.list")
    read_spec = next(item for item in tools if item["name"] == "userio.channels.read")
    download_spec = next(item for item in tools if item["name"] == "userio.channels.download")
    from universal_userio.mcp_catalog import TOOL_SPECS as MODULAR_TOOL_SPECS
    modular_description = next(item.description for item in MODULAR_TOOL_SPECS if item.name == "userio.channels.list")

    assert "structuredContent.chats" in description
    assert "top-level" in description
    assert "structuredContent.chats" in modular_description
    assert "top-level" in modular_description
    assert read_spec["inputSchema"]["properties"]["include_images"]["default"] is True
    assert "include_images=false" in read_spec["description"]
    assert read_spec["annotations"]["readOnlyHint"] is True
    assert download_spec["inputSchema"]["properties"]["mode"]["enum"]==["base64","mcp_resource"]
    assert download_spec["inputSchema"]["properties"]["attachment_index"]["maximum"]==7

def test_mcp_tool_annotations_mark_proven_reads_and_keep_catalog_stable(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "annotations.sqlite3")
    owner = store.seed_owner("annotations-owner", "fixture-password-123")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()), principal=owner)
    tools = surface.dispatch("tools/list", {}, principal=owner)["tools"]
    by_name = {tool["name"]: tool for tool in tools}

    from universal_userio.mcp_annotations import PROVEN_READ_TOOLS
    from universal_userio.mcp_surface import TOOL_SPECS
    from universal_userio.token_permissions import READ_ONLY_TOOLS
    import copy
    from universal_userio.contracts import UserPrincipal

    # The manifest covers exactly the registered catalog, and every
    # descriptor carries explicit annotations so a missing annotation can
    # never make a proven read appear as a write to MCP clients.
    assert {tool["name"] for tool in tools} == {spec.name for spec in TOOL_SPECS}
    for tool in tools:
        name, annotations = tool["name"], tool["annotations"]
        read_only = name in PROVEN_READ_TOOLS
        assert annotations["readOnlyHint"] is read_only
        assert annotations["destructiveHint"] is (not read_only)
        assert annotations["idempotentHint"] is read_only
        assert annotations["openWorldHint"] is (not read_only)

    for name in ("search", "fetch", "userio.channels.read", "userio.accounts.list",
                 "userio.messenger.question.audit", "userio.profile_share.audit"):
        assert by_name[name]["annotations"]["readOnlyHint"] is True

    # Mutations and read-like handlers whose branches were not verified pure
    # (provider import, ASR/STT, ImportContacts) keep conservative metadata.
    for name in ("userio.messages.send", "userio.contacts.resolve",
                 "userio.messenger.history", "userio.messenger.resolve",
                 "userio.messenger.has_contacted", "userio.messenger.media",
                 "userio.channels.download", "userio.workspace.claim",
                 "userio.message.mark_seen"):
        assert by_name[name]["annotations"]["readOnlyHint"] is False

    for name in ("userio.conversation.delete_local", "userio.draft.delete"):
        assert by_name[name]["annotations"]["destructiveHint"] is True
        assert by_name[name]["annotations"]["readOnlyHint"] is False

    # Descriptor metadata stays separate from the credential allowlist in
    # both directions: a SELECT-only handler outside READ_ONLY_TOOLS is
    # annotated read, and an allowlisted mixed handler is not.
    assert "userio.messenger.question.audit" not in READ_ONLY_TOOLS
    assert "userio.messenger.history" in READ_ONLY_TOOLS

    # search/fetch keep their structured output for open-world clients.
    assert by_name["search"]["outputSchema"] == {
        "type": "object",
        "properties": {"results": {"type": "array", "items": {"type": "object",
            "properties": {"id": {"type": "string"}, "title": {"type": "string"},
                           "url": {"type": "string"}},
            "required": ["id", "title", "url"]}}},
        "required": ["results"],
    }
    assert by_name["fetch"]["outputSchema"] == {
        "type": "object",
        "properties": {"id": {"type": "string"}, "title": {"type": "string"},
                       "text": {"type": "string"}, "url": {"type": "string"},
                       "metadata": {"type": "object"}},
        "required": ["id", "title", "text", "url"],
    }

    # Legacy and modern tools/list envelopes serve identical descriptors.
    legacy = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
    assert legacy["result"]["tools"] == tools
    modern = json_rpc_response(surface, _modern_mcp_request(2, "tools/list"))
    assert modern["result"]["resultType"] == "complete"
    assert modern["result"]["tools"] == tools

    # Owner -> read-only filtered -> owner: authorization filtering must not
    # mutate shared descriptors, and visibility stays allowlist-scoped.
    owner_before = copy.deepcopy(tools)
    reader = UserPrincipal(owner.user_id, "reader", "reader", read_only=True)
    filtered = surface.dispatch("tools/list", {}, principal=reader)["tools"]
    assert filtered
    assert {tool["name"] for tool in filtered} <= READ_ONLY_TOOLS
    assert surface.dispatch("tools/list", {}, principal=owner)["tools"] == owner_before



@pytest.mark.parametrize("query", ["Семерин", "Дмитрий"])
def test_channels_search_returns_conversations_in_chats_for_reading(tmp_path, query) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    selected_id, _ = service.receive(
        InboxMessage("telegram", "target", "Дмитрий Семерин", "Нужная переписка", 1.0),
        route_id="telegram",
    )
    service.receive(
        InboxMessage("telegram", "other", "Анна Иванова", "Другая переписка", 2.0),
        route_id="telegram",
    )
    surface = UserIOMcpSurface(store, service)

    found = surface.dispatch("userio.channels.list", {
        "channel": "telegram", "limit": 30, "search": query,
        "scope": "conversation", "mode": "text",
    })

    assert [chat["id"] for chat in found["chats"]] == [selected_id]
    assert found["chats"][0]["title"] == "Дмитрий Семерин"
    assert found["chats"][0]["channel"] == "telegram"
    history = surface.dispatch("userio.channels.read", {
        "channel": "telegram", "chat_id": found["chats"][0]["id"],
    })
    assert history["chat"]["messages"][0]["body"] == "Нужная переписка"


def test_http_mcp_stream_emits_ready_before_waiting_for_updates(
    tmp_path, monkeypatch
) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    endpoint = McpHttpEndpoint(
        UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))
    )
    monkeypatch.setattr(
        endpoint._subscriptions,
        "wait",
        lambda *_args, **_kwargs: (_ for _ in ()).throw(
            AssertionError("wait happened before ready was consumed")
        ),
    )
    stream = endpoint.event_stream(store.owner())

    ready = next(stream)

    assert b'"method":"userio/ready"' in ready
    stream.close()


@pytest.mark.parametrize("field,value", [
    ("expected_text", "stale reply"),
    ("expected_chat_id", "another conversation"),
    ("expected_attachments", ["unexpected-file"]),
])
def test_approve_rejects_stale_snapshot_before_provider(tmp_path, field, value):
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    store.register_account(account_id="matrix:1", provider="matrix", display_name="Matrix",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="connector:matrix", user_id=store.default_user_id)
    conversation, _ = service.receive(InboxMessage("matrix", "1", "anna", "hello", 1.0),
                                      route_id="reply", account_ref="matrix:1")
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation, "text": "exact reply",
        "request_id": "mcp-stale-snapshot-0001"})["draft_id"]
    args = {"draft_id": draft, "confirm": True, "expected_text": "exact reply",
            "expected_chat_id": conversation, "expected_attachments": []}
    args[field] = value
    result = surface.dispatch("userio.messages.send", args)
    assert result == {"ok": False, "error": "draft_snapshot_conflict"}
    assert outbox.calls == []
    assert store.draft(draft).status == "proposed"


def test_matching_snapshot_claim_blocks_edit_and_duplicate_send(tmp_path):
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    store.register_account(account_id="matrix:1", provider="matrix", display_name="Matrix",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="connector:matrix", user_id=store.default_user_id)
    conversation, _ = service.receive(InboxMessage("matrix", "1", "anna", "hello", 1.0, peer_id="synthetic-room"),
                                      route_id="reply", account_ref="matrix:1")
    class SyntheticRegistry:
        def has_account(self, user, account): return account == 'matrix:1'
        def select_with_capabilities(self, user, account, operation): return self, [operation]
        def execute(self, user, account, operation, target, request_id=None, connector=None):
            return {'status': 'sent', 'peer_ref': target['peer_ref'],
                    'message_ref': outbox.send_reply()}
    service.connector_registry = SyntheticRegistry()
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation, "text": "exact reply",
        "request_id": "mcp-matching-snapshot-0001"})["draft_id"]
    args = {"draft_id": draft, "confirm": True, "expected_text": "exact reply",
            "expected_chat_id": conversation, "expected_attachments": []}
    other_store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    def sending(**kwargs):
        with pytest.raises(ValueError):
            other_store.update_draft(draft, body="racing edit")
        with pytest.raises(ValueError):
            other_store.delete_draft(draft)
        with pytest.raises(ValueError):
            other_store.delete_conversation(conversation)
        assert other_store.set_conversation_account(conversation, "different-account") is False
        again = surface.dispatch("userio.messages.send", args)
        assert again["ok"] is False
        outbox.calls.append(kwargs)
        return "receipt"
    outbox.send_reply = sending
    sent = surface.dispatch("userio.messages.send", args)
    assert sent["sent"] is True
    assert sent["receipt"] == "receipt"
    assert len(outbox.calls) == 1
    assert surface.dispatch("userio.messages.send", args)["sent"] is True
    assert len(outbox.calls) == 1


@pytest.mark.parametrize("fail_receipt", [False, True])
def test_uncertain_delivery_keeps_claim_and_blocks_retry(tmp_path, fail_receipt):
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    store.register_account(account_id="matrix:1", provider="matrix", display_name="Matrix",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="connector:matrix", user_id=store.default_user_id)
    conversation, _ = service.receive(InboxMessage("matrix", "1", "anna", "hello", 1.0, peer_id='synthetic-room'),
                                      route_id="reply", account_ref="matrix:1")
    class SyntheticRegistry:
        def has_account(self, user, account): return account == 'matrix:1'
        def select_with_capabilities(self, user, account, operation): return self, [operation]
        def execute(self, user, account, operation, target, request_id=None, connector=None):
            return {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': outbox.send_reply()}
    service.connector_registry = SyntheticRegistry()
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation, "text": "exact reply",
        "request_id": "mcp-uncertain-delivery-0001"})["draft_id"]
    args = {"draft_id": draft, "confirm": True, "expected_text": "exact reply",
            "expected_chat_id": conversation, "expected_attachments": []}
    assert store.set_conversation_account(conversation, "different-account") is False
    def fail(*_args, **_kwargs):
        raise RuntimeError("acceptance outcome uncertain")
    if fail_receipt:
        store.approve = fail
    else:
        def accepted_then_timeout(**kwargs):
            outbox.calls.append(kwargs)
            fail()
        outbox.send_reply = accepted_then_timeout
    assert surface.dispatch("userio.messages.send", args)["ok"] is False
    assert store.draft(draft).status == "sending"
    assert surface.dispatch("userio.messages.send", args)["ok"] is False
    assert len(outbox.calls) == 1


def test_unconfigured_provider_releases_claim_before_io(tmp_path):
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    store.register_account(account_id="gmail-test", provider="gmail", display_name="Gmail",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="himalaya:gmail", user_id=store.default_user_id)
    conversation, _ = service.receive(InboxMessage("gmail", "1", "anna", "hello", 1.0),
                                      route_id="reply", account_ref="gmail-test")
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation, "text": "exact reply",
        "request_id": "mcp-unconfigured-provider-0001"})["draft_id"]
    # The reviewed snapshot is mandatory, so an incomplete one is refused
    # before the provider is even considered.
    incomplete = surface.dispatch("userio.messages.send", {"draft_id": draft, "confirm": True})
    assert incomplete["ok"] is False
    assert incomplete["error"] == "complete_draft_snapshot_required"
    assert store.draft(draft).status == "proposed"
    assert outbox.calls == []

    # With the complete snapshot the send is attempted, and an unconfigured
    # provider releases the claim before any provider IO.
    refused = surface.dispatch("userio.messages.send", {
        "draft_id": draft, "confirm": True, "expected_text": "exact reply",
        "expected_chat_id": conversation, "expected_attachments": []})
    assert refused["ok"] is False
    assert store.draft(draft).status == "proposed"
    assert outbox.calls == []


def test_mcp_reads_edits_and_sends_only_after_exact_confirmation(tmp_path) -> None:
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    store.register_account(account_id="telegram:1", provider="telegram", display_name="Telegram",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="telegram-qr:account-1", user_id=store.default_user_id)
    message = InboxMessage("telegram", "1", "anna", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram-reply", account_ref="telegram:1")
    surface = UserIOMcpSurface(store, service)

    listed = surface.dispatch("userio.inbox.list_new", {})
    prepared = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation_id, "text": "manual reply",
        "request_id": "mcp-read-edit-send-0001"})
    draft = prepared["draft_id"]
    edited = surface.dispatch("userio.draft.update", {"draft_id": draft, "body": "edited reply"})
    denied = surface.dispatch("userio.messages.send", {"draft_id": draft, "confirm": False})
    # An approved send carries the exact reviewed draft. A partial snapshot
    # cannot prove the draft did not change since it was reviewed.
    incomplete = surface.dispatch("userio.messages.send", {
        "draft_id": draft, "confirm": True, "expected_text": "edited reply"})
    sent = surface.dispatch("userio.messages.send", {
        "draft_id": draft, "confirm": True, "expected_text": "edited reply",
        "expected_chat_id": conversation_id, "expected_attachments": []})

    assert listed["messages"][0]["sender"] == "anna"
    assert edited["draft"]["body"] == "edited reply"
    assert denied["error"] == "exact_confirmation_required"
    assert incomplete["error"] == "complete_draft_snapshot_required"
    assert sent["draft"]["status"] == "approved"
    assert outbox.calls[0]["body"] == "edited reply"


def test_mcp_lists_new_messages_for_one_channel_without_marking_seen(tmp_path) -> None:
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    service.receive(InboxMessage("telegram", "tg-1", "anna", "telegram unread", 1.0), route_id="telegram")
    service.receive(InboxMessage("matrix", "mx-1", "bob", "matrix unread", 2.0), route_id="matrix")
    surface = UserIOMcpSurface(store, service)

    result = surface.dispatch("userio.inbox.list_new", {"channel": "telegram", "limit": 10})

    assert [message["source"] for message in result["messages"]] == ["telegram"]
    assert store.new_messages(limit=10)[0]["source"] == "matrix"


def test_mcp_transport_advertises_tools_and_local_delete_is_explicit(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, _ = service.receive(InboxMessage("vk", "1", "anna", "hello", 1.0), route_id="vk")
    input_stream = StringIO('{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}\n')
    output_stream = StringIO()
    StdioJsonRpcTransport(UserIOMcpSurface(store, service), input_stream, output_stream).serve()

    assert "userio.messages.send" in output_stream.getvalue()
    assert UserIOMcpSurface(store, service).dispatch("userio.conversation.delete_local", {"conversation_id": conversation_id, "confirm": True})["scope"] == "local_userio_only"
    assert store.conversation(conversation_id) is None


def test_mcp_tool_call_uses_standard_content_result(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    input_stream = StringIO(
        '{"jsonrpc":"2.0","id":1,"method":"tools/call",'
        '"params":{"name":"userio.channels.list","arguments":{}}}\n'
    )
    output_stream = StringIO()

    StdioJsonRpcTransport(UserIOMcpSurface(store, service), input_stream, output_stream).serve()

    result = __import__("json").loads(output_stream.getvalue())["result"]
    assert result["content"][0]["type"] == "text"
    assert result["structuredContent"] == {"ok": True, "chats": []}


def test_mcp_initialize_does_not_claim_support_for_the_modern_protocol(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, _ = service.receive(
        InboxMessage("telegram", "mcp2-1", "anna", "modern hello", 1.0), route_id="telegram"
    )
    surface = UserIOMcpSurface(store, service)

    from universal_userio.mcp_transport import json_rpc_response
    initialized = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2026-07-28", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}},
    })
    assert initialized["result"]["protocolVersion"] == "2024-11-05"
    assert "resources" in initialized["result"]["capabilities"]

    resources = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 2, "method": "resources/list", "params": {}})
    assert "userio://inbox/unread" in [item["uri"] for item in resources["result"]["resources"]]
    templates = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 3, "method": "resources/templates/list", "params": {}})
    assert templates["result"]["resourceTemplates"][0]["uriTemplate"] == "userio://conversations/{conversationId}"

    read = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 4, "method": "resources/read",
        "params": {"uri": f"userio://conversations/{conversation_id}"},
    })
    payload = __import__("json").loads(read["result"]["contents"][0]["text"] )
    assert payload["conversation"]["messages"][0]["body"] == "modern hello"


def _modern_mcp_request(request_id, method, params=None):
    params = dict(params or {})
    params["_meta"] = {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "test-client", "version": "1"},
    }
    return {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}


def test_mcp_latest_discovery_and_stateless_tool_calls(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "mcp-latest.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    surface = UserIOMcpSurface(store, service)

    discovered = json_rpc_response(surface, _modern_mcp_request(1, "server/discover"))
    assert discovered["result"]["supportedVersions"] == ["2026-07-28"]
    assert discovered["result"]["resultType"] == "complete"
    assert discovered["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "universal-userio"
    assert "subscribe" not in discovered["result"]["capabilities"].get("resources", {})

    listed = json_rpc_response(surface, _modern_mcp_request(2, "tools/list"))
    assert listed["result"]["resultType"] == "complete"
    assert listed["result"]["ttlMs"] == 300000
    assert listed["result"]["cacheScope"] == "public"
    assert listed["result"]["tools"]

    called = json_rpc_response(surface, _modern_mcp_request(3, "tools/call", {
        "name": "userio.channels.list", "arguments": {"channel": "telegram"},
    }))
    assert called["result"]["resultType"] == "complete"
    assert any(block["type"] == "text" for block in called["result"]["content"])


def test_mcp_latest_requires_metadata_and_rejects_unsupported_version(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "mcp-latest-errors.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))

    missing = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {},
    })
    assert missing["error"]["code"] == -32600

    unsupported = _modern_mcp_request(2, "tools/list")
    unsupported["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = "1900-01-01"
    error = json_rpc_response(surface, unsupported)
    assert error["error"]["code"] == -32022
    assert error["error"]["data"] == {
        "supported": ["2026-07-28"], "requested": "1900-01-01",
    }
    assert json_rpc_response(surface, _modern_mcp_request(3, "initialize"))["error"]["code"] == -32601
    assert json_rpc_response(surface, _modern_mcp_request(4, "ping"))["error"]["code"] == -32601


def test_stdio_mcp_latest_serves_discovery_and_tool_call(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "mcp-latest-stdio.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))
    requests = [
        _modern_mcp_request(1, "server/discover"),
        _modern_mcp_request(2, "tools/call", {
            "name": "userio.channels.list", "arguments": {"channel": "telegram"},
        }),
    ]
    source = StringIO("".join(json.dumps(item) + "\n" for item in requests))
    sink = StringIO()

    StdioJsonRpcTransport(surface, source, sink).serve()

    results = [json.loads(line)["result"] for line in sink.getvalue().splitlines()]
    assert results[0]["supportedVersions"] == ["2026-07-28"]
    assert results[1]["resultType"] == "complete"
    assert results[1]["structuredContent"]["chats"] == []
def test_mcp2_resource_subscription_receives_update(tmp_path) -> None:
    from universal_userio.mcp_transport import ResourceSubscriptionHub, json_rpc_response
    from universal_userio.contracts import UserPrincipal
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    surface = UserIOMcpSurface(store, service)
    hub = ResourceSubscriptionHub()
    principal = UserPrincipal(store.default_user_id, "owner", "owner")
    subscribed = json_rpc_response(surface, {"jsonrpc":"2.0","id":1,"method":"resources/subscribe","params":{"uri":"userio://inbox/unread"}}, principal=principal, subscription_hub=hub)
    assert subscribed["result"] == {}
    service.add_inbound_listener(lambda user_id, _cid, _msg: hub.publish(user_id, "userio://inbox/unread"))
    service.receive(InboxMessage("telegram","sub-1","anna","wake me",1.0), route_id="telegram")
    event = hub.wait(store.default_user_id, timeout=0.1)
    assert event["method"] == "notifications/resources/updated"
    assert event["params"]["uri"] == "userio://inbox/unread"


def test_send_tool_visibility_is_per_user(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    surface = UserIOMcpSurface(store, service)
    user, _ = store.create_user("reader_user", "reader-password")
    store.set_user_preference("send_enabled", "0", user_id=user.user_id)
    owner = store.owner()
    owner_tools = {t["name"] for t in surface.dispatch("tools/list", {}, principal=owner)["tools"]}
    reader_tools = {t["name"] for t in surface.dispatch("tools/list", {}, principal=user)["tools"]}
    assert "userio.messages.send" in owner_tools
    assert "userio.messages.send" not in reader_tools


def test_mcp2_resource_unsubscribe_stops_updates(tmp_path) -> None:
    from universal_userio.mcp_transport import ResourceSubscriptionHub, json_rpc_response
    from universal_userio.contracts import UserPrincipal
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))
    hub = ResourceSubscriptionHub()
    principal = UserPrincipal(store.default_user_id, "owner", "owner")
    for method in ("resources/subscribe", "resources/unsubscribe"):
        response = json_rpc_response(surface, {"jsonrpc":"2.0","id":1,"method":method,"params":{"uri":"userio://inbox/unread"}}, principal=principal, subscription_hub=hub)
        assert response["result"] == {}
    hub.publish(store.default_user_id, "userio://inbox/unread")
    assert hub.wait(store.default_user_id, timeout=0.01) is None


def test_mcp_user_capabilities_filter_tools_resources_and_subscribe(tmp_path) -> None:
    from universal_userio.mcp_transport import ResourceSubscriptionHub, json_rpc_response
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    user, _ = store.create_user("limited_user", "limited-password")
    surface = UserIOMcpSurface(store, service)
    hub = ResourceSubscriptionHub()

    store.set_user_capability("download", False, user_id=user.user_id)
    store.set_user_capability("send", False, user_id=user.user_id)
    tools = {item["name"] for item in surface.dispatch("tools/list", {}, principal=user)["tools"]}
    assert "userio.channels.read" in tools
    assert "userio.channels.download" not in tools
    assert "userio.messages.send" not in tools
    assert "userio.messages.prepare" not in tools
    assert "userio.workspace.policy.get" in tools
    assert "userio.workspace.policy.chats.list" in tools
    assert "userio.workspace.policy.set_default" not in tools
    assert "userio.workspace.policy.telegram_bots.set" not in tools
    assert "userio.workspace.policy.chats.set" not in tools
    assert "userio.workspace.exclusions.add" not in tools
    assert "userio.workspace.exclusions.remove" not in tools

    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    modular = UserIOToolDispatcher(store, service)
    for name, arguments in (
        ("userio.workspace.policy.set_default", {
            "conversation_kind": "group", "enabled": True,
        }),
        ("userio.workspace.policy.telegram_bots.set", {"enabled": True}),
        ("userio.workspace.policy.chats.set", {
            "conversation_id": "missing", "action": "ignore",
        }),
        ("userio.workspace.exclusions.add", {
            "conversation_id": "missing",
        }),
    ):
        assert modular.dispatch(name, arguments, principal=user) == {
            "ok": False, "error": "send_capability_disabled",
        }

    store.set_user_capability("subscribe", False, user_id=user.user_id)
    init = json_rpc_response(surface, {
        "jsonrpc":"2.0", "id":1, "method":"initialize",
        "params":{"protocolVersion":"2026-07-28"},
    }, principal=user, subscription_hub=hub)
    assert init["result"]["capabilities"]["resources"]["subscribe"] is False
    denied = json_rpc_response(surface, {
        "jsonrpc":"2.0", "id":2, "method":"resources/subscribe",
        "params":{"uri":"userio://inbox/unread"},
    }, principal=user, subscription_hub=hub)
    assert denied["error"]["message"] == "subscribe capability disabled"

    store.set_user_capability("read", False, user_id=user.user_id)
    assert surface.resource_manifest(principal=user)["resources"] == []
    tools = {item["name"] for item in surface.dispatch("tools/list", {}, principal=user)["tools"]}
    assert "userio.channels.read" not in tools
    assert "userio.accounts.list" not in tools


def test_matrix_is_a_first_class_userio_channel(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, _ = service.receive(InboxMessage("matrix", "mx-1", "@anna:example.org", "matrix hello", 1.0), route_id="matrix")
    surface = UserIOMcpSurface(store, service)
    listed = surface.dispatch("userio.channels.list", {"channel":"matrix"})
    assert listed["ok"] is True
    assert listed["chats"][0]["id"] == conversation_id
    read = surface.dispatch("userio.channels.read", {"channel":"matrix", "chat_id":conversation_id})
    assert read["chat"]["messages"][0]["body"] == "matrix hello"


class SmsGateway:
    def __init__(self): self.sent = []
    def inbound(self): return []
    def send(self, *, to, body, **_kwargs): self.sent.append((to, body)); return "sms-receipt-1"


def test_mcp_send_draft_states_approval_need_and_approve_returns_receipt(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    gateway = SmsGateway()
    service = UserIOService(
        store, Generator(), Outbox(), sms_gateway=gateway,
        sms_user_id=store.default_user_id, sms_route_id="sms", sms_manual_approve=True,
    )
    store.register_account(account_id="sms:device", provider="sms", display_name="Телефон",
                           enabled=True, can_read=True, can_reply=True,
                           credential_ref="sms-native:default", user_id=store.default_user_id)
    conversation_id, _ = service.receive(
        InboxMessage("sms", "sms-1", "+15551234567", "hello", 1.0), route_id="sms",
        account_ref="sms:device",
    )
    surface = UserIOMcpSurface(store, service)

    # The current compose contract: prepare states that approval is required
    # and nothing reaches the provider before the reviewed send.
    queued = surface.dispatch("userio.messages.prepare", {
        "conversation_id": conversation_id, "text": "manual reply",
        "request_id": "mcp-sms-approval-0001",
    })
    assert queued["ok"] is True
    assert queued["status"] == "proposed"
    assert queued["approval_required"] is True
    assert queued["channel"] == "sms"
    assert gateway.sent == []

    sent = surface.dispatch("userio.messages.send", {
        "draft_id": queued["draft_id"], "confirm": True,
        "expected_text": queued["body"], "expected_chat_id": conversation_id,
        "expected_attachments": [],
    })
    assert sent["sent"] is True
    assert sent["receipt"] == "sms-receipt-1"
    assert sent["delivery_note"].startswith("Android gateway accepted")
    assert gateway.sent == [("+15551234567", "manual reply")]


def test_workspace_poll_is_durable_user_scoped_and_does_not_mark_seen(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    surface = UserIOMcpSurface(store, service)
    reader, _ = store.create_user("airlock_reader", "reader-password")
    conversation_id, accepted = service.receive(
        InboxMessage("telegram", "airlock-event-1", "anna", "hello", 1.0,
                     conversation_kind="direct"),
        route_id="telegram",
    )

    first = surface.dispatch(
        "userio.workspace.poll", {"after": 0, "limit": 10}
    )
    repeated = surface.dispatch(
        "userio.workspace.poll", {"after": first["cursor"], "limit": 10}
    )
    isolated = surface.dispatch(
        "userio.workspace.poll", {"after": 0, "limit": 10}, principal=reader
    )

    assert accepted is True
    assert first["schema"] == "universal.workspace-events.v1"
    assert first["events"] == [{
        "seq": first["cursor"],
        "source": "telegram",
        "message_id": "airlock-event-1",
        "conversation_id": conversation_id,
        "sender": "anna",
        "body": "hello",
        "received_at": 1.0,
        "direction": "incoming",
        "sender_is_bot": 0,
        "route_id": "telegram",
        "account_ref": "",
        "peer_id": "airlock-event-1",
        "conversation_kind": "direct",
    }]
    assert first["head"] == first["cursor"]
    assert repeated["events"] == []
    assert repeated["cursor"] == first["cursor"]
    assert isolated["events"] == []
    assert isolated["head"] == 0
    assert store.new_messages(user_id=store.default_user_id)[0]["message_id"] == "airlock-event-1"

    service.receive(
        InboxMessage(
            "telegram", "airlock-event-2", "anna", "x" * 5000, 2.0
        ),
        route_id="telegram",
    )
    bounded = surface.dispatch(
        "userio.workspace.poll", {"after": first["cursor"], "limit": 10}
    )["events"][0]
    exact = store.conversation(conversation_id)["messages"][-1]["body"]
    assert len(bounded["body"]) == 4096
    assert bounded["body_truncated"] is True
    assert exact == "x" * 5000


@pytest.mark.parametrize("surface_kind", ["surface", "dispatcher"])
@pytest.mark.parametrize("manual_lock", [True, False])
def test_telegram_prepare_states_approval_needed_and_sends_nothing(
    tmp_path, monkeypatch, surface_kind, manual_lock,
):
    """Fast unit: the current compose contract on a Telegram chat."""
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    store, outbox = SQLiteUserIOStore(tmp_path / "hint.sqlite3"), Outbox()
    try:
        service = UserIOService(store, Generator(), outbox)
        store.register_account(account_id="telegram:1", provider="telegram", display_name="Telegram",
                               enabled=True, can_read=True, can_reply=True,
                               credential_ref="telegram-qr:account-1", user_id=store.default_user_id)
        conversation, _ = service.receive(
            InboxMessage("telegram", "fixture-1", "owned-peer", "hello", 1.0),
            route_id="telegram", account_ref="telegram:1",
        )
        monkeypatch.setattr(service, "manual_approval_required", lambda _chat: manual_lock)
        surface = (UserIOMcpSurface(store, service) if surface_kind == "surface"
                   else UserIOToolDispatcher(store, service))
        result = surface.dispatch("userio.messages.prepare", {
            "conversation_id": conversation, "text": "exact reply",
            "request_id": "mcp-telegram-approval-0001",
        }, principal=store.owner())
        assert result["ok"] is True and result["channel"] == "telegram"
        # The reviewed compose path always waits for an explicit approval and
        # never reaches the provider, whatever the automatic-approve lock says.
        assert result["approval_required"] is True
        assert result["status"] == "proposed"
        assert result["body"] == "exact reply"
        assert store.draft(result["draft_id"]).status == "proposed"
        assert outbox.calls == []
    finally:
        store.close()
