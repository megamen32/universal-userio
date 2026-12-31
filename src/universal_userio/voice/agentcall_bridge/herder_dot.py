"""Call-owned dialogue adapter for Agent Herder's existing MCP tools."""
from __future__ import annotations

import asyncio
from contextlib import asynccontextmanager
import re
import time
from typing import Mapping
from urllib.parse import urlsplit

from .events import _log
from .speech_phrases import SpokenProgress

GUIDANCE = (
    "Это голосовой звонок в Matrix. Отвечай в этой отдельной цепочке, не в родительской беседе. "
    "Начинай ответ строкой «Голос:» с одной-двумя короткими разговорными фразами, "
    "без таблиц, ссылок и Markdown. Если нужен длинный ответ, после строки «Чат:» "
    "напиши его текстом в этой цепочке и коротко скажи об этом голосом."
)
THINKING = "Думаю."
NO_ANSWER = "Не удалось получить ответ Дота. Вопрос не повторяю."
CHAT_ONLY = "Оставил ответ в чате."
_LINK = re.compile(r"\[([^\]]+)\]\([^)]*\)|(?:https?://|www\.)\S+", re.IGNORECASE)


def as_object(value):
    return value if isinstance(value, Mapping) else {}


def spoken_answer(text: str) -> str:
    """The native reply stays unchanged; only the short spoken part goes to TTS."""
    voice = re.split(r"(?im)^\s*(?:\*\*)?Чат\s*:", text, maxsplit=1)[0].strip()
    voice = re.sub(r"(?i)^(?:\*\*)?Голос\s*:\s*(?:\*\*)?", "", voice)
    lines = []
    for line in voice.splitlines():
        if line.startswith("```"):
            break
        if "|" not in line:
            lines.append(_LINK.sub(lambda m: m.group(1) or "", line))
    voice = " ".join(" ".join(lines).split())
    if not voice:
        return CHAT_ONLY
    if len(voice) > 320:
        return voice[:250].rsplit(" ", 1)[0].rstrip(",.;:!?") + ". Остальное — в чате."
    return voice


def matched_answer(page, prompt, native_id, before):
    """Match the exact call turn before considering a later assistant row.

    A create-from-session receipt can name the child rather than a message.
    Use the turn's unique prompt marker as the same-words fallback from the
    Telegram mirror. It cannot match an inherited or repeated question.
    """
    rows = page.get("messages")
    if not isinstance(rows, list):
        return None, False
    found = False
    candidate = None
    ended = page.get("ended_message_ids") or ()
    for raw in rows:
        row = as_object(raw)
        text, role, row_id = row.get("text"), row.get("role"), row.get("id")
        if role == "user":
            if found:
                break  # another turn cannot supply this answer
            found = ((bool(native_id) and row_id == native_id)
                     or (isinstance(text, str) and text.split() == prompt.split()))
        elif found and role == "assistant" and isinstance(row_id, str) and isinstance(text, str) and text.strip():
            # Keep the latest useful assistant row, not a tool/empty update.
            candidate = (row_id, text)
    if candidate is None:
        return None, False
    return candidate, candidate[0] in ended or candidate == before


def native_message_id(value):
    row = as_object(value.get("native_receipt"))
    return row.get("message_id") or row.get("native_id") or value.get("message_id")


@asynccontextmanager
async def herder_tools(url: str, token: str):
    """Use the installed MCP SDK, with a pre-provisioned Herder credential."""
    import httpx2
    from mcp import ClientSession
    from mcp.client.streamable_http import streamable_http_client

    async with httpx2.AsyncClient(
        headers={"Authorization": "Bearer " + token},
        timeout=httpx2.Timeout(5.0, read=None), trust_env=False,
    ) as client, streamable_http_client(url, http_client=client) as streams:
        async with ClientSession(*streams[:2]) as session:
            await asyncio.wait_for(session.initialize(), timeout=10)

            async def tool(name, args):
                try:
                    result = await asyncio.wait_for(session.call_tool(name, args), timeout=12)
                except asyncio.TimeoutError:
                    return {}  # settle by the same key or by history; never infer non-delivery
                return as_object(result.structured_content)

            yield tool


