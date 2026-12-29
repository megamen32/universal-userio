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


def test_unknown_outcome_never_promises_a_safe_retry():
    # An unknown outcome must be checked before anything is repeated, so the
    # answer keeps the plain read/search shape and no retry hint.
    assert UserIOToolDispatcher._failure("unknown") == {"ok": False, "error": "unknown"}
