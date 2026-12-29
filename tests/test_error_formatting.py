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
        {"scope": "threads"},
        {"scope": 42},
        {"extra": "unknown"},
        {"conversation_id": "missing"},
        {"channel": "Telegram", "conversation_ids": ["missing"]},
    ]
    for arguments in cases:
        response = McpHttpEndpoint(surface).post({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "userio.channels.search", "arguments": arguments},
        }, principal=store.owner())
        result = response["result"]
        text = json.dumps(result, ensure_ascii=False)
        assert "Traceback" not in text
        assert "super-secret" not in text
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
        ({"channel": "Telegram"}, "field channel: expected one of telegram, whatsapp, got Telegram; allowed: telegram, whatsapp"),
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
    assert "field limit: expected integer, got string" in call({"limit": "many"})["result"]["structuredContent"]["error"]
    assert "field nope: expected no additional fields" in call({"nope": True})["result"]["structuredContent"]["error"]
    assert "field channel: expected one of" in call({"channel": "Telegram"})["result"]["structuredContent"]["error"]
    store.close()
