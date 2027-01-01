from __future__ import annotations

import argparse
import cProfile
import io
import json
import pstats
import time
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from universal_userio.http_api import handler
from universal_userio.mcp_company_search import _encode
from universal_userio.mcp_annotations import PROVEN_READ_TOOLS
from universal_userio.mcp_catalog import TOOL_SPECS
from universal_userio.runtime import build_service
from universal_userio.search_surface import search_tool_response


def parse_args():
    parser = argparse.ArgumentParser()
    parser.add_argument("db", type=Path)
    return parser.parse_args()


def call_http(base, name, payload):
    body = json.dumps({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": payload},
    }).encode()
    request = urllib.request.Request(
        base,
        data=body,
        method="POST",
        headers={
            "Authorization": "Bearer bench-token",
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": "2026-07-28",
            "Mcp-Method": "tools/call",
            "Mcp-Name": name,
            "Origin": base.rsplit("/mcp", 1)[0],
        },
    )
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            raw = response.read()
            status = response.status
    except urllib.error.HTTPError as error:
        raw = error.read()
        status = error.code
        return {
            "ok": False,
            "error": f"HTTP {status}",
            "bytes": len(raw),
            "elapsed": round(time.perf_counter() - started, 4),
        }
    except Exception as error:
        return {
            "ok": False,
            "error": f"{type(error).__name__}: {error}",
            "bytes": 0,
            "elapsed": round(time.perf_counter() - started, 4),
        }
    try:
        text = raw.decode("utf-8")
        if "data:" in text and not text.lstrip().startswith("{"):
            data_lines = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")]
            text = data_lines[-1] if data_lines else text
        payload = json.loads(text)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        return {
            "ok": False,
            "error": f"invalid JSON: {error}",
            "bytes": len(raw),
            "elapsed": round(time.perf_counter() - started, 4),
        }
    is_error = bool(payload.get("isError"))
    result = payload.get("result")
    if isinstance(result, dict) and result.get("isError"):
        is_error = True
    if payload.get("error"):
        is_error = True
    error_detail = payload.get("error")
    if is_error and error_detail is None:
        result_content = payload.get("result", {}).get("content", [])
        if result_content:
            error_detail = result_content[0].get("text") if isinstance(result_content[0], dict) else str(result_content[0])
        else:
            error_detail = payload.get("result", {}).get("structuredContent", {}).get("error")
    return {
        "ok": not is_error and status < 400,
        "error": error_detail if is_error else None,
        "bytes": len(raw),
        "elapsed": round(time.perf_counter() - started, 4),
    }


def base_arguments(store, old_chat, new_chat):
    """Use separate normal, oldest, largest and deep-page samples."""
    largest = store._connection.execute(
        "SELECT conversation_id FROM messages WHERE user_id=? "
        "GROUP BY conversation_id ORDER BY COUNT(*) DESC,conversation_id LIMIT 1",
        (store._user(None),),
    ).fetchone()
    largest_chat = str(largest[0]) if largest else new_chat or old_chat
    arguments = {
        "new": _arguments_for_chat(store, new_chat or old_chat),
        "old": _arguments_for_chat(store, old_chat or new_chat),
        "largest": _arguments_for_chat(store, largest_chat),
        "deep": _arguments_for_chat(store, largest_chat),
    }
    arguments["deep"]["userio.channels.search"] = {
        "query": "common", "scope": "message", "mode": "text",
        "conversation_ids": [largest_chat], "match_type": "exact",
        "limit": 100, "offset": 20000,
    }
    arguments["deep"]["userio.workspace.policy.chats.list"]["offset"] = 1000
    return arguments


