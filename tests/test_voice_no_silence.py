"""A slow disk, model or Notice Place is never heard as silence: the assistant speaks meanwhile."""
import asyncio
import subprocess
import sys
import threading
import time
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

import test_voice_answer_first as fixtures

from universal_userio.voice.agentcall_bridge import speech_warmup, tempo, voice_turn

bridge = fixtures.bridge
VOICE = fixtures.VOICE


def ready_pcm():
    return bridge.SpeechPCM(VOICE, 8000, applied_speed=1.0)


def test_a_silent_model_is_covered_by_words(monkeypatch):
    monkeypatch.setattr(voice_turn, "SILENCE_SECONDS", 0.05)
    said = []

    class Brain:
        config = SimpleNamespace(fast_agent_timeout=5)

        def reply_stream(self, _text, on_phrase):
            time.sleep(1.2)
            on_phrase("Готово, всё работает.")
            return "Готово, всё работает."

    class Speech:
        config = SimpleNamespace(speech_speed=1.0)

        async def _synthesize_with_fallback(self, phrase):
            said.append(str(phrase))
            return ready_pcm()

    class Writer:
        def write(self, _frame): pass
        async def drain(self): pass

    class Broker:
        async def emit(self, _event): pass

    async def scenario():
        return await asyncio.wait_for(bridge.stream_voice_turn(
            Writer(), Broker(), "slow", "Вопрос", Brain(), Speech(), asyncio.Event(), asyncio.Event(),
            peer_fields={}), 5)

    asyncio.run(scenario())
    assert said[0] == bridge.WAITING_WORDS[0] and said[-1] == "Готово, всё работает."
    count = len(said)
    time.sleep(0.2)
    assert len(said) == count


def test_speech_waits_for_recognition_and_is_not_lost():
    async def scenario():
        utterances, recognized, ready = asyncio.Queue(), asyncio.Queue(), asyncio.Event()
        heard = []
        pipeline = SimpleNamespace(transcribe=lambda pcm: heard.append(pcm) or "Привет.")
        broker = SimpleNamespace(emit=lambda _event: asyncio.sleep(0))
        task = asyncio.create_task(bridge.recognize_remote_audio(
            utterances, recognized, pipeline, broker, "c", {}, asyncio.Event(), ready=ready))
        await utterances.put(VOICE * 20)
        await asyncio.sleep(0.05)
        assert not heard
        ready.set()
        await asyncio.wait_for(recognized.get(), 2)
        assert len(heard) == 1
        await utterances.put(None)
        await asyncio.wait_for(task, 2)

    asyncio.run(scenario())


def test_known_phrases_need_no_synthesis(monkeypatch):
    phrase = bridge.LOADING_WORDS[0]
    monkeypatch.setitem(bridge.READY_SPEECH, bridge.text_for_speech(phrase), ready_pcm())
    controller = bridge.CallController.__new__(bridge.CallController)
    controller.config = SimpleNamespace(speech_speed=1.0)
    assert asyncio.run(controller._synthesize_with_fallback(phrase)) == VOICE


def test_a_slow_notice_place_does_not_hold_the_turn(monkeypatch):
    release = threading.Event()

    class Brain(bridge.FastAgentIncidentBrain):
        def __init__(self):
            self.runner, self._last_snapshot = subprocess.run, {"earlier": True}
            self.agent_context = {"call_mode": "incoming"}

        def _read_owner_snapshot(self, _text):
            release.wait(5)

    started = time.monotonic()
    assert Brain()._incoming_snapshot("что с инцидентами") == {"earlier": True}
    assert time.monotonic() - started < 3
    release.set()


def test_the_next_call_gets_a_worker_that_is_already_started(tmp_path, monkeypatch):
    sys.path.insert(0, str(fixtures.ROOT))
    import agentcall_fast_agent_worker as worker
    started = []

    class Process:
        def poll(self): return None
        def kill(self): started.append("killed")
        def wait(self): pass

    monkeypatch.setattr(worker, "start_worker", lambda *args: started.append(args) or Process())
    monkeypatch.setattr(worker, "SPARE", {})
    monkeypatch.setattr(worker.time, "sleep", lambda _s: (_ for _ in ()).throw(KeyboardInterrupt))
    try:
        worker.keep_in_memory("python", {"A": "1"}, "/")
    except KeyboardInterrupt:
        pass
    command = started[0][0]
    spare = worker.SPARE["process"]
    assert worker.take_worker(command, {"A": "1"}, "/") is spare and len(started) == 1
    worker.take_worker(command, {"A": "1"}, "/")
    assert len(started) == 2


def test_slow_ffmpeg_never_ends_a_call_and_the_next_one_waits_ready(monkeypatch):
    pcm = bridge.SpeechPCM(b"\1\0" * 2400, 24000)
    monkeypatch.setattr(tempo, "_TEMPO_SPARES", {})
    assert bridge.live_tempo(pcm, 1.2, 8000).applied_speed == 1.2
    deadline = time.monotonic() + 5
    while not tempo._TEMPO_SPARES and time.monotonic() < deadline:
        time.sleep(0.02)
    spare, = tempo._TEMPO_SPARES.values()
    assert spare.poll() is None
    spare.communicate()

    def slow(*_):
        raise subprocess.TimeoutExpired("ffmpeg", 4)
    monkeypatch.setattr(tempo, "tempo_pcm", slow)
    kept = bridge.live_tempo(pcm, 1.2, 8000)
    assert kept.sample_rate == 8000 and abs(len(kept) - 1600) <= 4


def test_the_first_model_that_answers_is_enough():
    replies = iter([OSError("502"), "", "проверка"])

    def transcribe(_pcm):
        reply = next(replies)
        if isinstance(reply, Exception):
            raise reply
        return reply

    async def scenario():
        with patch.object(asyncio, "sleep", new=AsyncMock()):
            await asyncio.wait_for(bridge.recognition_answers(transcribe, VOICE), 2)
    asyncio.run(scenario())
    assert next(replies, None) is None


def test_dialing_does_not_wait_for_the_large_model(monkeypatch):
    released = threading.Event()
    monkeypatch.setattr(speech_warmup, "hold_recognition", lambda **_: released.wait(5))
    controller = bridge.CallController(bridge.BackendConfig.from_environment(), {}, transcribe=lambda _pcm: "проверка")
    started = time.monotonic()
    assert controller._warm_recognition(VOICE, started + 5)
    assert time.monotonic() - started < 1
    released.set()
