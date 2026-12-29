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


def validate_tool_arguments(schema: Mapping[str, Any], arguments: Any) -> None:
    """Validate top-level MCP arguments without exposing their contents."""
    if not isinstance(arguments, dict):
        raise ToolValidationError("arguments", "an object", _type_name(arguments))
    properties = schema.get("properties", {})
    required = schema.get("required", ())
    for field in required:
        if field not in arguments:
            expected = str(properties.get(field, {}).get("type", "a value"))
            raise ToolValidationError(field, f"a required {expected}")
    if schema.get("additionalProperties") is False:
        unknown = sorted(set(arguments) - set(properties))
        if unknown:
            raise ToolValidationError(unknown[0], "no additional fields", allowed=tuple(properties))
    for field, value in arguments.items():
        spec = properties.get(field)
        if not spec or value is None:
            continue
        expected_type = spec.get("type")
        valid = {
            "string": isinstance(value, str),
            "integer": type(value) is int,
            "number": type(value) in {int, float} and type(value) is not bool,
            "boolean": type(value) is bool,
            "array": isinstance(value, list),
            "object": isinstance(value, dict),
        }.get(expected_type, True)
        if not valid:
            raise ToolValidationError(field, str(expected_type), _type_name(value))
        enum = tuple(spec.get("enum", ()))
        if enum and value not in enum:
            raise ToolValidationError(field, f"one of {', '.join(map(str, enum))}", value, enum)


_SEARCH_FIELDS = {
    "scope": ("conversation or message", ("conversation", "message")),
    "mode": ("text, semantic or hybrid", ("text", "semantic", "hybrid")),
    "match_type": ("all, exact or fuzzy", ("all", "exact", "fuzzy")),
}


def format_tool_error(error: Exception, arguments: Mapping[str, Any] | None = None) -> str:
    """Return a safe next-step message without echoing secrets or message text."""
    if isinstance(error, ToolValidationError):
        got = error.got
        if error.allowed:
            allowed = "; allowed: " + ", ".join(map(str, error.allowed))
        else:
            allowed = ""
        if error.got is None:
            return f"field {error.field}: expected {error.expected}{allowed}"
        return f"field {error.field}: expected {error.expected}, got {got}{allowed}"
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