class HerderDotBrain:
    """A single reply chain per inbound call; never submit to the parent."""

    def __init__(self, *, target: str, url: str, token: str, call_ref: str,
                 connect=herder_tools, poll_seconds: float = 1.5, turn_seconds: float = 90):
        instance, sep, parent = target.partition("/")
        endpoint = urlsplit(url)
        if not (instance and sep and re.fullmatch(r"session:[^/\s]+", parent)
                and endpoint.scheme == "https" and endpoint.hostname
                and not (endpoint.username or endpoint.password or endpoint.query or endpoint.fragment)
                and token and not any(c.isspace() for c in token) and call_ref):
            raise ValueError("incomplete Matrix Dot Herder settings")
        self.instance, self.parent = instance, parent
        self.url, self.token = url, token
        self.call_ref, self.connect = call_ref, connect
        self.poll_seconds, self.turn_seconds = poll_seconds, turn_seconds
        self.child = None
        self.sequence = 0
        self.blocked = False
        self.cleanup_acknowledged = True

    async def _recover_child(self, tool, prompt, key, deadline, hung_up):
        args = {"instance_ref": self.instance, "parent": self.parent, "prompt": prompt,
                "request_key": key, "on_complete": "none"}
        closing = False
        while True:
            result = await tool("session_create", args)
            creation, initial = as_object(result.get("create")), as_object(result.get("prompt"))
            child = creation.get("session_ref")
            if isinstance(child, str) and child.startswith("session:") and child != self.parent:
                if creation.get("parent", self.parent) == self.parent and creation.get("effect") in {"confirmed", "pending"}:
                    self.child = child
                    return initial
            if (result.get("effect") == "none" or creation.get("effect") == "none"
                    or result.get("retry") == "forbidden"):
                return {"effect": "none"}
            if hung_up.is_set() and not closing:
                closing = True
                deadline = min(deadline, time.monotonic() + 15)
            if time.monotonic() >= deadline:
                return {}
            # Herder returns the same reservation for the same key; this reads
            # back its child after queued creation or loss of the response.
            await asyncio.sleep(self.poll_seconds)

    async def _stop(self, tool, key):
        # The child is exclusive to this call. Never stop or mutate its parent.
        args = {"session_ref": self.child, "request_key": key + "-stop"}
        for _ in range(2):
            receipt = await tool("session_stop", args)
            if (receipt.get("session_ref") == self.child and receipt.get("hold") == "active"
                    and receipt.get("native_interrupt") == "acknowledged"
                    and receipt.get("effect") == "confirmed"):
                return True
            if receipt.get("effect") == "none" or receipt.get("retry") == "forbidden":
                break
        status = await tool("session_status", {"session_ref": self.child})
        return status.get("session_ref") == self.child and status.get("status") in {
            "stopped", "completed", "idle",
        }

    async def _read_answer(self, tool, prompt, key, native_id, deadline, hung_up, *, delivered):
        before = None
        while not hung_up.is_set() and time.monotonic() < deadline:
            if delivered is False:
                receipt = await tool("deliver_receipt", {"session_ref": self.child, "request_key": key})
                if receipt.get("code") in {"unauthorized", "session_grant_required", "idempotency_conflict"}:
                    return None, False
                if (receipt.get("session_ref") == self.child and receipt.get("request_key") == key
                        and receipt.get("found") is True):
                    native_id = native_message_id(receipt) or native_id
                    if (receipt.get("state") == "rejected"
                            and as_object(receipt.get("task_result")).get("effect") == "none"):
                        return None, True
                    delivered = receipt.get("state") == "confirmed" and bool(native_id)
            read = await tool("session_messages", {"session_ref": self.child, "last": 100})
            if read.get("code") in {"unauthorized", "session_grant_required"}:
                return None, False
            before, complete = matched_answer(as_object(read.get("page")), prompt, native_id, before)
            if complete:
                return before[1], True
            try:
                await asyncio.wait_for(hung_up.wait(), self.poll_seconds)
            except asyncio.TimeoutError:
                pass
        return None, False

    async def reply_stream_async(self, text, emit, hung_up):
        if hung_up.is_set():
            return ""
        if self.blocked:
            await emit(NO_ANSWER)
            return NO_ANSWER
        self.sequence += 1
        key = f"matrix-voice-{self.call_ref}-{self.sequence}"
        prompt = f"{GUIDANCE}\n\nРеплика звонка {key}:\n{text}"
        deadline = time.monotonic() + self.turn_seconds
        await emit(SpokenProgress(THINKING))
        answer = None
        settled = False
        attempted = False
        first = self.child is None
        try:
            async with self.connect(self.url, self.token) as tool:
                if hung_up.is_set():
                    return ""
                attempted = True
                if first:
                    receipt = await self._recover_child(tool, prompt, key, deadline, hung_up)
                    native_id = receipt.get("native_input_message_id")
                else:
                    receipt = await tool("deliver_message", {
                        "session_ref": self.child, "mode": "queue", "message": prompt,
                        "request_key": key,
                    })
                    native_id = native_message_id(receipt)
                if receipt.get("effect") == "none":
                    settled = True
                    self.blocked |= first
                elif self.child:
                    answer, settled = await self._read_answer(
                        tool, prompt, key, native_id, deadline, hung_up,
                        delivered=None if first else receipt.get("effect") == "confirmed",
                    )
        except Exception as error:
            # Never log MCP error text, credentials, or call messages.
            _log(f"matrix Dot tool error={type(error).__name__}")
        finally:
            if attempted and not settled:
                self.blocked = True  # Never submit a new turn after unsettled work.
                self.cleanup_acknowledged = False
                try:
                    # Use a fresh SDK session: the original HTTP transport may
                    # have dropped after the Herder operation was admitted.
                    async with self.connect(self.url, self.token) as tool:
                        if first and self.child is None:
                            proof = await self._recover_child(
                                tool, prompt, key, time.monotonic() + 12, hung_up,
                            )
                            self.cleanup_acknowledged = proof.get("effect") == "none"
                        if self.child:
                            self.cleanup_acknowledged = await self._stop(tool, key)
                except Exception as error:
                    _log(f"matrix Dot cleanup error={type(error).__name__}")
                if not self.cleanup_acknowledged:
                    _log(f"call={self.call_ref} matrix Dot cleanup was not confirmed")
        if hung_up.is_set():
            return ""
        spoken = spoken_answer(answer) if answer else NO_ANSWER
        await emit(spoken)
        return spoken
