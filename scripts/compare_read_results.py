"""Compare 30 repeated read calls against pre/post benchmark stores."""
from __future__ import annotations

import json
import sys
import urllib.request
from http.server import ThreadingHTTPServer
from threading import Thread

from universal_userio.http_api import handler
from universal_userio.runtime import build_service
from run_read_bench import base_arguments


TOOLS = (
    "search", "fetch", "userio.accounts.list", "userio.channels.list",
    "userio.channels.read", "userio.channels.search", "userio.conversation.get",
    "userio.inbox.list_new", "userio.workspace.poll", "userio.channels.export",
)


def call(base: str, name: str, arguments: dict) -> object:
    request = urllib.request.Request(
        base, data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                               "params": {"name": name, "arguments": arguments}}).encode(),
        headers={"Authorization": "Bearer bench-token", "Content-Type": "application/json",
                 "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2026-07-28",
                 "Mcp-Method": "tools/call", "Mcp-Name": name, "Origin": base.rsplit("/mcp", 1)[0]},
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        text = response.read().decode()
    if "data:" in text and not text.lstrip().startswith("{"):
        text = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")][-1]
    return json.loads(text)


def comparable(value):
    """Drop transport/cache timestamps while retaining row order and values."""
    if isinstance(value, dict):
        normalized = {key: comparable(item) for key, item in value.items()
                if key not in {"age_seconds", "reused"}}
        if isinstance(normalized.get("text"), str) and normalized["text"].lstrip().startswith("{"):
            normalized["text"] = json.dumps(comparable(json.loads(normalized["text"])), sort_keys=True)
        return normalized
    if isinstance(value, list):
        return [comparable(item) for item in value]
    return value


def endpoint(db: str):
    service = build_service({"USERIO_DB_PATH": db, "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
                             "USERIO_AI_TOKEN": "synthetic", "USERIO_AI_MODEL": "synthetic"})
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="bench-token"))
    Thread(target=server.serve_forever, daemon=True).start()
    old = service._store._connection.execute("SELECT id FROM conversations ORDER BY updated_at ASC LIMIT 1").fetchone()
    new = service._store._connection.execute("SELECT id FROM conversations ORDER BY updated_at DESC LIMIT 1").fetchone()
    return service, server, f"http://127.0.0.1:{server.server_port}/mcp", base_arguments(
        service._store, str(old[0]), str(new[0]))["new"]


def main(before: str, after: str) -> None:
    left = endpoint(before)
    right = endpoint(after)
    pairs = 0
    try:
        for name in TOOLS:
            for _ in range(3):
                a = call(left[2], name, left[3].get(name, {}))
                b = call(right[2], name, right[3].get(name, {}))
                assert comparable(a) == comparable(b), f"result mismatch for {name}"
                pairs += 1
    finally:
        for service, server, _, _ in (left, right):
            server.shutdown(); server.server_close(); service._store.close()
    print(f"paired_calls={pairs} results_equal=true")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
