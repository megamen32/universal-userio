"""Call quality rules from the owner's test call of 2026-12-29 (no phone, synthetic audio only).

1. The recognizer's empty-audio phrases on near silence are not turns.
2. A quiet outgoing line asks once whether the person is there, then hangs up.
3. A refused recognition warm-up is logged with its HTTP status and retried once at once.
"""
import asyncio
import importlib
import io
import math
import struct
import sys
import urllib.error
from pathlib import Path
from unittest.mock import patch

import pytest

from universal_userio.voice.agentcall_bridge import dialogue, session, speech_pipeline

ROOT = Path(__file__).resolve().parents[1] / "src/universal_userio/voice"
sys.path.insert(0, str(ROOT))
policy = importlib.import_module("agentcall_call_quality")
bridge = importlib.import_module("agentcall_realtime_bridge")

RATE = 8000


def tone(seconds: float, amplitude: int) -> bytes:
    count = int(RATE * seconds)
    return struct.pack(f"<{count}h", *(int(amplitude * math.sin(2 * math.pi * 220 * i / RATE)) for i in range(count)))


HISS = tone(1.2, 60)        # background room hiss, like the quiet parts of the call
FAR_TALK = tone(1.2, 180)   # people talking far from the phone
LOUD = tone(1.2, 3000)      # the person speaking into the phone
SILENCE = b"\0" * (RATE * 2)

EMPTY_AUDIO_PHRASES = ("Продолжение следует...", "Субтитры сделал DimaTorzok",
                       "Субтитры создавал DimaTorzok", "Спасибо.")


@pytest.mark.parametrize("text", EMPTY_AUDIO_PHRASES)
@pytest.mark.parametrize("pcm", (HISS, FAR_TALK, SILENCE), ids=("hiss", "far", "silence"))
def test_empty_audio_phrases_on_quiet_audio_are_not_speech(text, pcm):
    assert not policy.is_speech_for_us(text, policy.audio_measure(pcm, RATE))


@pytest.mark.parametrize("text", EMPTY_AUDIO_PHRASES)
def test_same_words_said_loudly_still_count(text):
    assert policy.is_speech_for_us(text, policy.audio_measure(LOUD, RATE))


@pytest.mark.parametrize("text", ("Да.", "Нет, подожди", "Спасибо, всё понятно", "Продолжай"))
def test_ordinary_quiet_words_are_kept_when_in_doubt(text):
    assert policy.is_speech_for_us(text, policy.audio_measure(HISS, RATE))


def test_no_measure_keeps_the_words():
    assert policy.is_speech_for_us("Продолжение следует...", None)


def test_replayed_empty_audio_phrases_start_no_turn():
    """The recognition loop drops them before a model turn and before barge-in."""
    phrases = iter(EMPTY_AUDIO_PHRASES + ("Алло, слышу",))
    chunks = [bridge.CapturedPCM(HISS, None) for _ in EMPTY_AUDIO_PHRASES] + [bridge.CapturedPCM(LOUD, None)]

    class Pipeline:
        def transcribe(self, pcm):
            return next(phrases)

    class Broker:
        def __init__(self):
            self.events = []

        async def emit(self, event):
            self.events.append(event)

    async def scenario():
        utterances, recognized, broker, stop = asyncio.Queue(), asyncio.Queue(), Broker(), asyncio.Event()
        for chunk in chunks:
            utterances.put_nowait(chunk)
        utterances.put_nowait(None)
        await bridge.recognize_remote_audio(utterances, recognized, Pipeline(), broker, "call", {}, stop)
        turns = []
        while not recognized.empty():
            item = recognized.get_nowait()
            if item is not None:
                turns.append(str(item))
        return turns, broker.events

    turns, events = asyncio.run(scenario())
    assert turns == ["Алло, слышу"]
    assert [e["text"] for e in events if e.get("speaker") == "remote"] == ["Алло, слышу"]


# 2. A quiet outgoing line.

def test_outgoing_quiet_line_asks_once_then_hangs_up():
    ask, bye = policy.QUIET_ASK_AFTER_SECONDS, policy.QUIET_GOODBYE_AFTER_SECONDS
    assert 15 <= ask <= 25 and 10 <= bye <= 20 and ask + bye <= 60
    step = policy.quiet_line_step
    assert step(outgoing=True, quiet_seconds=5, asked=False, busy=False) == ("wait", ask - 5)
    assert step(outgoing=True, quiet_seconds=ask, asked=False, busy=False)[0] == "ask"
    assert step(outgoing=True, quiet_seconds=ask + 1, asked=True, busy=False) == ("wait", bye - 1)
    assert step(outgoing=True, quiet_seconds=ask + bye, asked=True, busy=False)[0] == "hang_up"


def test_quiet_line_never_ends_while_busy_or_on_incoming():
    step = policy.quiet_line_step
    assert step(outgoing=True, quiet_seconds=999, asked=True, busy=True)[0] == "wait"
    assert step(outgoing=False, quiet_seconds=999, asked=True, busy=False)[0] == "legacy"


def test_quiet_line_words():
    assert policy.QUIET_ASK_WORDS == "Вы ещё здесь?"
    assert "До свидания" in policy.QUIET_GOODBYE_WORDS


# 3. Recognition warm-up.

