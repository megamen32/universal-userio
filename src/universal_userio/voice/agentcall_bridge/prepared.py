"""Prepared call passed from trusted transport admission to the session."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Protocol


class AsyncVoiceBrain(Protocol):
    async def reply_stream_async(self, text, emit, hung_up) -> str: ...


@dataclass(frozen=True)
class PreparedCall:
    greeting_text: str
    greeting_pcm: bytes
    attention_text: str
    attention_pcm: bytes
    context: str
    agent_context: dict[str, str]
    created_at: float
    wait_prompts: tuple[tuple[str, bytes], ...] = ()
    account_ref: str = ""
    peer_ref: str = ""
    outbound_target: str = ""  # Private dial target; never copied to events.
    peer_label: str = ""  # Owner-authorized full number on the private UserIO socket.
    # Server-owned provenance, never read from agent_context/control request body.
    # Host gateway-incoming executes Answer before connecting this prepared UUID.
    host_answered_incoming: bool = False
    # Only trusted host preparation may opt this individual call into the Dot: its bridge, (host, port, port).
    dot: tuple | None = None  # agentcall_dot.Dot
    # The admitted Matrix callee has no physical phone key event source.
    matrix_inbound_transport: bool = False
    brain: AsyncVoiceBrain | None = None
