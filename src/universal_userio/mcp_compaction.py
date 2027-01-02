from __future__ import annotations

from collections.abc import Iterable
from typing import Any

_EMPTY = (None, "", False, [], {})
_ROW_LIST_KEYS = frozenset({
    "results", "messages", "events", "accounts", "conversations",
    "items", "rows", "chats",
})
_TEXT_KEYS = frozenset({
    "body", "text", "preview", "match_body", "excerpt", "snippet",
    "title", "display_name", "sender", "subject", "filename", "content",
    "error", "next_step", "check", "reason",
})
_FOLLOW_UP_KEYS = frozenset({
    "id", "conversation_id", "message_id", "account_ref", "peer_id",
    "provider_message_id", "chat_id",
})


def _empty(value: Any) -> bool:
    return value in _EMPTY


def _schema_fields(tool_specs: Iterable[Any]) -> set[str]:
    fields: set[str] = set()
    for spec in tool_specs:
        schema = getattr(spec, "input_schema", spec)
        if isinstance(schema, dict):
            properties = schema.get("properties", {})
            if isinstance(properties, dict):
                fields.update(properties)
    return fields


def _is_usable(key: str, *, schema_fields: set[str]) -> bool:
    if key in _FOLLOW_UP_KEYS:
        return True
    if key in schema_fields:
        return True
    if key in _TEXT_KEYS:
        return True
    return False


def _compact_rows(rows: list[dict[str, Any]], *, schema_fields: set[str]) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    common: dict[str, Any] = {}
    keys = set().union(*(row.keys() for row in rows))
    for key in sorted(keys):
        values = [row.get(key) for row in rows]
        if (
            len(rows) > 1
            and key not in _FOLLOW_UP_KEYS
            and _is_usable(key, schema_fields=schema_fields)
            and not _empty(values[0])
            and all(value == values[0] for value in values)
        ):
            common[key] = values[0]

    compacted: list[dict[str, Any]] = []
    for row in rows:
        item: dict[str, Any] = {}
        for key, value in row.items():
            if key in common or _empty(value) or not _is_usable(key, schema_fields=schema_fields):
                continue
            if key in {"excerpt", "snippet"} and value == row.get("body"):
                continue
            item[key] = value
        compacted.append(item)
    return compacted, common


def compact_mcp_result(
    result: dict[str, Any],
    *,
    tool_specs: Iterable[Any],
) -> dict[str, Any]:
    schema_fields = _schema_fields(tool_specs)
    compacted: dict[str, Any] = {}
    common_by_list: dict[str, dict[str, Any]] = {}
    for key, value in result.items():
        if (
            key in _ROW_LIST_KEYS
            and isinstance(value, list)
            and all(isinstance(row, dict) for row in value)
        ):
            rows, common = _compact_rows(value, schema_fields=schema_fields)
            compacted[key] = rows
            if common:
                common_by_list[key] = common
        else:
            compacted[key] = value
    if common_by_list:
        compacted["common"] = common_by_list
    return compacted
