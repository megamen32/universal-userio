"""A call is dialed only after its greeting is rendered and recognition answers.

First real call, 2026-12-27: ffmpeg started cold inside the call and hit its
eight-second limit, and the recognition model needed two minutes to load. The
owner picked up and heard nothing.
"""
import time
import asyncio
import importlib.util
import struct
import subprocess
import sys
from pathlib import Path
from unittest.mock import AsyncMock, patch

import pytest

from universal_userio.voice.agentcall_bridge import call_speech, controller as control, tempo as tempo_runtime

PATH = Path(__file__).resolve().parents[1] / "src/universal_userio/voice/agentcall_realtime_bridge.py"
spec = importlib.util.spec_from_file_location("voice_warm_bridge", PATH)
bridge = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = bridge
spec.loader.exec_module(bridge)

PCM = struct.pack("<16000h", *([1000, -1000] * 8000))


def run(monkeypatch, *, transcribe, tempo=None, limit="30"):
    monkeypatch.setenv("AGENTCALL_STT_WARM_SECONDS", limit)
    order, prepared = [], {}

    async def originate(call_id):
        order.append("dial")
        order.append(prepared.pop(call_id).greeting_pcm)

    def heard(pcm):
        order.append("listen")
        return transcribe(pcm)

    def render(pcm, speed, *_rate):
        order.append("render")
        return tempo(pcm) if tempo else bridge.SpeechPCM(pcm, 8000, applied_speed=speed)

    controller = bridge.CallController(
        bridge.BackendConfig.from_environment(), prepared, transcribe=heard, originate=originate,
        generate_opening=lambda message, _context: message)
    with patch.object(control, "load_wait_prompts", return_value=(("Жду.", PCM),)), \
         patch.object(controller, "_synthesize_with_fallback", new=AsyncMock(return_value=PCM)), \
         patch.object(call_speech, "tempo_pcm", side_effect=render), \
         patch.object(time, "sleep"):
        try:
            asyncio.run(controller.prepare("Проверка", repeat=1))
        except Exception as error:
            order.append(type(error).__name__)
    return order


def test_dials_after_sound_and_recognition_are_ready(monkeypatch):
    replies = iter([OSError("502"), "", "проверка"])

    def transcribe(_pcm):
        reply = next(replies)
        if isinstance(reply, Exception):
            raise reply
        return reply

    order = run(monkeypatch, transcribe=transcribe)
    assert order[:5] == ["render", "listen", "listen", "listen", "dial"]
    assert order[5].applied_speed is not None  # nothing is left to render inside the call


def test_cold_ffmpeg_is_retried_before_dialing(monkeypatch):
    attempts = []

    def tempo(pcm):
        attempts.append(1)
        if len(attempts) == 1:
            raise subprocess.TimeoutExpired("ffmpeg", 8)
        return bridge.SpeechPCM(pcm, 8000, applied_speed=1.2)

    order = run(monkeypatch, transcribe=lambda _pcm: "проверка", tempo=tempo)
    assert order[:4] == ["render", "render", "listen", "dial"]


def test_no_call_without_sound(monkeypatch):
    def tempo(_pcm):
        raise subprocess.TimeoutExpired("ffmpeg", 8)

    assert run(monkeypatch, transcribe=lambda _pcm: "да", tempo=tempo) == ["render"] * 3 + ["RuntimeError"]


@pytest.mark.parametrize("limit", ["0", "1"])
def test_the_incident_is_still_spoken_when_recognition_never_loads(monkeypatch, limit):
    def transcribe(_pcm):
        raise OSError("502")

    assert "dial" in run(monkeypatch, transcribe=transcribe, limit=limit)


def test_a_cold_ffmpeg_does_not_stop_the_warm_loop(monkeypatch):
    calls = []

    def tempo(_pcm, _speed):
        calls.append(1)
        if len(calls) == 1:
            raise subprocess.TimeoutExpired("ffmpeg", 8)

    async def scenario():
        task = asyncio.create_task(bridge.keep_tempo_warm(1.2, every=0))
        while len(calls) < 3:
            await asyncio.sleep(0.01)
        task.cancel()

    monkeypatch.setattr(tempo_runtime, "tempo_pcm", tempo)
    asyncio.run(asyncio.wait_for(scenario(), 5))
