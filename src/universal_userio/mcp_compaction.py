"""Shorter tool answers for agents: every byte of an answer is paid for by its reader."""

from __future__ import annotations

import json
from typing import Any

COMMON_SUFFIX = "_common"
COMPACTION_NOTE = (
    "In lists of rows, fields without a value are left out, and a field with the same value in every row "
    "stands once beside the list, under <list name>_common, instead of in each row."
)
# Below this many rows, saying a value once costs as much as it saves.
_HOIST_ROWS = 3
# A follow-up call takes these from the row itself.
_ROW_IDS = frozenset({"id", "conversation_id", "message_id", "chat_id", "sender_id", "reply_to_id", "reply_to_provider_message_id", "thread_id"})
# Their answer form is set by ChatGPT, not by us.
_FIXED_FORM_TOOLS = frozenset({"search", "fetch"})
# (field, the field of the same row whose text it may repeat)
_REPEATS = (("match_body", "preview"),)


def _has_value(value: Any) -> bool:
    """False and 0 say something; None and empty containers do not."""
    return not (value is None or (isinstance(value, (str, list, dict)) and not value))


def _shorten_row(value: Any) -> Any:
    if isinstance(value, dict):
        short = {key: _shorten_row(item) for key, item in value.items()}
        return {key: item for key, item in short.items() if _has_value(item)}
    return value


def _without_repeats(row: dict[str, Any]) -> dict[str, Any]:
    repeated = {field for field, source in _REPEATS if field in row and row.get(source) == row[field]}
    return {key: value for key, value in row.items() if key not in repeated}


def _same(left: Any, right: Any) -> bool:
    # 1, 1.0 and True are equal in Python, but not in the answer.
    return json.dumps(left, sort_keys=True, default=str) == json.dumps(right, sort_keys=True, default=str)


def _common_fields(rows: list[dict[str, Any]]) -> dict[str, Any]:
    if len(rows) < _HOIST_ROWS:
        return {}
    first, *others = rows
    return {
        key: value for key, value in first.items()
        if key not in _ROW_IDS and all(key in row and _same(row[key], value) for row in others)
    }


def _shorten_lists(payload: dict[str, Any], depth: int) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in payload.items():
        if isinstance(value, dict) and depth:
            result[key] = _shorten_lists(value, depth - 1)
        elif isinstance(value, list) and value and all(isinstance(row, dict) for row in value):
            rows = [_without_repeats(_shorten_row(row)) for row in value]
            name = key + COMMON_SUFFIX
            common = {} if name in payload else _common_fields(rows)
            result[key] = [{field: item for field, item in row.items() if field not in common} for row in rows]
            if common:
                result[name] = common
        else:
            result[key] = value
    return result


def compact_tool_result(tool: Any, payload: dict[str, Any]) -> dict[str, Any]:
    """The same answer without empty fields and repeated values in its rows.

    Errors, answers with a declared schema and the ChatGPT search form stay as they are.
    """
    if payload.get("ok") is False or "schema" in payload or tool in _FIXED_FORM_TOOLS:
        return payload
    return _shorten_lists(payload, 1)
