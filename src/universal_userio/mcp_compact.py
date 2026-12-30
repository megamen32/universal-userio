"""Pure compaction of MCP tool answers.

The web and HTTP APIs keep their existing projections.  This module is used only
by the MCP transport, where repeated row metadata is expensive for the model.
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from copy import deepcopy
from typing import Any


# These names are usable by a later UserIO call.  The transport adds all names
# from TOOL_SPECS at import time, while the small base set keeps this function
# useful in isolation and in tests.
_BASE_FOLLOW_UP_FIELDS = {
    "id", "conversation_id", "chat_id", "message_id", "draft_id", "file_ref",
    "request_id", "event_seq", "worker_id", "lease_token", "sender_id",
    "reply_id", "reply_to_id", "author_id", "user_id", "from_id", "to_id",
    "parent_id",
}
_DUPLICATE_LABELS = {"excerpt", "snippet", "summary", "preview"}
_PROTECTED_FIELDS = {
    "ok", "error", "code", "status", "state", "result", "warnings", "content",
    "text", "body", "title", "name", "description", "url", "sender", "direction",
    "created_at", "updated_at", "timestamp", "time", "sent_at", "unread_count",
    "count", "offset", "limit",
}


def _schema_fields(specs: Iterable[object] = ()) -> set[str]:
    fields = set(_BASE_FOLLOW_UP_FIELDS)
    def visit(value: object) -> None:
        if isinstance(value, Mapping):
            properties = value.get("properties")
            if isinstance(properties, Mapping):
                fields.update(str(key) for key in properties)
                for child in properties.values():
                    visit(child)
            for child in value.values():
                if isinstance(child, (Mapping, list, tuple)):
                    visit(child)
        elif isinstance(value, (list, tuple)):
            for child in value:
                visit(child)
    visit(list(specs))
    return fields


def _empty(value: object) -> bool:
    return value is None or value == "" or value == [] or value == {} or value == ()


def _row_candidates(payload: Mapping[str, Any]) -> list[tuple[str, list[Mapping[str, Any]]]]:
    candidates: list[tuple[str, list[Mapping[str, Any]]]] = []
    for key, value in payload.items():
        if not isinstance(value, list) or len(value) < 2 or not all(isinstance(row, Mapping) for row in value):
            continue
        candidates.append((str(key), [dict(row) for row in value]))
    return candidates


def _compact_rows(rows: list[Mapping[str, Any]], follow_up_fields: set[str], accepted_fields: set[str]) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    if not rows:
        return [], {}
    present = set.intersection(*(set(row) for row in rows))
    common: dict[str, Any] = {}
    for key in sorted(present):
        values = [row[key] for row in rows]
        value = values[0]
        if key in follow_up_fields or key in _PROTECTED_FIELDS or _empty(value):
            continue
        if isinstance(value, bool) and not value and all(item is False for item in values):
            continue
        if all(item == value for item in values):
            common[key] = deepcopy(value)

    compacted: list[dict[str, Any]] = []
    for row in rows:
        output: dict[str, Any] = {}
        for key, value in row.items():
            if key in common:
                continue
            if _empty(value):
                continue
            if isinstance(value, bool) and not value and key not in _PROTECTED_FIELDS and all(row.get(key) is False for row in rows):
                continue
            # Unknown internal identifiers cannot be used by a subsequent tool.
            if (key.endswith(("_id", "_ref")) and key not in accepted_fields):
                continue
            # Keep all non-empty text verbatim.  Only remove a duplicate label
            # when the exact text is already present under a useful field.
            if key in _DUPLICATE_LABELS and any(
                other != key and row.get(other) == value
                for other in ("body", "text", "content", "title")
            ):
                continue
            output[key] = deepcopy(value)
        compacted.append(output)
    return compacted, common


def compact_mcp_answer(tool_name: str, payload: Mapping[str, Any], *, tool_specs: Iterable[object] = ()) -> dict[str, Any]:
    """Return a compact MCP-only copy without changing text or follow-up IDs.

    ``tool_name`` is intentionally part of the API for future per-tool rules;
    current compaction is shape based and therefore safe for all read answers.
    """
    del tool_name
    result = deepcopy(dict(payload))
    accepted_fields = _schema_fields(tool_specs)
    follow_up_fields = set(_BASE_FOLLOW_UP_FIELDS)
    common: dict[str, Any] = {}
    for key, rows in _row_candidates(result):
        compacted, hoisted = _compact_rows(rows, follow_up_fields, accepted_fields)
        result[key] = compacted
        common.update(hoisted)
    if common:
        result["common"] = common
    return result
