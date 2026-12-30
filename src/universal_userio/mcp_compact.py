"""Pure compaction of MCP tool answers.

The web and HTTP APIs keep their existing projections. This module is used only
by the MCP transport, where repeated row metadata is expensive for the model.
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from copy import deepcopy
from typing import Any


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
    "count", "offset", "limit", "sent",
}
_WORKSPACE_EVENT_FIELDS = {
    "seq", "source", "message_id", "conversation_id", "sender", "body",
    "received_at", "direction", "sender_is_bot", "route_id", "account_ref",
    "peer_id", "conversation_kind", "body_truncated",
}


def _schema_fields(specs: Iterable[object] = ()) -> set[str]:
    fields = set(_BASE_FOLLOW_UP_FIELDS)

    def visit(value: object) -> None:
        schema = getattr(value, "input_schema", None)
        if schema is not None:
            visit(schema)
            return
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


def _compact_rows(
    rows: list[Mapping[str, Any]],
    follow_up_fields: set[str],
    accepted_fields: set[str],
    protected_fields: set[str],
) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    if not rows:
        return [], {}
    present = set.intersection(*(set(row) for row in rows))
    common: dict[str, Any] = {}
    for key in sorted(present):
        values = [row[key] for row in rows]
        value = values[0]
        if key in follow_up_fields or key in protected_fields or key in accepted_fields or _empty(value):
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
            if isinstance(value, bool) and not value and key not in protected_fields and key not in accepted_fields and all(row.get(key) is False for row in rows):
                continue
            if key.endswith(("_id", "_ref")) and key not in accepted_fields:
                continue
            if key in _DUPLICATE_LABELS and any(
                other != key and row.get(other) == value
                for other in ("body", "text", "content", "title")
            ):
                continue
            output[key] = deepcopy(value)
        compacted.append(output)
    return compacted, common


def compact_mcp_answer(
    tool_name: str,
    payload: Mapping[str, Any],
    *,
    tool_specs: Iterable[object] = (),
) -> dict[str, Any]:
    """Return a compact MCP-only copy without changing declared contract fields."""
    result = deepcopy(dict(payload))
    accepted_fields = _schema_fields(tool_specs)
    protected_fields = set(_PROTECTED_FIELDS)
    if tool_name == "userio.workspace.poll":
        protected_fields.update(_WORKSPACE_EVENT_FIELDS)
    candidates = _row_candidates(result)
    provisional: list[tuple[str, list[Mapping[str, Any]], list[dict[str, Any]], dict[str, Any]]] = []
    hoisted_values: dict[str, set[object]] = {}
    for key, rows in candidates:
        compacted, hoisted = _compact_rows(
            rows, _BASE_FOLLOW_UP_FIELDS, accepted_fields, protected_fields
        )
        provisional.append((key, rows, compacted, hoisted))
        for field, value in hoisted.items():
            hoisted_values.setdefault(field, set()).add(repr(value))
    conflicting = {field for field, values in hoisted_values.items() if len(values) > 1}
    common: dict[str, Any] = {}
    for key, rows, compacted, hoisted in provisional:
        if conflicting.intersection(hoisted):
            compacted, hoisted = _compact_rows(
                rows,
                _BASE_FOLLOW_UP_FIELDS,
                accepted_fields,
                protected_fields | conflicting,
            )
        result[key] = compacted
        common.update(hoisted)
    if common:
        result["common"] = common
    return result
