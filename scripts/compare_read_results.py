"""Capture 30 synthetic HTTP reads under each code revision, then compare.

Run this script from the candidate checkout with PYTHONPATH pointing to the
baseline or candidate src directory, on separate copies of one synthetic DB.
Never use a customer database; captures retain complete synthetic answers.
"""
from __future__ import annotations

import argparse
import json
import subprocess
from pathlib import Path
import urllib.request
from http.server import ThreadingHTTPServer
from threading import Thread

import universal_userio
from universal_userio.http_api import handler
from universal_userio.runtime import build_service
from run_read_bench import base_arguments
from read_bench_fixture import require_synthetic


TOOLS = (
    "search", "fetch", "userio.accounts.list", "userio.channels.list",
    "userio.channels.read", "userio.channels.search", "userio.conversation.get",
    "userio.inbox.list_new", "userio.workspace.poll", "userio.workspace.policy.get",
)


def call(base: str, name: str, arguments: dict, *, token: str = "bench-token") -> object:
    request = urllib.request.Request(
        base, data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                               "params": {"name": name, "arguments": arguments}}).encode(),
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json",
                 "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2026-07-28",
                 "Mcp-Method": "tools/call", "Mcp-Name": name, "Origin": base.rsplit("/mcp", 1)[0]},
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        text = response.read().decode()
    if "data:" in text and not text.lstrip().startswith("{"):
        text = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")][-1]
    payload = json.loads(text)
    result = payload.get("result") or {}
    body = result.get("structuredContent") or {}
    if payload.get("error") or result.get("isError") or body.get("ok") is False:
        raise ValueError(f"{name}: unsuccessful response")
    return payload


def comparable(value):
    """Normalize only protocol/cache metadata, never a user's message text."""
    if not isinstance(value, dict) or not isinstance(value.get("reply"), dict):
        return value
    reply = value["reply"]
    result = reply.get("result")
    if not isinstance(result, dict) or not isinstance(result.get("structuredContent"), dict):
        return value
    original = result["structuredContent"]
    normalized = dict(original)
    if isinstance(original.get("coverage"), dict):
        # Search coverage is cached; only the age of that cache may vary.
        normalized["coverage"] = {key: item for key, item in original["coverage"].items()
                                  if key != "age_seconds"}
    content = result.get("content")
    if isinstance(content, list) and content:
        first = content[0]
        if isinstance(first, dict) and first.get("type") == "text" and isinstance(first.get("text"), str):
            try:
                decoded = json.loads(first["text"])
            except (ValueError, TypeError):
                decoded = None
            # The first MCP block is the transport's JSON copy of structuredContent.
            # A nonmatching or non-JSON block is data, not a duplicate to normalize.
            if json.dumps(decoded, sort_keys=True) == json.dumps(original, sort_keys=True):
                content = [{**first, "text": json.dumps(normalized, sort_keys=True)}, *content[1:]]
    normalized_result = {**result, "structuredContent": normalized}
    if "content" in result:
        normalized_result["content"] = content
    return {**value, "reply": {**reply, "result": normalized_result}}


def endpoint(db: str):
    require_synthetic(db)
    service = build_service({"USERIO_DB_PATH": db, "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
                             "USERIO_AI_TOKEN": "synthetic", "USERIO_AI_MODEL": "synthetic"})
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="bench-token"))
    Thread(target=server.serve_forever, daemon=True).start()
    old = service._store._connection.execute("SELECT id FROM conversations WHERE source='sms' ORDER BY updated_at ASC LIMIT 1").fetchone()
    new = service._store._connection.execute("SELECT id FROM conversations WHERE source='sms' ORDER BY updated_at DESC LIMIT 1").fetchone()
    token = service._store.issue_access_token(service._store.owner().user_id)
    return service, server, token, f"http://127.0.0.1:{server.server_port}/mcp", base_arguments(
        service._store, str(old[0]), str(new[0]))


def current_revision():
    root = Path(universal_userio.__file__).resolve().parent
    return subprocess.check_output(
        ["git", "-C", str(root), "rev-parse", "HEAD"], text=True
    ).strip()


def capture(db):
    service, server, token, base, arguments = endpoint(db)
    calls = []
    try:
        for name in TOOLS:
            for case in ("new", "largest", "deep"):
                payload = arguments[case].get(name, {})
                calls.append({"tool": name, "case": case, "arguments": payload,
                              "reply": call(base, name, payload, token=token)})
    finally:
        server.shutdown()
        server.server_close()
        service._store.close()
    return {"revision": current_revision(), "calls": calls}


def compare_captures(before, after, *, expected_count=30):
    if not before.get("revision") or not after.get("revision") or before["revision"] == after["revision"]:
        raise ValueError("captures must be taken under distinct source revisions")
    left, right = before["calls"], after["calls"]
    if len(left) != expected_count or len(right) != expected_count:
        raise ValueError(f"expected {expected_count} calls in each capture")
    for a, b in zip(left, right):
        if comparable(a) != comparable(b):
            raise AssertionError(f"result mismatch for {a['tool']} ({a['case']})")
    return len(left)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    capture_args = sub.add_parser("capture")
    capture_args.add_argument("db")
    capture_args.add_argument("output", type=Path)
    compare_args = sub.add_parser("compare")
    compare_args.add_argument("before", type=Path)
    compare_args.add_argument("after", type=Path)
    args = parser.parse_args()
    if args.command == "capture":
        result = capture(args.db)
        with args.output.open("x") as stream:
            json.dump(result, stream)
    else:
        count = compare_captures(json.loads(args.before.read_text()), json.loads(args.after.read_text()))
        print(f"paired_calls={count} results_equal=true")


if __name__ == "__main__":
    main()
