from universal_userio.error_formatting import format_tool_error
from universal_userio.search_surface import SearchArgumentsInvalid


def test_format_tool_error_explains_invalid_scope_and_allowed_values():
    assert format_tool_error(
        SearchArgumentsInvalid("invalid scope")
    ) == "field scope: expected conversation or message; allowed: conversation, message"


def test_format_tool_error_does_not_echo_secret_value():
    error = ValueError("invalid token super-secret-token")
    text = format_tool_error(error)
    assert "super-secret-token" not in text
    assert text == "invalid arguments: invalid token"
    assert "super-secret-token" not in format_tool_error(
        ValueError("valid lease_token is required: super-secret-token")
    )


def test_legacy_faults_name_the_field_and_what_to_send():
    assert format_tool_error(KeyError("draft source not found in this conversation")) == (
        "field source: expected a matching source and message_id for a message in this conversation"
    )
    assert format_tool_error(ValueError("valid lease_token is required")) == (
        "field lease_token: expected the lease token returned by userio.workspace.claim"
    )
    assert format_tool_error(ValueError("completed triage not found")) == (
        "field event_seq: expected a matching event_seq and request_id for a completed triage"
    )


def test_confirmation_refusal_names_confirm_only_when_the_schema_advertises_it():
    from universal_userio.error_formatting import result_validation_fault

    refusal = {"ok": False, "error": "exact_confirmation_required"}
    advertised = {"properties": {"draft_id": {"type": "string"}, "confirm": {"type": "boolean"}}}
    assert format_tool_error(result_validation_fault(refusal, advertised)) == (
        "field confirm: expected the boolean true"
    )
    assert result_validation_fault(refusal, {"properties": {"draft_id": {"type": "string"}}}) is None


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
         "field scope: expected a known value, got string; allowed: conversation, message", None),
        ("userio.channels.search", {"scope": 42},
         "field scope: expected string, got integer; allowed: conversation, message", None),
        ("userio.channels.search", {"extra": "unknown"},
         "field arguments: expected search requires at least one selector; allowed: query, conversation_id, message_id", None),
        ("userio.channels.search", {"scope": "super-secret-value"},
         "field scope: expected a known value, got string; allowed: conversation, message", None),
        ("userio.diagnostic.get", {"conversation_id": "missing"},
         "field conversation_id: expected an accessible ID from userio.channels.list",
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
        ({}, "field channel: expected a required string; allowed: telegram, whatsapp"),
        ({"channel": 42}, "field channel: expected string, got integer; allowed: telegram, whatsapp"),
        ({"channel": "telegram", "extra": True}, "field arguments: expected no additional fields, got an unexpected field; allowed: channel, limit"),
    ]:
        try:
            validate_tool_arguments(schema, arguments)
        except ValueError as error:
            assert format_tool_error(error) == expected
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
    assert call({"nope": True})["result"]["structuredContent"]["warnings"] == [
        "field arguments: ignored unexpected fields; allowed: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"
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
    assert payload["warnings"] == ["field arguments: ignored unexpected fields; allowed: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"]
    write = endpoint.post({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"userio.messages.prepare","arguments":{"text":"hello","request_id":"req-1","unknown":"x"}}}, principal=store.owner())
    assert "field arguments" in write["result"]["structuredContent"]["error"]
    store.close()


def test_formatter_never_echoes_a_value_or_internal_exception():
    from universal_userio.error_formatting import ToolValidationError

    private = "private memo / credential 8ab30"
    fault = ToolValidationError("channel", "a known value", private, ("telegram", "whatsapp"))
    assert format_tool_error(fault) == (
        "field channel: expected a known value, got string; allowed: telegram, whatsapp"
    )
    assert private not in format_tool_error(ValueError(f"unexpected backend failure: {private}"))


def test_aliases_preserve_exact_sources_and_explicit_enum_members():
    from universal_userio.error_formatting import validate_tool_arguments

    for source in ("email", "gmail", "mail", "gmail:fixture", "Email"):
        schema = {"properties": {"source": {"type": "string"}}}
        assert validate_tool_arguments(schema, {"source": source}) == ({"source": source}, ())

    for field in ("source", "provider"):
        schema = {"properties": {field: {"type": "string", "enum": ["email", "mail", "gmail", "telegram"]}}}
        for exact in ("email", "gmail", "mail"):
            assert validate_tool_arguments(schema, {field: exact}) == ({field: exact}, ())
        assert validate_tool_arguments(schema, {field: "тг"}) == ({field: "telegram"}, ())

    schema = {"properties": {"channel": {"type": "string", "enum": ["email", "mail", "gmail", "telegram"]}}}
    for alias in ("email", "gmail", "mail", "Gmail", "почта"):
        assert validate_tool_arguments(schema, {"channel": alias}) == ({"channel": "mail"}, ())
    assert validate_tool_arguments(schema, {"channel": "тг"}) == ({"channel": "telegram"}, ())
