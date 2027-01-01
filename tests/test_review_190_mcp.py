"""Repairs for the review of PR 190: MCP transport, enums, delivery and workflow facts."""
from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml

from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
MODERN = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientCapabilities": {},
}


@pytest.fixture
def mcp(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "r190.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, object(), object()))

    def call(name, arguments, *, modern=True):
        params = {"name": name, "arguments": arguments}
        if modern:
            params["_meta"] = dict(MODERN)
        return json_rpc_response(
            surface, {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": params},
            principal=store.owner(),
        )["result"]

    yield store, call
    store.close()


@pytest.mark.parametrize("name,arguments", [
    ("userio.channels.list", {"limit": "wrong"}),   # field validation error
    ("", {}),                                        # tool name validation error
    ("userio.channels.list", {"channel": "nonsense"}),  # enum error
])
def test_modern_validation_errors_keep_the_modern_envelope(mcp, name, arguments):
    _, call = mcp
    result = call(name, arguments)
    assert result["isError"] is True
    assert result["resultType"] == "complete"
    assert "io.modelcontextprotocol/serverInfo" in result["_meta"]
    assert result["content"][0]["type"] == "text"


def test_legacy_validation_errors_stay_plain(mcp):
    _, call = mcp
    result = call("userio.channels.list", {"limit": "wrong"}, modern=False)
    assert result["isError"] is True
    assert "resultType" not in result and "_meta" not in result


@pytest.mark.parametrize(("channel", "source"), [("yandex", "yandex"), ("gmail", "mail")])
def test_pre_190_channel_calls_return_their_stored_data(mcp, channel, source):
    store, call = mcp
    service = UserIOService(store, object(), object())
    chat, _ = service.receive(
        InboxMessage(source, "stored-1", "fixture", "stored text", 1.0), route_id=source,
    )

    listing = call("userio.channels.list", {"channel": channel}, modern=False)["structuredContent"]
    assert listing["ok"] is True, listing
    assert [row["id"] for row in listing["chats"]] == [chat]

    read = call("userio.channels.read", {"channel": channel, "chat_id": chat}, modern=False)["structuredContent"]
    assert read["ok"] is True, read
    assert read["chat"]["id"] == chat
    assert [row["body"] for row in read["chat"]["messages"]] == ["stored text"]

    inbox = call("userio.inbox.list_new", {"channel": channel}, modern=False)["structuredContent"]
    assert inbox["ok"] is True, inbox
    assert [row["message_id"] for row in inbox["messages"]] == ["stored-1"]


@pytest.mark.parametrize("confirm", [True, False])
def test_telemost_start_still_accepts_the_former_confirm_flag(mcp, monkeypatch, confirm):
    from universal_userio.telemost import meetings

    store, call = mcp
    starts = []

    def start(**arguments):
        starts.append(arguments)
        return {"id": "fixture-meeting", "status": "recording"}

    monkeypatch.setattr(meetings, "meetings_for", lambda _: SimpleNamespace(start=start))
    options = {"url": "https://telemost.yandex.ru/j/12345678901234", "request_id": "r190-request-0001"}
    result = call("userio.meetings.telemost.start", {**options, "confirm": confirm}, modern=False)
    assert result["structuredContent"] == {
        "ok": True, "meeting": {"id": "fixture-meeting", "status": "recording"},
    }
    assert len(starts) == 1
    assert starts[0]["user_id"] == store.owner().user_id
    assert all(starts[0][key] == value for key, value in options.items())


def test_telemost_start_still_rejects_other_unknown_fields(mcp, monkeypatch):
    from universal_userio.telemost import meetings

    def unexpected_start(_):
        pytest.fail("unknown start arguments reached the recorder")

    monkeypatch.setattr(meetings, "meetings_for", unexpected_start)
    _, call = mcp
    result = call("userio.meetings.telemost.start", {
        "url": "https://telemost.yandex.ru/j/12345678901234", "request_id": "r190-request-0001",
        "confirm": True, "bogus": True,
    }, modern=False)
    assert result["isError"] is True
    assert "field arguments: expected no additional fields" in result["structuredContent"]["error"]
    assert "bogus" not in result["structuredContent"]["error"]


def test_question_phone_workflow_parses_with_unique_mapping_keys():
    class Strict(yaml.SafeLoader):
        pass

    def mapping(loader, node, deep=False):
        keys = [loader.construct_object(key, deep=deep) for key, _ in node.value]
        assert len(keys) == len(set(keys)), f"duplicate keys {sorted(k for k in keys if keys.count(k) > 1)}"
        return yaml.SafeLoader.construct_mapping(loader, node, deep)

    Strict.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, mapping)
    path = ROOT / ".github/workflows/question-phone-route.yml"
    workflow = yaml.load(path.read_text(encoding="utf-8"), Loader=Strict)
    assert "question-phone" in workflow["jobs"]


def _draft_service(tmp_path):
    from universal_userio.contracts import InboxMessage

    class Generator:
        def suggest(self, *, conversation_id, latest_message):
            return "synthetic reply"

    store = SQLiteUserIOStore(tmp_path / "send.sqlite3")
    service = UserIOService(store, Generator(), None)
    account = "whatsapp:100:account-1"
    store.register_account(account_id=account, provider="whatsapp", display_name="fixture",
                           can_read=True, can_reply=True, credential_ref="whatsapp-qr:account-1")
    message = InboxMessage("whatsapp", "incoming-1", "peer", "hello", 1.0, peer_id="peer")
    conversation, _ = service.receive(message, route_id="whatsapp", account_ref=account)
    draft = service.propose(conversation, message)
    return store, service, draft


class _Registry:
    """A connector registry whose provider answered with a receipt nobody can read."""

    def __init__(self, answer):
        self.answer = answer

    def has_account(self, user_id, account_ref):
        return True

    def select_with_capabilities(self, user_id, account_ref, operation):
        return object(), set()

    def execute(self, *args, **kwargs):
        if isinstance(self.answer, Exception):
            raise self.answer
        return self.answer


def _send(service, store, draft, answer):
    service.connector_registry = _Registry(answer)
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    return UserIOToolDispatcher(store, service).dispatch("userio.messages.send", {
        "draft_id": draft.id, "confirm": True, "expected_text": draft.body,
        "expected_chat_id": draft.conversation_id, "expected_attachments": []},
        principal=store.owner())


def test_an_unreadable_connector_receipt_is_never_offered_for_retry(tmp_path):
    store, service, draft = _draft_service(tmp_path)
    result = _send(service, store, draft, {"status": "sent"})
    assert result["ok"] is False
    assert result["code"] == "delivery_outcome_unknown"
    assert result["retry_allowed"] is False
    assert store.draft(draft.id).status in {"sending", "delivery_unknown"}
    store.close()


def test_a_provably_unsent_draft_stays_retryable(tmp_path):
    from universal_userio.connector_contract import ConnectorError
    store, service, draft = _draft_service(tmp_path)
    result = _send(service, store, draft, ConnectorError("unavailable", effect="none"))
    assert result["ok"] is False and result["retry_allowed"] is True
    assert store.draft(draft.id).status == "proposed"
    store.close()
