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
    from universal_userio.mcp_transport import json_rpc_response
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
        response = json_rpc_response(surface, {
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "userio.channels.search", "arguments": arguments},
        })
        result = response["result"]
        text = json.dumps(result, ensure_ascii=False)
        assert "Traceback" not in text
        assert "super-secret" not in text
    store.close()
