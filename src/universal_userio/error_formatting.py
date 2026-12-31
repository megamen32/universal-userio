"""Safe, actionable formatting for caller-facing tool validation errors."""
from __future__ import annotations

import re
from typing import Any, Mapping


class ToolValidationError(ValueError):
    """A safe, structured validation failure from a tool schema."""

    def __init__(self, field: str, expected: str, got: Any = None, allowed: tuple[Any, ...] = ()) -> None:
        self.field = field
        self.expected = expected
        self.got = got
        self.allowed = allowed
        super().__init__(field)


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
    return type(value).__name__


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
    if value is None:
        return value
    if field == "channel" and expected == "string":
        value = _channel_alias(value) or value
    if expected == "integer":
        if type(value) is int:
            return value
        if type(value) is float and value.is_integer():
            return int(value)
        if isinstance(value, str) and re.fullmatch(r"[+-]?\d+", value.strip()):
            return int(value)
        raise ToolValidationError(field, "integer", value if isinstance(value, str) else _type_name(value))
    if expected == "number":
        if type(value) in {int, float} and type(value) is not bool:
            return value
        if isinstance(value, str):
            try:
                converted = float(value.strip())
            except ValueError:
                raise ToolValidationError(field, "number", value) from None
            return int(converted) if converted.is_integer() else converted
        raise ToolValidationError(field, "number", _type_name(value))
    if expected == "boolean":
        if type(value) is bool:
            return value
        if isinstance(value, str) and value.casefold() in {"true", "false"}:
            return value.casefold() == "true"
        raise ToolValidationError(field, "boolean", value if isinstance(value, str) else _type_name(value))
    if expected == "array":
        items = spec.get("items", {})
        if isinstance(value, str) and items.get("type") == "string":
            return [value]
        if not isinstance(value, list):
            raise ToolValidationError(field, "array", _type_name(value))
        if items.get("type") == "string" and not all(isinstance(item, str) for item in value):
            raise ToolValidationError(field, "an array of strings", _type_name(next(item for item in value if not isinstance(item, str))))
        return value
    if expected == "string" and not isinstance(value, str):
        raise ToolValidationError(field, "string", _type_name(value))
    if expected == "object" and not isinstance(value, dict):
        raise ToolValidationError(field, "object", _type_name(value))
    return value


def validate_tool_arguments(
    schema: Mapping[str, Any], arguments: Any, *, reject_unknown: bool = True,
) -> tuple[dict[str, Any], tuple[str, ...]]:
    """Normalize lossless caller values and validate top-level MCP arguments."""
    if not isinstance(arguments, dict):
        raise ToolValidationError("arguments", "an object", _type_name(arguments))
    properties = schema.get("properties", {})
    required = schema.get("required", ())
    for field in required:
        if field not in arguments:
            expected = str(properties.get(field, {}).get("type", "a value"))
            raise ToolValidationError(field, f"a required {expected}")
    unknown = tuple(sorted(set(arguments) - set(properties))) if schema.get("additionalProperties") is False else ()
    if unknown and reject_unknown:
        raise ToolValidationError(unknown[0], "no additional fields", allowed=tuple(properties))
    normalized: dict[str, Any] = {}
    for field, value in arguments.items():
        spec = properties.get(field)
        if spec is None:
            continue
        converted = _convert_value(field, spec, value)
        enum = tuple(spec.get("enum", ()))
        if enum and converted not in enum:
            raise ToolValidationError(field, "a known value", converted, enum)
        normalized[field] = converted
    return normalized, unknown


_SEARCH_FIELDS = {
    "scope": ("conversation or message", ("conversation", "message")),
    "mode": ("text, semantic or hybrid", ("text", "semantic", "hybrid")),
    "match_type": ("all, exact or fuzzy", ("all", "exact", "fuzzy")),
}


def format_tool_error(error: Exception, arguments: Mapping[str, Any] | None = None) -> str:
    """Return a safe next-step message without echoing secrets or message text."""
    if isinstance(error, ToolValidationError):
        got = error.got
        allowed = "; allowed: " + ", ".join(map(str, error.allowed)) if error.allowed else ""
        if error.got is None:
            return f"field {error.field}: expected {error.expected}{allowed}"
        got_text = str(got)
        if "secret" in got_text.casefold() or "password" in got_text.casefold() or "token" in got_text.casefold():
            got_text = "<redacted>"
        if len(got_text) > 40:
            got_text = got_text[:37] + "..."
        return f"field {error.field}: expected {error.expected}, got {got_text}{allowed}"
    raw = str(error).strip("'")
    arguments = arguments or {}
    if raw in {"invalid scope", "invalid mode", "invalid match_type"}:
        field = raw.removeprefix("invalid ")
        expected, allowed = _SEARCH_FIELDS[field]
        got = str(arguments.get(field, ""))
        return f"field {field}: expected {expected}, got {got}; allowed: {', '.join(allowed)}"
    if raw == "conversation_ids must be a list":
        return "field conversation_ids: expected a list of conversation ids"
    if raw == "invalid offset":
        return "field offset: expected a non-negative integer"
    if raw == "invalid limit":
        return "field limit: expected an integer from 1 to 100"
    if raw.startswith("invalid token"):
        return "invalid arguments: invalid token"
    safe = re.sub(r"(?i)(token|secret|password|credential)[^,; ]*", r"\1", raw)
    safe = re.sub(r"\s+", " ", safe).strip()
    required = re.fullmatch(r"([A-Za-z_][A-Za-z0-9_]*) is required", safe)
    if required:
        return f"field {required.group(1)}: expected a required value"
    if safe == "invalid arguments" or safe == "":
        return "invalid arguments: invalid value"
    return safe
