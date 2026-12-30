from __future__ import annotations

from universal_userio.mcp_compact import compact_mcp_answer
from universal_userio.mcp_surface import ToolSpec


def test_multichat_history_keeps_reply_ids_zero_counters_and_sender_context():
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

    assert compact_mcp_answer("userio.channels.search", payload)["results"] == payload["results"]


def test_workspace_poll_keeps_each_event_contract_field_on_each_event():
    payload = {
        "events": [
            {
                "seq": 1,
                "source": "telegram",
                "message_id": "m-1",
                "conversation_id": "c-1",
                "sender": "Ada",
                "body": "one",
                "received_at": 1.0,
                "direction": "incoming",
                "sender_is_bot": 0,
                "route_id": "telegram",
                "account_ref": "telegram:1",
                "peer_id": "peer-1",
                "conversation_kind": "direct",
            },
            {
                "seq": 2,
                "source": "telegram",
                "message_id": "m-2",
                "conversation_id": "c-2",
                "sender": "Bob",
                "body": "two",
                "received_at": 2.0,
                "direction": "incoming",
                "sender_is_bot": 0,
                "route_id": "telegram",
                "account_ref": "telegram:1",
                "peer_id": "peer-2",
                "conversation_kind": "direct",
            },
        ]
    }

    compact = compact_mcp_answer("userio.workspace.poll", payload)
    assert "common" not in compact
    assert compact["events"] == payload["events"]


def test_compaction_keeps_explicit_false_sent_state_for_multiple_drafts():
    payload = {
        "drafts": [
            {"draft_id": "d-1", "sent": False, "body": "one"},
            {"draft_id": "d-2", "sent": False, "body": "two"},
        ]
    }

    compact = compact_mcp_answer("userio.ai.propose", payload)
    assert [row["sent"] for row in compact["drafts"]] == [False, False]


def test_declared_tool_schema_preserves_peer_id_follow_up_field():
    spec = ToolSpec(
        "userio.workspace.poll",
        "",
        {"type": "object", "properties": {"peer_id": {"type": "string"}}},
    )
    payload = {
        "events": [
            {"peer_id": "peer-1", "body": "one"},
            {"peer_id": "peer-2", "body": "two"},
        ]
    }

    compact = compact_mcp_answer("userio.workspace.poll", payload, tool_specs=[spec])
    assert [row["peer_id"] for row in compact["events"]] == ["peer-1", "peer-2"]


def test_json_rpc_compaction_stays_in_mcp_envelope():
    from universal_userio.mcp_transport import json_rpc_response

    class Surface:
        _store = type("Store", (), {"capability_enabled": lambda *_args, **_kwargs: True})()

        def dispatch(self, method, params, *, principal=None):
            assert method == "tools/call"
            return {
                "ok": True,
                "events": [
                    {"source": "telegram", "peer_id": "peer-1", "sender_is_bot": 0},
                    {"source": "telegram", "peer_id": "peer-2", "sender_is_bot": 0},
                ],
            }

    response = json_rpc_response(
        Surface(),
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "userio.workspace.poll", "arguments": {}},
        },
    )
    result = response["result"]["structuredContent"]
    assert result["events"][0]["peer_id"] == "peer-1"
    assert result["events"][0]["sender_is_bot"] == 0


def test_common_fields_do_not_cross_contaminate_independent_row_lists():
    payload = {
        "events": [
            {"source": "telegram", "body": "one"},
            {"source": "telegram", "body": "two"},
        ],
        "claims": [
            {"source": "sms", "body": "three"},
            {"source": "sms", "body": "four"},
        ],
    }

    compact = compact_mcp_answer("userio.channels.list", payload)
    assert "common" not in compact
    assert [row["source"] for row in compact["events"]] == ["telegram", "telegram"]
    assert [row["source"] for row in compact["claims"]] == ["sms", "sms"]


def test_common_collision_is_independent_of_row_list_order():
    payload = {
        "claims": [
            {"source": "sms", "body": "three"},
            {"source": "sms", "body": "four"},
        ],
        "events": [
            {"source": "telegram", "body": "one"},
            {"source": "telegram", "body": "two"},
        ],
    }

    compact = compact_mcp_answer("userio.channels.list", payload)
    assert "common" not in compact
    assert [row["source"] for row in compact["claims"]] == ["sms", "sms"]
    assert [row["source"] for row in compact["events"]] == ["telegram", "telegram"]


