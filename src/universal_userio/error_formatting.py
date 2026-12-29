"""Safe, actionable formatting for caller-facing tool validation errors."""
from __future__ import annotations

import re
from typing import Any, Mapping


_SEARCH_FIELDS = {
    "scope": ("conversation or message", ("conversation", "message")),
    "mode": ("text, semantic or hybrid", ("text", "semantic", "hybrid")),
    "match_type": ("all, exact or fuzzy", ("all", "exact", "fuzzy")),
}


def format_tool_error(error: Exception, arguments: Mapping[str, Any] | None = None) -> str:
    """Return a safe next-step message without echoing secrets or message text."""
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
    return f"invalid arguments: {safe or 'invalid value'}"
