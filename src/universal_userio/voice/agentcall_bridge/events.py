"""Call events and authorized local event-stream fanout."""

from __future__ import annotations

from pathlib import Path
from typing import Any
import asyncio
import json
import sys
import time



FORBIDDEN_EVENT_FIELDS = {"phoneNumber", "pcm", "audio", "sipSecret"}

def _log(message: str) -> None:
    print(f"[agentcall] {message}", file=sys.stderr, flush=True)

def safe_event(event: str, call_id: str, **fields: Any) -> dict[str, Any]:
    forbidden = FORBIDDEN_EVENT_FIELDS.intersection(fields)
    if forbidden:
        raise ValueError(f"forbidden event fields: {', '.join(sorted(forbidden))}")
    return {"event": event, "callId": call_id, "at": time.time(), **fields}

class EventBroker:
    def __init__(self, path: Path):
        self.path = path
        self.clients: set[asyncio.StreamWriter] = set()

    async def accept(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            request = json.loads((await reader.readline()).decode())
            if request.get("method") != "events":
                raise ValueError("expected events subscription")
            self.clients.add(writer)
            writer.write(
                (json.dumps({"id": request.get("id"), "result": {"subscribed": True}}) + "\n").encode()
            )
            await writer.drain()
            await reader.read()
        except Exception:
            pass
        finally:
            self.clients.discard(writer)
            writer.close()
            try:
                await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError):
                pass

    async def emit(self, event: dict[str, Any]) -> None:
        line = (json.dumps({"event": event}, ensure_ascii=False) + "\n").encode()
        failed = []
        for writer in self.clients:
            try:
                writer.write(line)
                await writer.drain()
            except Exception:
                failed.append(writer)
        for writer in failed:
            self.clients.discard(writer)
