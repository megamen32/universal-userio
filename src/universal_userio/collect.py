"""Operator-published site collection tasks and browser-agent results.

Tasks live in one JSON file the operator edits; results are appended to a
JSONL file by authenticated clients (the browser extension). Deliberately no
database and no scheduler: the extension polls, the operator edits the file.
"""

from __future__ import annotations

import json
import os
import threading
import time
from pathlib import Path

from .rust_core_binding import CoreBindingError, evaluate_result

TASKS_FILE = Path(os.environ.get("USERIO_COLLECT_TASKS_FILE", "/var/lib/universal-userio/collect-tasks.json"))
RESULTS_FILE = Path(os.environ.get("USERIO_COLLECT_RESULTS_FILE", "/var/lib/universal-userio/collect-results.jsonl"))
MAX_RESULT_BYTES = 1_000_000

_LOCK = threading.Lock()


# REMOVE_AFTER 2027-01-31: retire the Python file-backed collection task/result adapter
# after the Rust boundary preserves the authenticated JSON/JSONL contract and byte limits.
# Keep existing operator task/result files; this marker is for the implementation, not data.
def load_tasks() -> list[dict]:
    try:
        raw = TASKS_FILE.read_text(encoding="utf-8")
    except FileNotFoundError:
        return []
    tasks = json.loads(raw)
    if not isinstance(tasks, list):
        raise ValueError("collect tasks file must contain a JSON list")
    return tasks


def active_tasks() -> dict:
    published = []
    for task in load_tasks():
        if not isinstance(task, dict) or not task.get("active", True):
            continue
        task_id = str(task.get("id") or "").strip()
        if not task_id:
            raise ValueError("collect task requires a non-empty id")
        published.append({
            "id": task_id,
            "type": "universal.collect.task.v1",
            "title": str(task.get("title") or task_id),
            "site": str(task.get("site") or ""),
            "recipe": dict(task.get("recipe") or {}),
            "every_sec": int(task.get("every_sec") or 300),
        })
    return {"tasks": published}


def append_result(payload: dict, *, user: str) -> None:
    task_id = str(payload.get("task_id") or "").strip()
    if not task_id:
        raise ValueError("task_id required")
    if str(payload.get("status") or "") not in {"ok", "error"}:
        raise ValueError("status must be ok or error")
    record = {
        "type": "universal.collect.result.v1",
        "task_id": task_id,
        "status": str(payload["status"]),
        "http_status": int(payload.get("http_status") or 0),
        "data": payload.get("data"),
        "error": payload.get("error"),
        "fetched_at": str(payload.get("fetched_at") or ""),
        "agent": str(payload.get("agent") or ""),
        "user": user,
        "received_at": time.time(),
    }
    encoded = json.dumps(record, ensure_ascii=False)
    if len(encoded.encode()) > MAX_RESULT_BYTES:
        raise ValueError("result exceeds MAX_RESULT_BYTES")
    RESULTS_FILE.parent.mkdir(parents=True, exist_ok=True)
    with _LOCK:
        with RESULTS_FILE.open("a", encoding="utf-8") as handle:
            handle.write(encoded + "\n")


_RESULT_PAGE_BATCH = 256


def _result_task_descriptor(value: object) -> str | None:
    if not isinstance(value, str):
        return None
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        # External JSONL may decode an escaped lone surrogate. It cannot
        # match a valid UTF-8 query and must not poison the other descriptors.
        return None
    return value


def _select_result_page(records: list[dict], task_id: str | None, limit: int, *, evaluator=None) -> list[dict]:
    """Select a newest-first page from an already parsed bounded object batch."""
    if not records or limit <= 0:
        return []
    if evaluator is None:
        # REMOVE_AFTER 2027-01-31: retire the Python selector after compiled
        # authenticated collection result page parity and selected core cutover.
        return [record for record in records if not task_id or record.get("task_id") == task_id][:limit]
    # Only matching identifiers cross the local pure ABI, never result bodies,
    # errors, users or timestamps. A non-string ID cannot match a string filter.
    task_ids = [_result_task_descriptor(record.get("task_id")) if task_id else None
                for record in records]
    result = evaluate_result(evaluator, "collect.select_result_page", {
        "task_ids": task_ids, "task_id": task_id or None, "limit": limit,
    })
    if type(result) is not dict or set(result) != {"indices"} or type(result["indices"]) is not list:
        raise CoreBindingError()
    indices = result["indices"]
    if len(indices) > limit:
        raise CoreBindingError()
    previous = -1
    selected = []
    for index in indices:
        # Recheck shape, ordering and the exact requested filter before
        # projecting any stored record out of the authenticated adapter.
        if (type(index) is not int or not previous < index < len(records)
                or (task_id and task_ids[index] != task_id)):
            raise CoreBindingError()
        selected.append(records[index])
        previous = index
    return selected


def read_results(task_id: str | None = None, *, limit: str = "50", evaluator=None) -> dict:
    try:
        count = int(limit)
    except (TypeError, ValueError):
        raise ValueError("limit must be an integer") from None
    count = max(1, min(count, 500))
    try:
        lines = RESULTS_FILE.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        lines = []
    # Read from the newest physical line first, preserving append order. A
    # parseable JSON scalar or list is still not a collection result object.
    # Keep the pure ABI bounded and never transmit stored payloads.
    results = []
    batch = []
    for line in reversed(lines):
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(record, dict):
            continue
        batch.append(record)
        if len(batch) == _RESULT_PAGE_BATCH:
            results.extend(_select_result_page(batch, task_id, count-len(results), evaluator=evaluator))
            if len(results) == count:
                return {"results": results}
            batch = []
    results.extend(_select_result_page(batch, task_id, count-len(results), evaluator=evaluator))
    return {"results": results}
