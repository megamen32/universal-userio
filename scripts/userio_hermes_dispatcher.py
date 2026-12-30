#!/usr/bin/env python3
"""Triage UserIO events, ask through NoticePlace, and run Fast Agent on demand."""

from __future__ import annotations

import json
import math
import os
import re
import sqlite3
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from datetime import datetime, timezone
from zoneinfo import ZoneInfo
from typing import Any, Callable

# Preserve the existing script path and module exports for both direct script
# execution and import by filename. The support package must sit beside it.
if __package__:
    from .userio_hermes_dispatcher_lib import *
else:
    _support_dir = os.path.dirname(os.path.abspath(__file__))
    _inserted_support_dir = _support_dir not in sys.path
    if _inserted_support_dir:
        sys.path.insert(0, _support_dir)
    try:
        from userio_hermes_dispatcher_lib import *
    finally:
        if _inserted_support_dir:
            sys.path.remove(_support_dir)


def build_dispatcher() -> Dispatcher:
    lease_seconds = int(os.environ.get("USERIO_CLAIM_LEASE_SECONDS", "600"))
    userio = JsonHttp(
        os.environ.get("USERIO_BASE_URL", "http://127.0.0.1:18093"),
        token=_credential("USERIO_API_TOKEN"),
        timeout=float(os.environ.get("USERIO_HTTP_TIMEOUT_SECONDS", "75")),
    )
    cursor_file = os.environ.get(
        "USERIO_CLAIM_CURSOR_FILE", "/var/lib/hermes-userio-dispatcher/cursor.json"
    )
    after = load_or_initialize_cursor(userio, cursor_file)
    herder = JsonHttp(os.environ.get("AGENT_HERDER_URL", "http://127.0.0.1:18787"))
    claims = UserIOClaims(
            userio, os.environ.get("USERIO_WORKER_ID", "fast-agent@server-100"),
        lease_seconds, after=after,
        )
    noticeplace_recipient = _credential("USERIO_NOTICEPLACE_RECIPIENT")
    noticeplace_project = _credential("USERIO_NOTICEPLACE_PROJECT")
    noticeplace_http = JsonHttp(
        _noticeplace_base_url(_credential("USERIO_NOTICEPLACE_EVENT_URL")),
        token=_credential("USERIO_NOTICEPLACE_TOKEN"),
    )
    triage = UserIOTriage(userio)
    return Dispatcher(
        claims,
        triage,
        NoticePlaceHumanRequests(
            noticeplace_http,
            project=noticeplace_project,
            recipient=noticeplace_recipient,
            expires_seconds=int(os.environ.get("NOTICEPLACE_REQUEST_EXPIRES_SECONDS", "86400")),
        ),
        PendingRequestStore(os.environ.get(
            "NOTICEPLACE_PENDING_DB",
            "/var/lib/hermes-userio-dispatcher/pending-requests.sqlite3",
        )),
        AgentHerderFastAgent(
            herder,
            cwd=os.environ.get("FAST_AGENT_INBOX_CWD", "/var/lib/hermes-userio-dispatcher"),
            model=os.environ.get(
                "FAST_AGENT_INBOX_MODEL", "generic.minimax/MiniMax-M2.7",
            ),
            timeout_seconds=int(os.environ.get("FAST_AGENT_INBOX_TIMEOUT_SECONDS", "1100")),
            poll_seconds=float(os.environ.get("FAST_AGENT_INBOX_POLL_SECONDS", "2")),
        ),
        deep_jobs=UserIOSecretaryDeepJobs(userio),
        pair_guard_path=os.environ.get(
            "USERIO_PILOT_PAIR_GUARD_FILE",
            "/var/lib/hermes-userio-dispatcher/pilot-pair-guard.json",
        ),
    )


def load_or_initialize_cursor(http: JsonHttp, path: str) -> int:
    """Persist a first-start watermark so historical events are not replayed."""
    try:
        with open(path, encoding="utf-8") as stream:
            payload = json.load(stream)
        cursor = payload.get("after")
        if type(cursor) is not int or cursor < 0:
            raise ValueError("invalid persisted cursor")
        return cursor
    except FileNotFoundError:
        page = http.request("GET", "/v1/workspace/events?after=0&limit=1")
        head = page.get("head")
        if type(head) is not int or head < 0:
            raise RuntimeError("UserIO workspace head is invalid")
        directory = os.path.dirname(path) or "."
        os.makedirs(directory, mode=0o700, exist_ok=True)
        temporary = path + f".tmp.{os.getpid()}"
        descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            with os.fdopen(descriptor, "w", encoding="utf-8") as stream:
                json.dump({"after": head}, stream, separators=(",", ":"))
                stream.write("\n")
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temporary, path)
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)
        return head


def main() -> int:
    dispatcher = build_dispatcher()
    idle_seconds = max(1.0, float(os.environ.get("USERIO_IDLE_POLL_SECONDS", "5")))
    failure_seconds = max(5.0, float(os.environ.get("USERIO_FAILURE_BACKOFF_SECONDS", "30")))
    while True:
        try:
            worked = dispatcher.run_once()
            time.sleep(failure_seconds if dispatcher.last_failed else (0.2 if worked else idle_seconds))
        except KeyboardInterrupt:
            return 0
        except Exception as error:
            print(json.dumps({
                "event": "dispatcher_error",
                "error": f"{type(error).__name__}: {_bounded_text(error, 1000)}",
            }), file=sys.stderr, flush=True)
            time.sleep(failure_seconds)


if __name__ == "__main__":
    raise SystemExit(main())
