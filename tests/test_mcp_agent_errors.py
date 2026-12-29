from universal_userio.contracts import DeliveryNotSubmittedError, UserPrincipal
from universal_userio.error_formatting import format_tool_error
from universal_userio.mcp_dispatch import UserIOToolDispatcher


def test_agent_error_uses_shared_actionable_wording():
    payload = UserIOToolDispatcher._failure(format_tool_error(ValueError("conversation_id is required")))
    assert payload == {
        "ok": False,
        "error": "field conversation_id: expected a required value",
        "next_step": "Fix the reported argument and call the same tool again.",
        "retry_allowed": True,
    }


def test_permission_error_tells_agent_to_change_scope():
    payload = UserIOToolDispatcher._failure(
        "read_only_token", retry_allowed=False, next_step="Use a read-write token."
    )
    assert payload["next_step"] == "Use a read-write token."
    assert payload["retry_allowed"] is False


def test_unknown_outcome_never_promises_a_safe_retry():
    assert UserIOToolDispatcher._failure("unknown") == {"ok": False, "error": "unknown"}


def test_pre_submission_failure_remains_retryable(monkeypatch):
    class Store:
        def send_enabled(self, *, user_id): return True
        def capability_enabled(self, capability, *, user_id): return True

    dispatcher = UserIOToolDispatcher(Store(), object())
    monkeypatch.setattr(
        dispatcher, "_approve",
        lambda arguments, principal: (_ for _ in ()).throw(
            DeliveryNotSubmittedError("provider refused before submission")
        ),
    )
    payload = dispatcher.dispatch(
        "userio.messages.send", {}, principal=UserPrincipal("user", "fixture", "owner")
    )
    assert payload["error"] == "provider refused before submission"
    assert payload["retry_allowed"] is True