def test_three_independent_row_lists_keep_conflicts_row_local():
    payload = {
        "events": [
            {"source": "telegram", "body": "one"},
            {"source": "telegram", "body": "two"},
        ],
        "claims": [
            {"source": "sms", "body": "three"},
            {"source": "sms", "body": "four"},
        ],
        "receipts": [
            {"source": "email", "body": "five"},
            {"source": "email", "body": "six"},
        ],
    }

    compact = compact_mcp_answer("userio.channels.list", payload)
    assert "common" not in compact
    assert [row["source"] for row in compact["events"]] == ["telegram", "telegram"]
    assert [row["source"] for row in compact["claims"]] == ["sms", "sms"]
    assert [row["source"] for row in compact["receipts"]] == ["email", "email"]


def test_declared_nested_tool_field_stays_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {"event_id": "e-1", "metadata": {"source": "telegram", "kind": "direct"}},
            {"event_id": "e-2", "metadata": {"source": "telegram", "kind": "direct"}},
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {"source": "telegram", "kind": "direct"},
        {"source": "telegram", "kind": "direct"},
    ]


def test_declared_nested_metadata_conflicts_stay_row_local_in_list_order():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {"event_id": "e-2", "metadata": {"source": "sms", "kind": "group"}},
            {"event_id": "e-1", "metadata": {"source": "telegram", "kind": "direct"}},
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {"source": "sms", "kind": "group"},
        {"source": "telegram", "kind": "direct"},
    ]


def test_declared_nested_three_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms",
            "kind": "group",
            "channel": "secondary",
        },
        {
            "source": "telegram",
            "kind": "direct",
            "channel": "primary",
        },
    ]



def test_declared_nested_four_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms",
            "kind": "group",
            "channel": "secondary",
            "transport": "fallback",
        },
        {
            "source": "telegram",
            "kind": "direct",
            "channel": "primary",
            "transport": "native",
        },
    ]



def test_declared_nested_six_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                    "account": "secondary-account",
                    "region": "eu",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                    "account": "primary-account",
                    "region": "us",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms",
            "kind": "group",
            "channel": "secondary",
            "transport": "fallback",
            "account": "secondary-account",
            "region": "eu",
        },
        {
            "source": "telegram",
            "kind": "direct",
            "channel": "primary",
            "transport": "native",
            "account": "primary-account",
            "region": "us",
        },
    ]



def test_declared_nested_seven_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                    "account": "secondary-account",
                    "region": "eu",
                    "provider": "backup",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                    "account": "primary-account",
                    "region": "us",
                    "provider": "official",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms",
            "kind": "group",
            "channel": "secondary",
            "transport": "fallback",
            "account": "secondary-account",
            "region": "eu",
            "provider": "backup",
        },
        {
            "source": "telegram",
            "kind": "direct",
            "channel": "primary",
            "transport": "native",
            "account": "primary-account",
            "region": "us",
            "provider": "official",
        },
    ]


def test_declared_nested_eight_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                    "account": "secondary-account",
                    "region": "eu",
                    "provider": "backup",
                    "tenant": "tenant-b",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                    "account": "primary-account",
                    "region": "us",
                    "provider": "official",
                    "tenant": "tenant-a",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms",
            "kind": "group",
            "channel": "secondary",
            "transport": "fallback",
            "account": "secondary-account",
            "region": "eu",
            "provider": "backup",
            "tenant": "tenant-b",
        },
        {
            "source": "telegram",
            "kind": "direct",
            "channel": "primary",
            "transport": "native",
            "account": "primary-account",
            "region": "us",
            "provider": "official",
            "tenant": "tenant-a",
        },
    ]