def _arguments_for_chat(store, chat):
    account = store._connection.execute(
        "SELECT id FROM provider_accounts ORDER BY id LIMIT 1"
    ).fetchone()
    message = store._connection.execute(
        "SELECT m.source,m.message_id,m.conversation_id,c.account_ref "
        "FROM messages m JOIN conversations c ON c.id=m.conversation_id "
        "WHERE m.user_id=? ORDER BY m.rowid LIMIT 1",
        (store._user(None),),
    ).fetchone()
    chat_row = store._connection.execute(
        "SELECT source FROM conversations WHERE user_id=? AND id=?",
        (store._user(None), chat),
    ).fetchone()
    attachment = store._connection.execute(
        "SELECT source,message_id FROM message_attachments ORDER BY message_id LIMIT 1"
    ).fetchone()
    event = store._connection.execute(
        "SELECT seq FROM workspace_events ORDER BY seq LIMIT 1"
    ).fetchone()
    account_ref = str(account[0]) if account else "sms"
    attachment_source = str(attachment[0]) if attachment else "sms"
    attachment_message = str(attachment[1]) if attachment else "missing"
    event_seq = int(event[0]) if event else 1
    fetch_id = _encode({
        "source": str(message[0]) if message else "sms",
        "account_ref": str(message[3] or "") if message else "",
        "conversation_id": str(message[2]) if message else chat,
        "message_id": str(message[1]) if message else "missing",
    })
    chat_source = str(chat_row[0]) if chat_row else "sms"
    return {
        "search": {"query": "common"},
        "fetch": {"id": fetch_id},
        "userio.channels.list": {
            "channel": "sms", "limit": 100, "search": "common",
            "scope": "conversation", "match_type": "exact", "offset": 0,
        },
        "userio.channels.search": {
            "query": "common", "scope": "message", "mode": "text",
            "conversation_ids": [chat], "match_type": "exact",
            "limit": 100, "offset": 0,
        },
        "userio.channels.read": {
            "channel": chat_source, "chat_id": chat, "history_limit": 100,
            "include_images": False,
        },
        "userio.workspace.poll": {"after": 0, "limit": 100},
        "userio.workspace.claim_log": {"event_seq": event_seq},
        "userio.workspace.policy.chats.list": {
            "source": "sms", "limit": 200, "offset": 0,
        },
        "userio.workspace.policy.evaluate": {"conversation_id": chat},
        "userio.inbox.list_new": {"limit": 100, "channel": "sms"},
        "userio.conversation.get": {"conversation_id": chat},
        "userio.accounts.list": {},
        "userio.messenger.events": {
            "account_ref": account_ref, "after": 0, "limit": 100,
        },
        "userio.messenger.capabilities": {"account_ref": account_ref},
        "userio.messenger.get": {"action_id": "missing"},
        "userio.calls.matrix.get": {"call_id": "missing"},
        "userio.calls.telegram.get": {"call_id": "missing"},
        "userio.calls.dion.get": {"call_id": "missing"},
        "userio.meetings.telemost.get": {"meeting_id": "missing"},
        "userio.diagnostic.get": {"conversation_id": chat},
        "userio.messenger.question.audit": {"event_seq": event_seq},
        "userio.workspace.exclusions.list": {},
        "userio.workspace.policy.get": {},
        "userio.workspace.triage.get": {},
        "userio.channels.export": {
            "conversation_id": chat, "max_messages": 100,
        },
        "userio.messenger.attachments.get": {
            "source": attachment_source, "message_id": attachment_message,
        },
    }


def search_split(service):
    store = service._store
    arguments = {"query": "common", "scope": "message", "mode": "text", "limit": 100}
    profile = cProfile.Profile()
    started = time.perf_counter()
    profile.enable()
    result = search_tool_response(store, arguments, user_id=store._user(None))
    profile.disable()
    core_seconds = time.perf_counter() - started
    output_started = time.perf_counter()
    encoded = json.dumps(result, ensure_ascii=False)
    json_seconds = time.perf_counter() - output_started
    stats = pstats.Stats(profile, stream=io.StringIO())
    sql_seconds = sum(
        stat[3]
        for key, stat in stats.stats.items()
        if "execute" in str(key)
    )
    return {
        "core_seconds": round(core_seconds, 4),
        "sql_seconds": round(sql_seconds, 4),
        "python_seconds": round(max(0.0, core_seconds - sql_seconds), 4),
        "json_seconds": round(json_seconds, 4),
        "json_bytes": len(encoded.encode()),
        "result_count": len(result.get("results", [])),
    }


def main():
    options = parse_args()
    environment = {
        "USERIO_DB_PATH": str(options.db),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "synthetic",
        "USERIO_AI_MODEL": "synthetic",
    }
    service = build_service(environment)
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="bench-token"))
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}/mcp"
    old_row = service._store._connection.execute(
        "SELECT id FROM conversations ORDER BY updated_at ASC LIMIT 1"
    ).fetchone()
    new_row = service._store._connection.execute(
        "SELECT id FROM conversations ORDER BY updated_at DESC LIMIT 1"
    ).fetchone()
    old_chat = str(old_row[0]) if old_row else ""
    new_chat = str(new_row[0]) if new_row else ""
    arguments = base_arguments(service._store, old_chat, new_chat)
    # accounts.add returns a provider login URL, not a local-store read.
    specs = sorted(s.name for s in TOOL_SPECS
                   if s.name in PROVEN_READ_TOOLS and s.name != "userio.accounts.add")
    results = []
    for name in specs:
        runs = []
        case_medians = {}
        for case, payloads in arguments.items():
            samples = []
            for _ in range(3):
                run = call_http(base, name, payloads.get(name, {}))
                run["case"] = case
                samples.append(run)
            runs.extend(samples)
            case_medians[case] = (
                sorted(run["elapsed"] for run in samples)[1]
                if all(run["ok"] for run in samples) else None
            )
        results.append({
            "name": name,
            "case_medians": case_medians,
            "runs": runs,
            "all_ok": all(run["ok"] for run in runs),
            "answer_bytes": [run["bytes"] for run in runs],
        })
    print(json.dumps({
        "db": str(options.db),
        "tools": results,
        "search_split": search_split(service),
    }, ensure_ascii=False))
    server.shutdown()
    server.server_close()
    service._store.close()


if __name__ == "__main__":
    main()