def refused(code=503, body=b'{"detail":"cannot warm large-v3: cudabroker unavailable"}'):
    return urllib.error.HTTPError("http://127.0.0.1:17654/v1/warm", code, "Service Unavailable", {}, io.BytesIO(body))


def test_warm_failure_names_status_and_reason():
    detail = policy.warm_failure_detail(refused())
    assert "503" in detail and "cudabroker unavailable" in detail
    assert policy.warm_failure_detail(TimeoutError("timed out")).startswith("TimeoutError")


def test_refused_warm_up_is_retried_once_at_once(monkeypatch):
    monkeypatch.setenv("AGENTCALL_STT_WARM_URL", "http://127.0.0.1:17654/v1/warm")
    calls, logs = [], []

    def request(url, **kwargs):
        calls.append(url)
        if len(calls) == 1:
            raise refused()
        return b"{}", "application/json"

    with patch.object(speech_pipeline, "_request", side_effect=request), patch.object(speech_pipeline, "_log", side_effect=logs.append):
        assert bridge.hold_quietly(30) is True
    assert len(calls) == 2
    assert any("503" in line and "cudabroker" in line for line in logs)


def test_warm_up_failing_twice_stops_retrying(monkeypatch):
    monkeypatch.setenv("AGENTCALL_STT_WARM_URL", "http://127.0.0.1:17654/v1/warm")
    calls = []

    def request(url, **kwargs):
        calls.append(url)
        raise refused()

    with patch.object(speech_pipeline, "_request", side_effect=request), patch.object(speech_pipeline, "_log"):
        assert bridge.hold_quietly(30) is False
    assert len(calls) == 2


def test_silent_outgoing_call_asks_then_ends_by_itself(monkeypatch, tmp_path):
    """Whole bridge on synthetic silence: no phone, no provider, no model turn."""
    import time
    import uuid
    from dataclasses import replace

    monkeypatch.delenv("EXMANAGER_VOICE_URL", raising=False)
    monkeypatch.setenv("EXMANAGER_VOICE_CONFIG_FILE", str(tmp_path / "absent.json"))
    monkeypatch.delenv("AGENTCALL_STT_WARM_URL", raising=False)
    call, events, sent_words, hangups = uuid.uuid4(), [], [], []
    config = replace(bridge.BackendConfig.from_environment(), end_silence_seconds=.04, idle_timeout_seconds=30,
                     speech_speed=1, fast_agent_enabled=False)
    prepared = bridge.PreparedCall("Привет.", b"\x01\x01" * 160, "", b"\0" * 320, "", {"call_mode": "outgoing"},
                                   time.time(), (("Секунду.", b"\0" * 160),))

    class Pipeline:
        def __init__(self, config):
            self.config, self.history = config, [{"role": "system", "content": ""}]

        def transcribe(self, pcm):
            raise AssertionError("silence must not reach recognition")

        def synthesize(self, text):
            return b"\x01\x01" * 160

    class Speech:
        def __init__(self, config, *args, **kwargs):
            self.config = config

        async def _synthesize_with_fallback(self, text):
            return b"\x01\x01" * 160

    class Writer:
        def write(self, data): pass
        async def drain(self): pass
        def close(self): pass
        async def wait_closed(self): pass

    class Broker:
        async def emit(self, event):
            events.append(event)

    async def fixed_turn(writer, broker, call_id, text, brain, speech, hung_up, stop, *, fixed_answer=None, **kwargs):
        assert fixed_answer, "a quiet line must never start a model turn"
        sent_words.append(fixed_answer)

    async def ready(*args):
        return True

    def fast_clock(**kw):
        """The real rule, one hundred times faster: 35 s of quiet become 0.35 s."""
        action, wait = policy.quiet_line_step(**{**kw, "quiet_seconds": kw["quiet_seconds"] * 100})
        return action, wait / 100

    async def hangup(value):
        hangups.append(value)

    async def scenario():
        reader = asyncio.StreamReader()
        reader.feed_data(bridge.pack_audiosocket_frame(bridge.UUID_KIND, call.bytes))

        async def feed_silence():
            while True:
                reader.feed_data(bridge.pack_audiosocket_frame(bridge.AUDIO_KIND, b"\0" * 320))
                await asyncio.sleep(.02)

        feeder = asyncio.create_task(feed_silence())
        try:
            # No archive on the host and no post-call transcription job from a test.
            with patch.object(importlib.import_module("agentcall_recording"), "CallRecorder",
                              side_effect=PermissionError("test: no recording")), \
                 patch.object(session, "LocalSpeechPipeline", Pipeline), patch.object(session, "CallSpeech", Speech), \
                 patch.object(session, "wait_for_sip_answer", side_effect=ready), \
                 patch.object(dialogue, "stream_voice_turn", side_effect=fixed_turn), \
                 patch.object(dialogue, "quiet_line_step", side_effect=fast_clock):
                await asyncio.wait_for(bridge.handle_call(reader, Writer(), Broker(), config, {str(call): prepared},
                                                          hangup=hangup), 5)
        finally:
            feeder.cancel()

    asyncio.run(scenario())
    assert sent_words == [policy.QUIET_ASK_WORDS, policy.QUIET_GOODBYE_WORDS]
    ended = [e for e in events if e.get("type") == "ended" or e.get("event") == "ended"]
    assert ended and ended[-1].get("reason") == "outgoing_quiet_timeout"
    assert hangups == [str(call)]
