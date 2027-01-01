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
from universal_userio.runtime import build_service
from universal_userio.search_surface import search_tool_response
from read_bench_fixture import ACTION_ID, CALL_ID, SHARE_ID, TELEMETRY_EXCLUSIONS, local_call_receipts, require_synthetic


def parse_args():
    parser = argparse.ArgumentParser()
    parser.add_argument("db", type=Path)
    return parser.parse_args()


def call_http(base, name, payload, *, token="bench-token"):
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
            "Authorization": f"Bearer {token}",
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


def discover_tools(base, *, token="bench-token"):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}).encode()
    request = urllib.request.Request(base, data=body, headers={
        "Authorization": f"Bearer {token}", "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2026-07-28",
        "Mcp-Method": "tools/list", "Origin": base.rsplit("/mcp", 1)[0],
    })
    with urllib.request.urlopen(request, timeout=30) as response:
        text = response.read().decode()
    if "data:" in text and not text.lstrip().startswith("{"):
        text = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")][-1]
    return json.loads(text)["result"]["tools"]


def partition_manifest(descriptors):
    readonly = {spec["name"] for spec in descriptors if spec.get("annotations", {}).get("readOnlyHint") is True}
    excluded = {name: TELEMETRY_EXCLUSIONS[name] for name in sorted(readonly & TELEMETRY_EXCLUSIONS.keys())}
    return sorted(readonly - excluded.keys()), excluded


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
    arguments["new"]["userio.channels.list"] = {"limit": 100}
    arguments["largest"]["userio.channels.list"] = {"limit": 100, "conversation_ids": [largest_chat]}
    arguments["deep"]["userio.channels.list"] = {
        "channel": "sms", "limit": 100, "search": "common", "scope": "message",
        "mode": "text", "match_type": "exact", "offset": 20000,
        "conversation_ids": [largest_chat],
    }
    arguments["deep"]["userio.workspace.policy.chats.list"]["offset"] = 1000
    return arguments


def _arguments_for_chat(store, chat):
    account = store._connection.execute(
        "SELECT id FROM provider_accounts WHERE user_id=? ORDER BY id LIMIT 1",
        (store._user(None),),
    ).fetchone()
    message = store._connection.execute(
        "SELECT m.source,m.message_id,m.conversation_id,c.account_ref "
        "FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id "
        "WHERE m.user_id=? AND m.conversation_id=? ORDER BY m.received_at DESC,m.rowid DESC LIMIT 1",
        (store._user(None), chat),
    ).fetchone()
    attachment = store._connection.execute(
        "SELECT a.source,a.message_id FROM messages m JOIN message_attachments a "
        "ON a.user_id=m.user_id AND a.source=m.source AND a.message_id=m.message_id "
        "WHERE m.user_id=? AND m.conversation_id=? ORDER BY m.received_at DESC,m.rowid DESC LIMIT 1",
        (store._user(None), chat),
    ).fetchone()
    event = store._connection.execute(
        "SELECT seq FROM workspace_events WHERE user_id=? AND conversation_id=? ORDER BY seq LIMIT 1",
        (store._user(None), chat),
    ).fetchone()
    with store._connection as db:
        diagnosed = db.execute("SELECT 1 FROM sqlite_master WHERE name='diagnostic_chats'").fetchone()
        diagnostic = db.execute("SELECT conversation_id FROM diagnostic_chats WHERE user_id=? ORDER BY conversation_id LIMIT 1", (store._user(None),)).fetchone() if diagnosed else None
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
            "chat_id": chat, "include_images": False,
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
        "userio.accounts.add": {"provider": "telegram"},
        "userio.profile_share.list": {},
        "userio.profile_share.audit": {"share_id": SHARE_ID},
        "userio.messenger.events": {
            "account_ref": account_ref, "after": 0, "limit": 100,
        },
        "userio.messenger.capabilities": {"account_ref": account_ref},
        "userio.messenger.get": {"action_id": ACTION_ID},
        "userio.calls.matrix.get": {"call_id": CALL_ID},
        "userio.calls.telegram.get": {"call_id": CALL_ID},
        "userio.calls.dion.get": {"call_id": CALL_ID},
        "userio.meetings.telemost.get": {"meeting_id": "00000000-0000-4000-8000-000000000001"},
        "userio.diagnostic.get": {"conversation_id": str(diagnostic[0]) if diagnostic else chat},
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
    require_synthetic(options.db)
    environment = {
        "USERIO_DB_PATH": str(options.db),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "synthetic",
        "USERIO_AI_MODEL": "synthetic",
    }
    service = build_service(environment)
    calls = local_call_receipts(service)
    token = service._store.issue_access_token(service._store.owner().user_id)
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="bench-token"))
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}/mcp"
    old_row = service._store._connection.execute(
        "SELECT id FROM conversations WHERE source='sms' ORDER BY updated_at ASC LIMIT 1"
    ).fetchone()
    new_row = service._store._connection.execute(
        "SELECT id FROM conversations WHERE source='sms' ORDER BY updated_at DESC LIMIT 1"
    ).fetchone()
    old_chat = str(old_row[0]) if old_row else ""
    new_chat = str(new_row[0]) if new_row else ""
    arguments = base_arguments(service._store, old_chat, new_chat)
    manifest = discover_tools(base, token=token)
    specs, excluded = partition_manifest(manifest)
    results = []
    for name in specs:
        runs = []
        case_medians = {}
        for case, payloads in arguments.items():
            samples = []
            for _ in range(3):
                run = call_http(base, name, payloads.get(name, {}), token=token)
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
        "manifest_count": len(manifest),
        "read_only_count": len(specs) + len(excluded),
        "excluded_provider_reads": excluded,
        "tools": results,
        "search_split": search_split(service),
    }, ensure_ascii=False))
    server.shutdown()
    server.server_close()
    service._store.close()
    calls.cleanup()


if __name__ == "__main__":
    main()
