# Wire-level acceptance cases for the same HTTP harness as the matrix.
from pathlib import Path
import sys

import pytest

from universal_userio.contracts import ConversationPolicy, InboxMessage

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
try:
    from run_error_matrix import CHAT, WHATSAPP_CHAT, classify, rpc, synthetic_http
finally:
    sys.path.pop(0)


@pytest.fixture(scope="module")
def base():
    with synthetic_http() as (url, _store):
        yield url


@pytest.mark.parametrize(("tool", "arguments", "hint"), [
    pytest.param("search", {}, "field query: expected a required string", id="a-missing"),
    pytest.param("userio.messages.prepare", {"text": {"private memo": "1"}, "request_id": "case-b"},
                 "field text: expected string, got object", id="b-wrong-type"),
    pytest.param("userio.messages.prepare", {"text": "private memo", "request_id": "case-c",
                                            "private credential": True},
                 "field arguments: expected no additional fields, got an unexpected field; allowed:",
                 id="c-unknown-extra"),
    pytest.param("userio.conversation.get", {"conversation_id": "not-in-the-store"},
                 "field conversation_id: expected an accessible ID from userio.channels.list",
                 id="d-absent-id"),
    pytest.param("userio.channels.list", {"channel": "Telegram"}, None, id="e-telegram"),
    pytest.param("userio.channels.list", {"channel": "тг"}, None, id="e-tg"),
    pytest.param("userio.channels.list", {"channel": "whats app"}, None, id="e-whatsapp"),
])
def test_agent_can_correct_http_call(base, tool, arguments, hint):
    def call(args):
        return rpc(base, "tools/call", {"name": tool, "arguments": args})["result"]

    result = call(arguments)
    if hint is not None:
        assert result["isError"] is True
        assert hint in result["content"][0]["text"]
        assert hint in result["structuredContent"]["error"]
        assert "private memo" not in str(result)
        assert "private credential" not in str(result)
        return
    canonical = "whatsapp" if arguments["channel"] == "whats app" else "telegram"
    assert result["isError"] is False
    assert result["structuredContent"] == call({"channel": canonical})["structuredContent"]
    expected = CHAT if canonical == "telegram" else WHATSAPP_CHAT
    assert any(chat["id"] == expected for chat in result["structuredContent"]["chats"])


def test_mark_seen_preserves_exact_stored_email_source():
    message_id = "shared-fixture-message-id"
    with synthetic_http() as (url, store):
        # The same provider message ID can occur in two distinct sources.
        for source in ("email", "mail"):
            store.ingest(InboxMessage(source, message_id, "fixture", "fixture body", 1700000000),
                         conversation_id=f"fixture-{source}", policy=ConversationPolicy("fixture"),
                         passive=True)

        def unread_sources():
            result = rpc(url, "tools/call", {"name": "userio.inbox.list_new", "arguments": {}})["result"]
            assert result["isError"] is False
            return {item["source"] for item in result["structuredContent"]["messages"]
                    if item["message_id"] == message_id}

        assert unread_sources() == {"email", "mail"}
        result = rpc(url, "tools/call", {"name": "userio.message.mark_seen",
                                       "arguments": {"source": "email", "message_id": message_id}})["result"]
        assert result["structuredContent"] == {"ok": True, "changed": True}
        assert unread_sources() == {"mail"}


def test_http_optional_null_preserves_export_default(base):
    def export(extra):
        args = {"conversation_id": CHAT, **extra}
        return rpc(base, "tools/call", {"name": "userio.channels.export", "arguments": args})["result"]

    default = export({})
    explicit_null = export({"max_messages": None, "since": None, "include_images": None})
    assert default["isError"] is explicit_null["isError"] is False
    # Paths and rendered Markdown include the time of each export.
    for field in ("conversation", "stats", "warnings"):
        assert explicit_null["structuredContent"][field] == default["structuredContent"][field]


def test_http_short_password_keeps_public_validation_message(base):
    result = rpc(base, "tools/call", {"name": "userio.users.create",
                                    "arguments": {"username": "fixture-user", "password": "short"}})["result"]
    assert result["isError"] is True
    assert result["structuredContent"]["error"] == "password must be at least 8 characters"


def test_scope_refusal_is_not_corrected_by_unknown_field_warning():
    warning = "field arguments: ignored unexpected fields; allowed: limit"
    payload = {"ok": False, "error": "full_profile_required", "warnings": [warning]}
    result = {"isError": True, "structuredContent": payload}
    assert classify("unknown_extra", "extra", result, str(payload)) == "marked: scope refusal"
    payload = {"ok": True, "warnings": [warning]}
    result = {"isError": False, "structuredContent": payload}
    assert classify("unknown_extra", "extra", result, str(payload)) == "recoverable"
