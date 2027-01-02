"""Safe, actionable formatting for caller-facing tool validation errors."""
from __future__ import annotations

import math
import re
from typing import Any, Mapping

from .rust_core_binding import CoreBindingError


_MISSING = object()


class ToolValidationError(ValueError):
    """A safe, structured validation failure from a tool schema."""

    def __init__(self, field: str, expected: str, got: Any = _MISSING, allowed: tuple[Any, ...] = ()) -> None:
        self.field = field
        self.expected = expected
        self.got = got
        self.allowed = allowed
        super().__init__(field)

    def __str__(self) -> str:
        return format_tool_error(self)


def _type_name(value: Any) -> str:
    if value is None:
        return "null"
    if type(value) is bool:
        return "boolean"
    if type(value) is int:
        return "integer"
    if type(value) is float:
        return "number"
    if isinstance(value, str):
        return "string"
    if isinstance(value, list):
        return "array"
    if isinstance(value, dict):
        return "object"
    return "an unsupported type"


def _channel_alias(value: Any) -> str | None:
    if not isinstance(value, str):
        return None
    compact = re.sub(r"[\s_-]+", "", value.casefold())
    return {
        "telegram": "telegram", "тг": "telegram", "телеграм": "telegram", "телега": "telegram",
        "whatsapp": "whatsapp", "ватсап": "whatsapp", "вацап": "whatsapp",
        "mail": "mail", "gmail": "mail", "почта": "mail", "email": "mail",
        "matrix": "matrix", "матрикс": "matrix", "sms": "sms", "смс": "sms",
        "chatgpt": "chatgpt", "чатгпт": "chatgpt", "max": "max", "макс": "max",
        "vk": "vk", "вк": "vk", "dion": "dion", "дион": "dion", "yandex": "yandex",
    }.get(compact)


def _convert_value(field: str, spec: Mapping[str, Any], value: Any) -> Any:
    expected = spec.get("type")
    enum = spec.get("enum", ())
    # Channel selectors use the existing canonical adapter name, including
    # gmail -> mail even when gmail is advertised as a valid synonym.
    # Exact stored source/provider identifiers remain untouched.
    if expected == "string" and (
        field == "channel" or (field in {"source", "provider"} and enum and value not in enum)
    ):
        alias = _channel_alias(value)
        if alias is not None and (not enum or alias in enum):
            value = alias
    if expected == "integer":
        if type(value) is int:
            return value
        if type(value) is float and value.is_integer():
            return int(value)
        if isinstance(value, str) and re.fullmatch(r"[+-]?\d+", value.strip()):
            try:
                return int(value)
            except ValueError:
                pass
        raise ToolValidationError(field, "integer", value)
    if expected == "number":
        if type(value) is int or (type(value) is float and math.isfinite(value)):
            return value
        if isinstance(value, str):
            try:
                converted = float(value.strip())
            except ValueError:
                raise ToolValidationError(field, "number", value) from None
            if math.isfinite(converted):
                return int(converted) if converted.is_integer() else converted
        raise ToolValidationError(field, "a finite number", value)
    if expected == "boolean":
        if type(value) is bool:
            return value
        if isinstance(value, str) and value.casefold() in {"true", "false"}:
            return value.casefold() == "true"
        raise ToolValidationError(field, "boolean", value)
    if expected == "array":
        items = spec.get("items", {})
        if isinstance(value, str) and items.get("type") == "string":
            return [value]
        if not isinstance(value, list):
            raise ToolValidationError(field, "array", value)
        if items.get("type") == "string" and not all(isinstance(item, str) for item in value):
            raise ToolValidationError(field, "an array of strings", next(item for item in value if not isinstance(item, str)))
        return value
    if expected == "string" and not isinstance(value, str):
        raise ToolValidationError(field, "string", value)
    if expected == "object" and not isinstance(value, dict):
        raise ToolValidationError(field, "object", value)
    return value


def validate_tool_arguments(
    schema: Mapping[str, Any], arguments: Any, *, reject_unknown: bool = True,
) -> tuple[dict[str, Any], tuple[str, ...]]:
    """Normalize lossless caller values and validate top-level MCP arguments."""
    if not isinstance(arguments, dict):
        raise ToolValidationError("arguments", "an object", arguments)
    properties = schema.get("properties", {})
    required = schema.get("required", ())
    for field in required:
        if field not in arguments:
            spec = properties.get(field, {})
            expected = f"a required {spec['type']}" if "type" in spec else "a required value"
            raise ToolValidationError(field, expected, allowed=tuple(spec.get("enum", ())))
    unknown = tuple(sorted(set(arguments) - set(properties))) if schema.get("additionalProperties") is False else ()
    if unknown and reject_unknown:
        raise ToolValidationError("arguments", "no additional fields", allowed=tuple(properties) or ("none",))
    normalized: dict[str, Any] = {}
    for field, value in arguments.items():
        spec = properties.get(field)
        if spec is None:
            continue
        enum = tuple(spec.get("enum", ()))
        if value is None and field not in required and not enum:
            continue
        try:
            converted = _convert_value(field, spec, value)
        except ToolValidationError as error:
            raise ToolValidationError(field, error.expected, error.got, enum) from None
        if enum and converted not in enum:
            raise ToolValidationError(field, "a known value", converted, enum)
        normalized[field] = converted
    return normalized, unknown


_SEARCH_FIELDS = {
    "scope": ("conversation or message", ("conversation", "message")),
    "mode": ("text, semantic or hybrid", ("text", "semantic", "hybrid")),
    "match_type": ("all, exact or fuzzy", ("all", "exact", "fuzzy")),
}


