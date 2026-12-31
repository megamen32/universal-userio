from universal_userio.error_formatting import format_tool_error
from universal_userio.search_surface import SearchArgumentsInvalid


def test_format_tool_error_explains_invalid_scope_and_allowed_values():
    assert format_tool_error(
        SearchArgumentsInvalid("invalid scope"), {"scope": "threads"}
    ) == "field scope: expected conversation or message, got threads; allowed: conversation, message"


def test_format_tool_error_does_not_echo_secret_value():
    error = ValueError("invalid token super-secret-token")
    text = format_tool_error(error, {"token": "super-secret-token"})
    assert "super-secret-token" not in text
    assert text == "invalid arguments: invalid token"


def test_json_rpc_error_matrix_has_plain_text_next_step(tmp_path):
    import json
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.mcp_http import McpHttpEndpoint
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path / "errors.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, object(), object()))
    cases = [
        ("userio.channels.search", {"scope": "threads"},
         "field scope: expected a known value, got threads; allowed: conversation, message", None),
        ("userio.channels.search", {"scope": 42}, "field scope: expected string, got integer", None),
        ("userio.channels.search", {"extra": "unknown"}, "search requires query, conversation_id or message_id", None),
        ("userio.channels.search", {"scope": "super-secret-value"},
         "field scope: expected a known value, got <redacted>; allowed: conversation, message", None),
        ("userio.diagnostic.get", {"conversation_id": "missing"}, "diagnostic_chat_not_found",
         "Fix the reported argument and call the same tool again."),
    ]
    for tool, arguments, expected, next_step in cases:
        response = McpHttpEndpoint(surface).post({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        }, principal=store.owner())
        result = response["result"]
        assert result["isError"] is True
        blocks = [block for block in result["content"] if block.get("type") == "text"]
        assert blocks, result
        visible = json.loads(blocks[0]["text"])
        assert visible == result["structuredContent"]
        assert visible["error"] == expected
        if next_step is not None:
            assert visible["next_step"] == next_step
        everything = json.dumps(result, ensure_ascii=False)
        assert "Traceback" not in everything
        assert "super-secret" not in everything
    store.close()


def test_validate_tool_arguments_rejects_missing_wrong_and_unknown_fields():
    from universal_userio.error_formatting import validate_tool_arguments

    schema = {
        "type": "object",
        "properties": {
            "channel": {"type": "string", "enum": ["telegram", "whatsapp"]},
            "limit": {"type": "integer"},
        },
        "required": ["channel"],
        "additionalProperties": False,
    }
    for arguments, expected in [
        ({}, "field channel: expected a required string"),
        ({"channel": 42}, "field channel: expected string, got integer"),
        ({"channel": "telegram", "extra": True}, "field extra: expected no additional fields; allowed: channel, limit"),
    ]:
        try:
            validate_tool_arguments(schema, arguments)
        except ValueError as error:
            assert format_tool_error(error, arguments) == expected
        else:
            raise AssertionError("validation unexpectedly accepted arguments")


def test_json_rpc_validates_tool_schema_before_dispatch(tmp_path):
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.mcp_http import McpHttpEndpoint
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path / "schema.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, object(), object()))
    def call(arguments):
        return McpHttpEndpoint(surface).post({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "userio.channels.list", "arguments": arguments},
        }, principal=store.owner())
    assert "field limit: expected integer, got many" in call({"limit": "many"})["result"]["structuredContent"]["error"]
    assert call({"nope": True})["result"]["structuredContent"]["warnings"] == [
        "field nope is unknown and was ignored; known: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"
    ]
    assert call({"channel": "Telegram"})["result"]["structuredContent"]["ok"] is True
    store.close()


def test_argument_validation_coerces_lossless_values_and_channel_aliases():
    from universal_userio.error_formatting import validate_tool_arguments

    schema = {
        "type": "object",
        "properties": {
            "channel": {"type": "string", "enum": ["telegram", "whatsapp"]},
            "limit": {"type": "integer"},
            "enabled": {"type": "boolean"},
            "conversation_ids": {"type": "array", "items": {"type": "string"}},
        },
        "additionalProperties": False,
    }
    normalized, unknown = validate_tool_arguments(
        schema, {"channel": "Telegram", "limit": "5", "enabled": "false", "conversation_ids": "chat-1"}
    )
    assert normalized == {"channel": "telegram", "limit": 5, "enabled": False, "conversation_ids": ["chat-1"]}
    assert unknown == ()


def test_read_only_unknown_fields_become_warnings_but_writes_refuse(tmp_path):
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.mcp_http import McpHttpEndpoint
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path / "warnings.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, object(), object()))
    endpoint = McpHttpEndpoint(surface)
    read = endpoint.post({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.channels.list","arguments":{"unknown":"x"}}}, principal=store.owner())
    payload = read["result"]["structuredContent"]
    assert payload["ok"] is True
    assert payload["warnings"] == ["field unknown is unknown and was ignored; known: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"]
    write = endpoint.post({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"userio.messages.prepare","arguments":{"text":"hello","request_id":"req-1","unknown":"x"}}}, principal=store.owner())
    assert "field unknown" in write["result"]["structuredContent"]["error"]
    store.close()


def test_enum_error_keeps_allowed_once_and_truncates_got():
    from universal_userio.error_formatting import ToolValidationError
    text = format_tool_error(ToolValidationError("channel", "a known value", "x" * 100, ("telegram", "whatsapp")))
    assert text == "field channel: expected a known value, got " + ("x" * 37) + "...; allowed: telegram, whatsapp"
