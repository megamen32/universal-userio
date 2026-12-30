# Wire-level acceptance cases for the same HTTP harness as the matrix.
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
try:
    from run_error_matrix import CHAT, WHATSAPP_CHAT, rpc, synthetic_http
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