_LEGACY_FAULTS = {
    **{f"invalid {field}": ToolValidationError(field, expected, allowed=allowed)
       for field, (expected, allowed) in _SEARCH_FIELDS.items()},
    "conversation_id is required": ToolValidationError("conversation_id", "a required value"),
    "search requires query, conversation_id or message_id": ToolValidationError(
        "arguments", "search requires at least one selector", allowed=("query", "conversation_id", "message_id")),
    "conversation_ids must be a list": ToolValidationError("conversation_ids", "a list of conversation IDs"),
    "ignored_chats must contain non-empty chat ids": ToolValidationError(
        "ignored_chats", "an array of non-empty chat IDs"),
    "ignored_chats must be an array of at most 100 chat ids": ToolValidationError(
        "ignored_chats", "an array of at most 100 chat IDs"),
    "invalid offset": ToolValidationError("offset", "a non-negative integer"),
    "invalid limit": ToolValidationError("limit", "an integer from 1 to 100"),
    "history pagination requires channel=telegram": ToolValidationError(
        "channel", "a channel supporting history pagination", allowed=("telegram",)),
    "conversation not found": ToolValidationError("conversation_id", "an accessible ID from userio.channels.list"),
    "diagnostic_chat_not_found": ToolValidationError("conversation_id", "an accessible ID from userio.channels.list"),
    "draft not found": ToolValidationError("draft_id", "an accessible ID returned when preparing a draft"),
    "call not found": ToolValidationError("call_id", "an accessible ID from the call receipt"),
    "meeting not found": ToolValidationError("meeting_id", "an accessible ID from the meeting receipt"),
    "workspace claim not found": ToolValidationError("event_seq", "a claimed sequence from userio.workspace.poll"),
    "draft source not found in this conversation": ToolValidationError(
        "source", "a matching source and message_id for a message in this conversation"),
    "valid lease_token is required": ToolValidationError(
        "lease_token", "the lease token returned by userio.workspace.claim"),
    "completed triage not found": ToolValidationError(
        "event_seq", "a matching event_seq and request_id for a completed triage"),
}


# Preserve exact public refusals for existing callers, not arbitrary exception text.
_PUBLIC_ERROR_TEXTS = frozenset({
    "attachment_empty", "invalid_pdf_signature", "invalid_rtf_signature",
    "unsupported_mcp_document_type", "video_media_unavailable",
    "invalid_video_duration", "video_duration_out_of_range",
    "draft_snapshot_conflict", "unexpected_account_add_arguments", "unsupported_provider",
    "password must be at least 8 characters", "exact_confirmation_required",
    "invalid_file_ref", "message_not_found", "invalid_connector_media", "request_id_conflict",
})


def format_tool_error(error: Exception) -> str:
    # Only trusted schema labels and input types are rendered. Free-form
    # exception text and caller-provided property names are not safe to echo.
    if isinstance(error, CoreBindingError):
        return "unknown"
    if not isinstance(error, ToolValidationError):
        raw = str(error).strip("'")
        if raw in _PUBLIC_ERROR_TEXTS:
            return raw
        if raw.startswith("invalid token"):
            return "invalid arguments: invalid token"
        fault = _LEGACY_FAULTS.get(raw)
        if fault is None:
            return "invalid arguments: check the tool's input schema"
        error = fault
    if error.field == "arguments" and error.expected == "no additional fields":
        got = ", got an unexpected field"
    else:
        got = "" if error.got is _MISSING else f", got {_type_name(error.got)}"
    allowed = "; allowed: " + ", ".join(map(str, error.allowed)) if error.allowed else ""
    return f"field {error.field}: expected {error.expected}{got}{allowed}"


def channel_read_lookup_refusal(
    tool: str, arguments: Mapping[str, Any], error: Exception,
) -> dict[str, Any] | None:
    if tool != "userio.channels.read" or not isinstance(error, KeyError) or error.args not in (
        ("chat not found",), ("message not found",), ("chat_not_found",),
    ):
        return None
    if arguments.get("chat_id") and not arguments.get("message_id"):
        fault = ToolValidationError("chat_id", "an accessible ID from userio.channels.list")
    elif arguments.get("message_id") and not arguments.get("chat_id"):
        fault = ToolValidationError("message_id", "an accessible ID from a separate userio.channels.read by chat_id")
    else:
        return None
    return {"ok": False, "error": format_tool_error(fault), "code": "chat_not_found"}


# Existing result codes are authoritative; add guidance only for an exact known
# refusal whose field is present in the advertised tool schema.
_RESULT_FAULTS = {
    "account_not_found": ("account_ref", "an accessible ID from userio.accounts.list"),
    "contact_account_not_found": ("account_ref", "an accessible ID from userio.accounts.list"),
    "stable_telegram_account_ref_required": ("account_ref", "a Telegram account ID from userio.accounts.list"),
    "conversation_not_found": ("conversation_id", "an accessible ID from userio.channels.list"),
    "action_not_found": ("action_id", "an accessible ID from the Messenger action receipt"),
    "source_not_available": ("event_seq", "an accessible sequence from userio.workspace.poll"),
    "exact_confirmation_required": ("confirm", "the boolean true"),
}


def result_validation_fault(result: Mapping[str, Any], schema: Mapping[str, Any]) -> ToolValidationError | None:
    reason = result.get("code") or result.get("error")
    known = _RESULT_FAULTS.get(reason) if isinstance(reason, str) else None
    if result.get("ok") is False and known and known[0] in schema.get("properties", {}):
        return ToolValidationError(*known)
    return None
