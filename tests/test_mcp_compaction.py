from universal_userio.mcp_compaction import compact_mcp_result


class Spec:
    def __init__(self, schema):
        self.input_schema = schema


def specs():
    return [
        Spec({"properties": {"conversation_id": {}, "message_id": {}, "account_ref": {}, "peer_id": {}, "provider_message_id": {}}}),
        Spec({"properties": {"body": {}, "text": {}, "query": {}, "title": {}}}),
    ]


def test_schema_fields_from_tool_specs_and_preserve_follow_up_ids():
    result = {
        "ok": True,
        "results": [
            {
                "conversation_id": "c1",
                "message_id": "m1",
                "account_ref": "a1",
                "peer_id": "p1",
                "provider_message_id": "pm1",
                "body": "full body",
                "excerpt": "full body",
                "internal_id": "secret-row",
                "empty": None,
            },
            {
                "conversation_id": "c2",
                "message_id": "m2",
                "account_ref": "a2",
                "peer_id": "p2",
                "provider_message_id": "pm2",
                "body": "second body",
                "excerpt": "second excerpt",
                "internal_id": "secret-row-2",
                "empty": "",
            },
        ],
    }
    compacted = compact_mcp_result(result, tool_specs=specs())
    rows = compacted["results"]
    assert rows[0]["conversation_id"] == "c1"
    assert rows[0]["message_id"] == "m1"
    assert rows[0]["account_ref"] == "a1"
    assert rows[0]["peer_id"] == "p1"
    assert rows[0]["provider_message_id"] == "pm1"
    assert rows[0]["body"] == "full body"
    assert "excerpt" not in rows[0]
    assert "internal_id" not in rows[0]
    assert "empty" not in rows[0]


def test_non_follow_up_common_field_is_hoisted_once():
    result = {"results": [{"title": "same", "body": "one"}, {"title": "same", "body": "two"}]}
    compacted = compact_mcp_result(result, tool_specs=specs())
    assert compacted["results"] == [{"body": "one"}, {"body": "two"}]
    assert compacted["common"]["results"]["title"] == "same"


def test_transport_integration_compacts_only_mcp_result(tmp_path):
    from universal_userio.mcp_transport import json_rpc_response
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    class Generator:
        def propose(self, *_args, **_kwargs):
            return ""

    class Outbox:
        def send(self, *_args, **_kwargs):
            return "noop"

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, Generator(), Outbox()))
    response = json_rpc_response(surface, {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "userio.channels.list", "arguments": {"limit": 1}},
    })
    assert response["result"]["structuredContent"]["ok"] is True

def test_real_tool_specs_keep_message_follow_up_fields():
    from universal_userio.mcp_surface import TOOL_SPECS
    result = {
        "results": [
            {
                "conversation_id": "c1",
                "message_id": "m1",
                "account_ref": "a1",
                "peer_id": "p1",
                "provider_message_id": "pm1",
                "body": "one",
            },
            {
                "conversation_id": "c2",
                "message_id": "m2",
                "account_ref": "a2",
                "peer_id": "p2",
                "provider_message_id": "pm2",
                "body": "two",
            },
        ]
    }
    rows = compact_mcp_result(result, tool_specs=TOOL_SPECS)["results"]
    for key in ("conversation_id", "message_id", "account_ref", "peer_id", "provider_message_id"):
        assert [row[key] for row in rows] == [f"{key.split('_')[0] if key != 'provider_message_id' else 'pm'}1", f"{key.split('_')[0] if key != 'provider_message_id' else 'pm'}2"]


def test_unusable_common_identifier_is_not_exposed():
    result = {"results": [{"internal_id": "x", "body": "one"}, {"internal_id": "x", "body": "two"}]}
    compacted = compact_mcp_result(result, tool_specs=specs())
    assert "internal_id" not in compacted["results"][0]
    assert "internal_id" not in compacted.get("common", {}).get("results", {})
