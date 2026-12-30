from __future__ import annotations

from universal_userio.mcp_compact import compact_mcp_answer


def test_compaction_drops_empty_and_unusable_ids_keeps_follow_up_ids_and_text():
    payload = {
        "ok": True,
        "chats": [
            {
                "conversation_id": "c-1",
                "account_ref": "telegram:1",
                "source": "telegram",
                "title": "Full title with all its text",
                "body": "The complete body must stay unchanged.",
                "excerpt": "The complete body must stay unchanged.",
                "internal_id": "not-accepted",
                "empty": None,
                "enabled": False,
            },
            {
                "conversation_id": "c-2",
                "account_ref": "telegram:1",
                "source": "telegram",
                "title": "Another full title",
                "body": "Another complete body.",
                "excerpt": "Another complete body.",
                "internal_id": "not-accepted-2",
                "empty": "",
                "enabled": False,
            },
        ],
    }

    compact = compact_mcp_answer("userio.channels.list", payload)

    assert compact["common"] == {"account_ref": "telegram:1", "source": "telegram"}
    assert [row["conversation_id"] for row in compact["chats"]] == ["c-1", "c-2"]
    assert [row["body"] for row in compact["chats"]] == [
        "The complete body must stay unchanged.", "Another complete body."
    ]
    assert all("internal_id" not in row for row in compact["chats"])
    assert all("empty" not in row and "enabled" not in row for row in compact["chats"])
    assert all("excerpt" not in row for row in compact["chats"])


def test_compaction_does_not_hoist_or_rename_follow_up_ids():
    payload = {"results": [
        {"conversation_id": "c-1", "message_id": "m-1", "text": "first"},
        {"conversation_id": "c-1", "message_id": "m-2", "text": "second"},
    ]}

    compact = compact_mcp_answer("userio.channels.search", payload)

    assert "common" not in compact
    assert compact["results"] == [
        {"conversation_id": "c-1", "message_id": "m-1", "text": "first"},
        {"conversation_id": "c-1", "message_id": "m-2", "text": "second"},
    ]


def test_json_rpc_compacts_only_mcp_envelope():
    from universal_userio.mcp_transport import json_rpc_response

    class Surface:
        _store = type("Store", (), {"capability_enabled": lambda *_args, **_kwargs: True})()
        def dispatch(self, method, params, *, principal=None):
            assert method == "tools/call"
            return {"ok": True, "chats": [
                {"conversation_id": "c-1", "source": "telegram", "internal_id": "drop", "body": "full text"},
                {"conversation_id": "c-2", "source": "telegram", "internal_id": "drop2", "body": "full text 2"},
            ]}

    response = json_rpc_response(Surface(), {
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "userio.channels.list", "arguments": {}},
    })
    result = response["result"]
    assert result["structuredContent"]["common"] == {"source": "telegram"}
    assert "internal_id" not in result["structuredContent"]["chats"][0]
    assert result["structuredContent"]["chats"][0]["conversation_id"] == "c-1"


def test_compaction_keeps_message_context_and_zero_values():
    payload = {
        "results": [
            {
                "conversation_id": "conversation1",
                "sender_id": "sender-1",
                "sender": "Ada",
                "direction": "inbound",
                "reply_to_id": "message-0",
                "created_at": "2026-12-30T00:00:00Z",
                "unread_count": 0,
                "text": "first",
            },
            {
                "conversation_id": "conversation2",
                "sender_id": "sender-2",
                "sender": "Bob",
                "direction": "outbound",
                "reply_to_id": "message-1",
                "created_at": "2026-12-30T00:01:00Z",
                "unread_count": 0,
                "text": "second",
            },
        ]
    }

    rows = compact_mcp_answer("userio.channels.search", payload)["results"]

    assert rows == payload["results"]
