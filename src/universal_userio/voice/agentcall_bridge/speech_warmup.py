"""Recognition readiness and warm-up requests."""

from __future__ import annotations

import asyncio
import json
import os
try:
    from universal_userio.voice.agentcall_call_quality import warm_failure_detail
except ModuleNotFoundError:
    from agentcall_call_quality import warm_failure_detail

from .events import _log
from .speech_http import _request


def hold_recognition(*, seconds: int = 120, timeout: float = 30,
                     models: tuple = ("gigaam-v3", "large-v3")) -> None:
    """Ask the compute mesh to load the recognition models and not to unload them for a while.

    It answers when they are loaded. The card is shared, so nothing is held outside a call.
    """
    url = os.environ.get("AGENTCALL_STT_WARM_URL", "")
    if url:
        _request(url, data=json.dumps({"models": models, "hold_seconds": seconds}).encode(),
                 headers={"Content-Type": "application/json"}, timeout=timeout)


def hold_quietly(timeout: float) -> bool:
    """A refused warm-up is retried once at once, so the call does not stay on the small model."""
    for attempt in (1, 2):
        try:
            hold_recognition(timeout=timeout)
            if attempt > 1:
                _log(f"recognition loaded on attempt={attempt}")
            return True
        except Exception as error:
            _log(f"recognition is not loaded attempt={attempt} ({warm_failure_detail(error)})")
    return False


async def recognition_answers(transcribe, sample: bytes) -> None:
    """Return once known speech is recognized by whatever model is ready: the large one, or a small one meanwhile."""
    while True:
        try:
            if await asyncio.to_thread(transcribe, sample):
                return
        except Exception:
            pass
        await asyncio.sleep(2)


async def keep_recognition_loaded(*, every: float = 60) -> None:
    """Renew the hold while a call is on; the caller of this task cancels it at hangup."""
    while True:
        await asyncio.sleep(every)
        try:
            await asyncio.to_thread(hold_recognition, models=("large-v3",))
        except Exception as error:
            _log(f"recognition hold was not renewed ({type(error).__name__})")
