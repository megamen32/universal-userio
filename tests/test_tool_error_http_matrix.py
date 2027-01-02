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


@pytest.mark.parametrize("tool", ["userio.messages.send", "userio.conversation.delete_local"])
def test_http_confirmation_refusal_names_confirm_and_keeps_its_code(base, tool):
    arguments = {"confirm": False, "conversation_id": "fixture-absent"}
    if tool.endswith("send"):
        arguments = {"confirm": False, "draft_id": "fixture-absent", "expected_text": "private memo",
                     "expected_chat_id": CHAT, "expected_attachments": []}
    result = rpc(base, "tools/call", {"name": tool, "arguments": arguments})["result"]
    assert result["isError"] is True
    assert result["structuredContent"]["error"] == "field confirm: expected the boolean true"
    assert result["structuredContent"]["code"] == "exact_confirmation_required"
    assert "private memo" not in str(result)


@pytest.mark.parametrize(("tool", "arguments", "hint"), [
    pytest.param("userio.workspace.complete",
                 {"event_seq": 999999, "worker_id": "fixture", "lease_token": "fixture"},
                 "field lease_token: expected the lease token returned by userio.workspace.claim",
                 id="d-lease-token"),
    pytest.param("userio.workspace.triage.feedback",
                 {"event_seq": 999999, "request_id": "fixture-request-00000001", "label": "important"},
                 "field event_seq: expected a matching event_seq and request_id for a completed triage",
                 id="d-triage"),
    pytest.param("userio.meetings.telemost.get",
                 {"meeting_id": "550e8400-e29b-41d4-a716-446655440001"},
                 "field meeting_id: expected an accessible ID from the meeting receipt",
                 id="d-meeting"),
    pytest.param("userio.messages.scheduled_list", {"conversation_id": "fixture-absent"},
                 "field conversation_id: expected an accessible ID from userio.channels.list",
                 id="d-scheduled-chat"),
    pytest.param("userio.ai.propose",
                 {"conversation_id": CHAT, "source": "Telegram", "message_id": "101",
                  "sender": "fixture", "body": "private memo"},
                 "field source: expected a matching source and message_id for a message in this conversation",
                 id="e-propose-source"),
])
def test_http_refusal_names_the_field_to_send_next(base, tool, arguments, hint):
    result = rpc(base, "tools/call", {"name": tool, "arguments": arguments})["result"]
    assert result["isError"] is True
    assert result["structuredContent"]["error"] == hint
    assert "private memo" not in str(result)


def test_audit_counts_the_whole_answer_and_any_named_field():
    warning = "field arguments: ignored unexpected fields; allowed: call_id"

    def refused(error):
        payload = {"ok": False, "error": error, "warnings": [warning]}
        return {"isError": True, "structuredContent": payload}, str(payload)

    result, text = refused("field call_id: expected an accessible ID from the call receipt")
    assert classify("unknown_extra", "unlisted_fixture_field", result, text) == "recoverable"
    result, text = refused("invalid arguments: check the tool's input schema")
    assert classify("unknown_extra", "unlisted_fixture_field", result, text) == "marked: no correction"
    result, text = refused("personal_or_oauth_connection_required")
    assert classify("unknown_extra", "unlisted_fixture_field", result, text) == "marked: scope refusal"
    result, text = refused("field lease_token: expected the lease token returned by userio.workspace.claim")
    assert classify("nonexistent_id", "event_seq", result, text) == "recoverable"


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
