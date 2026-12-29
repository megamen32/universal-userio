from universal_userio.mcp_dispatch import UserIOToolDispatcher


def test_agent_error_includes_action_and_retry_decision():
    payload = UserIOToolDispatcher._failure("conversation_id is required")

    assert payload == {
        "ok": False,
        "error": "conversation_id is required",
        "next_step": "Provide conversation_id and call the same tool again.",
        "retry_allowed": True,
    }


def test_permission_error_tells_agent_to_change_scope():
    payload = UserIOToolDispatcher._failure(
        "read_only_token", retry_allowed=False, next_step="Use a read-write token."
    )

    assert payload["next_step"] == "Use a read-write token."
    assert payload["retry_allowed"] is False