def test_declared_nested_eight_metadata_keys_stay_row_local_across_lists_and_order():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {"type": "object", "properties": {"metadata": {"type": "object"}}},
    )
    payload = {
        "claims": [
            {"event_id": "c-2", "metadata": {"source": "sms", "kind": "group", "channel": "secondary", "transport": "fallback", "account": "secondary-account", "region": "eu", "provider": "backup", "tenant": "tenant-b"}},
            {"event_id": "c-1", "metadata": {"source": "telegram", "kind": "direct", "channel": "primary", "transport": "native", "account": "primary-account", "region": "us", "provider": "official", "tenant": "tenant-a"}},
        ],
        "events": [
            {"event_id": "e-2", "metadata": {"source": "email", "kind": "broadcast", "channel": "tertiary", "transport": "relay", "account": "tertiary-account", "region": "ap", "provider": "partner", "tenant": "tenant-c"}},
            {"event_id": "e-1", "metadata": {"source": "matrix", "kind": "room", "channel": "quaternary", "transport": "bridge", "account": "quaternary-account", "region": "sa", "provider": "community", "tenant": "tenant-d"}},
        ],
    }
    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["claims"]] == [row["metadata"] for row in payload["claims"]]
    assert [row["metadata"] for row in compact["events"]] == [row["metadata"] for row in payload["events"]]



def test_declared_nested_nine_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {
            "type": "object",
            "properties": {"metadata": {"type": "object"}},
        },
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                    "account": "secondary-account",
                    "region": "eu",
                    "provider": "backup",
                    "tenant": "tenant-b",
                    "workspace": "workspace-b",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                    "account": "primary-account",
                    "region": "us",
                    "provider": "official",
                    "tenant": "tenant-a",
                    "workspace": "workspace-a",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        payload["events"][0]["metadata"],
        payload["events"][1]["metadata"],
    ]


def test_declared_nested_ten_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {"type": "object", "properties": {"metadata": {"type": "object"}}},
    )
    payload = {
        "events": [
            {
                "event_id": "e-2",
                "metadata": {
                    "source": "sms",
                    "kind": "group",
                    "channel": "secondary",
                    "transport": "fallback",
                    "account": "secondary-account",
                    "region": "eu",
                    "provider": "backup",
                    "tenant": "tenant-b",
                    "scope": "external",
                    "priority": "low",
                },
            },
            {
                "event_id": "e-1",
                "metadata": {
                    "source": "telegram",
                    "kind": "direct",
                    "channel": "primary",
                    "transport": "native",
                    "account": "primary-account",
                    "region": "us",
                    "provider": "official",
                    "tenant": "tenant-a",
                    "scope": "internal",
                    "priority": "high",
                },
            },
        ]
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        payload["events"][0]["metadata"],
        payload["events"][1]["metadata"],
    ]


def test_declared_nested_eleven_metadata_keys_stay_row_local():
    spec = ToolSpec(
        "userio.channels.list",
        "",
        {"type": "object", "properties": {"metadata": {"type": "object"}}},
    )
    payload = {
        "events": [
            {"event_id": "e-2", "metadata": {
                "source": "sms", "kind": "group", "channel": "secondary",
                "transport": "fallback", "account": "secondary-account",
                "region": "eu", "provider": "backup", "tenant": "tenant-b",
                "workspace": "workspace-b", "visibility": "private",
                "priority": "low",
            }},
            {"event_id": "e-1", "metadata": {
                "source": "telegram", "kind": "direct", "channel": "primary",
                "transport": "native", "account": "primary-account",
                "region": "us", "provider": "official", "tenant": "tenant-a",
                "workspace": "workspace-a", "visibility": "public",
                "priority": "high",
            }},
        ],
    }

    compact = compact_mcp_answer("userio.channels.list", payload, tool_specs=[spec])
    assert "common" not in compact
    assert [row["metadata"] for row in compact["events"]] == [
        {
            "source": "sms", "kind": "group", "channel": "secondary",
            "transport": "fallback", "account": "secondary-account",
            "region": "eu", "provider": "backup", "tenant": "tenant-b",
            "workspace": "workspace-b", "visibility": "private",
            "priority": "low",
        },
        {
            "source": "telegram", "kind": "direct", "channel": "primary",
            "transport": "native", "account": "primary-account",
            "region": "us", "provider": "official", "tenant": "tenant-a",
            "workspace": "workspace-a", "visibility": "public",
            "priority": "high",
        },
    ]
